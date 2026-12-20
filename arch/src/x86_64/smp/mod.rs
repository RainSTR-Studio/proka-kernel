//! CPU multiple processor support.
extern crate alloc;
pub mod mailbox;
pub mod trampoline;
use crate::acpi::ACPI_PLATFORM;
use crate::memory::MAPPER;
use crate::memory::framealloc::FRAME_ALLOCATOR;
use crate::tables::tss::TSS;
use acpi::sdt::madt::{Madt, MadtEntry};
use alloc::collections::BTreeMap;
use core::ops::Add;
use core::ops::{Index, IndexMut};
use core::pin::Pin;
use core::sync::atomic::{AtomicBool, Ordering};
use log::{debug, error, info};
use spin::{Mutex, Once};
use x2apic::lapic::LocalApic;
use x86_64::VirtAddr;
use x86_64::instructions::port::Port;
use x86_64::structures::gdt::SegmentSelector;
use x86_64::structures::paging::Mapper;
use x86_64::structures::paging::Page;
use x86_64::structures::paging::PageTableFlags;
use x86_64::structures::paging::Size4KiB;
use x86_64::structures::tss::TaskStateSegment;

/// Max CPUs count supported.
pub const MAX_CPUS: usize = 256;

/// Trampoline machine code.
pub static TRAMP_CODE: &[u8] = include_bytes!("../../../../target/trampoline.o");

/// The SIPI vector the trampoline lives at: 0x20 << 12 = 0x20000.
const SIPI_VECTOR: u8 = 0x20;

/// Base of the low-memory mailbox shared with the real-mode trampoline.
const MAILBOX_BASE: usize = 0x30000;

/// Everything the real-mode trampoline needs, written as one blob.
///
/// Fields are only ever reached through raw pointers (`addr_of_mut!`), the
/// struct itself is never materialised, hence the `dead_code` allowance.
#[repr(C)]
#[allow(dead_code)]
struct TrampolineInfo {
    entry: u64,
    count: u64,
    stacks: [u64; MAX_CPUS],
    map: [(u32, u32); MAX_CPUS],
}

/// Contexts of each CPU.
///
/// # Note
/// Since the latest x2apic crate forced !Send & !Sync, we could only use raw data.
///
/// Here we use a struct `CpuContextTable` to wrap the method
/// to access each core.
pub static CPUS: SmpStaff = SmpStaff::new();

/// Set of each SMP essential staff.
pub struct SmpStaff {
    /// CPU context.
    pub cpu_context: Mutex<CpuContextTable>,

    /// LAPIC to CPU index map.
    pub lapic_to_cpu: Once<BTreeMap<u32, usize>>,
}

impl SmpStaff {
    pub const fn new() -> Self {
        Self {
            cpu_context: Mutex::new(CpuContextTable::new()),
            lapic_to_cpu: Once::new(),
        }
    }
}

/// Has the AP with this ProkaOS cpu index finished its bring-up?
///
/// Indexed by *cpu index*, not by LAPIC id. Index 0 is the BSP and starts true.
pub static AP_READY: [AtomicBool; MAX_CPUS] = {
    #[allow(clippy::declare_interior_mutable_const)]
    const FALSE: AtomicBool = AtomicBool::new(false);

    let mut ready = [FALSE; MAX_CPUS];
    ready[0] = AtomicBool::new(true);
    ready
};

/// Has the AP with this ProkaOS cpu index already reached `ap_entry`?
///
/// A SIPI delivered to a core that is already in long mode restarts it at
/// 0x20000, which would re-run the whole bring-up on a live core (`ltr` on an
/// already-busy TSS -> `#GP` -> triple fault). So a SIPI may only be re-sent
/// while this flag is still false.
pub static AP_STARTED: [AtomicBool; MAX_CPUS] = {
    #[allow(clippy::declare_interior_mutable_const)]
    const FALSE: AtomicBool = AtomicBool::new(false);

    [FALSE; MAX_CPUS]
};

/// Wrapper of CPU contexts.
#[derive(Debug)]
pub struct CpuContextTable {
    /// Raw data slice
    raw: [u8; MAX_CPUS * size_of::<CpuContext>()],
}

impl CpuContextTable {
    /// Initialize this table.
    pub const fn new() -> Self {
        Self {
            raw: [0u8; MAX_CPUS * size_of::<CpuContext>()],
        }
    }

    /// Check is **CPU index** present.
    pub fn is_valid(&self, index: usize) -> bool {
        // SAFETY: Force construct for check only, memory always mapped.
        let context = unsafe {
            let addr = self.raw.as_ptr() as usize + index * size_of::<CpuContext>();
            &*(addr as *const CpuContext)
        };
        context.present
    }

    /// Address of the given context inside `raw`.
    ///
    /// Used to program the GS base; note that this is **not** the address of
    /// `CPUS.cpu_context` (the `Mutex` wrapper), which is what an earlier version
    /// of this file got wrong.
    pub fn context_addr(&self, index: usize) -> usize {
        self.raw.as_ptr() as usize + index * size_of::<CpuContext>()
    }

    /// Get CPU context.
    ///
    /// Will return `None` if not present.
    pub fn get_context(&self, index: usize) -> Option<&'static CpuContext> {
        // Check: is index out of bounds
        if index >= MAX_CPUS {
            return None;
        }

        // SAFETY: valid memory region
        let context: &CpuContext = unsafe { &*(self.context_addr(index) as *const CpuContext) };

        Some(context)
    }

    /// Get **MUTABLE** CPU context.
    ///
    /// Will return `None` if index invalid..
    pub fn get_context_mut(&mut self, index: usize) -> Option<&'static mut CpuContext> {
        // Check: is index out of bounds
        if index >= MAX_CPUS {
            return None;
        }

        // SAFETY: valid memory region
        let addr: usize = self.raw.as_mut_ptr() as usize + index * size_of::<CpuContext>();
        let context = unsafe { &mut *(addr as *mut CpuContext) };

        Some(context)
    }
}

// Convenince implementations
impl Index<usize> for CpuContextTable {
    type Output = CpuContext;

    fn index(&self, index: usize) -> &Self::Output {
        if let Some(ctx) = self.get_context(index) {
            ctx
        } else {
            panic!("index out of bounds while accessing CPU Context Table")
        }
    }
}

impl IndexMut<usize> for CpuContextTable {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        if let Some(ctx) = self.get_context_mut(index) {
            ctx
        } else {
            panic!("index out of bounds while accessing CPU Context Table")
        }
    }
}

/// Current context of this CPU.
#[repr(C)]
#[derive(Debug)]
pub struct CpuContext {
    /// Is this context present
    pub present: bool,

    /// LAPIC instance.
    pub lapic: LocalApic,

    /// TSS Segment selector.
    pub tss: SegmentSelector,
}

/// Busy-wait for at least `ms` milliseconds, using PIT channel 2.
///
/// The previous version of this file used `for _ in 0..0xFFFF_FFFF {}` as a
/// "delay". That is not a delay: it has no defined duration, LLVM is allowed to
/// delete it entirely (and does, in release builds), and it gives the APs no way
/// to signal that they are up.
fn delay_ms(ms: u32) {
    /// Input clock of the 8253/8254 PIT.
    const PIT_HZ: u64 = 1_193_182;

    let mut left = ms as u64;
    while left > 0 {
        // One-shot max ~55ms per programming; stay well below it.
        let chunk = left.min(50);
        let divisor = ((PIT_HZ * chunk) / 1_000).clamp(1, 0xFFFF) as u16;

        // SAFETY: PIT channel 2 only drives the (unused) PC speaker, port 0x61
        // bit 0 is its gate and bit 5 is its OUT line.
        unsafe {
            let mut port61 = Port::<u8>::new(0x61);
            let mut cmd = Port::<u8>::new(0x43);
            let mut ch2 = Port::<u8>::new(0x42);

            let saved = port61.read();

            // GATE2 on, speaker data off.
            port61.write((saved & 0xFC) | 0x01);

            // Channel 2, lo/hi byte, mode 0 (one-shot, OUT goes high on TC).
            cmd.write(0xB0);
            ch2.write((divisor & 0xFF) as u8);
            ch2.write((divisor >> 8) as u8);

            // Wait for OUT2 to rise. The spin bound is a safety net: if the PIT
            // is not emulated the way we expect, degrade to "some time passed"
            // instead of hanging the boot on a dead timer.
            let mut spins = 0u64;
            while port61.read() & 0x20 == 0 && spins < 20_000_000 {
                spins += 1;
                core::hint::spin_loop();
            }

            port61.write(saved);
        }

        left -= chunk;
    }
}

/// Wait until every AP reports itself ready, or give up after `timeout_ms`.
///
/// Returns the number of cores that never came up.
fn wait_for_aps(count: usize, timeout_ms: u32) -> usize {
    let mut waited = 0;

    while waited < timeout_ms {
        if (1..count).all(|i| AP_READY[i].load(Ordering::SeqCst)) {
            return 0;
        }

        delay_ms(1);
        waited += 1;
    }

    let mut missing = 0;
    for (i, ready) in AP_READY[1..count].iter().enumerate() {
        if !ready.load(Ordering::SeqCst) {
            let cpu = i + 1;
            error!("CPU #{cpu} did not come online within {timeout_ms}ms.");
            missing += 1;
        }
    }

    missing
}

/// Initializator of SMP.
pub fn init() {
    // Initialize BSP LAPIC first
    {
        let mut cpus = CPUS.cpu_context.lock();
        let mut lapic = crate::lapic::set_lapic();
        unsafe { lapic.enable() }
        let bsp_ctx = &mut cpus[0];
        bsp_ctx.lapic = lapic;
        bsp_ctx.present = true;
    }

    // Get each LAPIC ID from MADT table.
    {
        // Append BSP
        let madt = unsafe {
            &*ACPI_PLATFORM
                .tables
                .find_table::<Madt>()
                .expect("No MADT was found")
                .as_ptr()
        };

        // NOTE: this must be the *normalised* LAPIC ID (`lapic::id()`), not the
        // raw register value: in xAPIC mode `LocalApic::id()` still carries the
        // ID in bits 31..24, and comparing that against MADT never matches.
        let bsp_id = crate::lapic::id();

        let mut map = BTreeMap::new();
        map.insert(bsp_id, 0);

        // CPU indexes are handed out sequentially. `enumerate()` counts *all*
        // MADT records (IOAPIC, IRQ overrides, NMI sources, ...), so using it
        // directly indexes TSS/stack slots that were never initialised.
        let mut next_index = 1usize;

        for entry in unsafe { Pin::new_unchecked(madt) }.entries() {
            match entry {
                // x2APIC first, next is xAPIC
                MadtEntry::LocalX2Apic(lapic) => {
                    let id = lapic.x2apic_id;

                    if id == bsp_id {
                        continue;
                    }

                    if next_index >= MAX_CPUS {
                        error!("MADT reports more CPUs than MAX_CPUS, ignoring the rest.");
                        break;
                    }

                    map.insert(id, next_index);
                    debug!("Found a core in x2APIC: ID={id}, indexed as {next_index} in ProkaOS.");
                    next_index += 1;
                }
                MadtEntry::LocalApic(lapic) => {
                    let id = lapic.apic_id as u32;

                    if id == bsp_id {
                        continue;
                    }

                    if next_index >= MAX_CPUS {
                        error!("MADT reports more CPUs than MAX_CPUS, ignoring the rest.");
                        break;
                    }

                    map.insert(id, next_index);
                    debug!("Found a core in xAPIC: ID={id}, indexed as {next_index} in ProkaOS.");
                    next_index += 1;
                }
                _ => debug!("Ignoring a non-CPU MADT record."),
            }
        }

        info!(
            "Totally detected {} cores of CPU in this machine.",
            &map.len()
        );
        CPUS.lapic_to_cpu.call_once(|| map);
    }

    let cpu_count = CPUS.lapic_to_cpu.get().unwrap().len();

    // Check: is table contains only BSP
    if cpu_count <= 1 {
        return;
    }

    // Prepare the mailbox in low memory first, then fill it in place.
    //
    // NOTE: everything is written field by field straight into 0x30000 instead
    // of building a `TrampolineInfo` on the stack - the whole blob is >4KiB and
    // the BSP stack is not that big.
    let info = MAILBOX_BASE as *mut TrampolineInfo;

    // SAFETY: 0x30000..0x31010 is free conventional memory, identity mapped by
    // `memory::init`, and nothing else in the kernel touches it.
    unsafe {
        let stacks = core::ptr::addr_of_mut!((*info).stacks) as *mut u64;
        let map = core::ptr::addr_of_mut!((*info).map) as *mut (u32, u32);

        for i in 0..MAX_CPUS {
            core::ptr::write_volatile(stacks.add(i), 0);
            core::ptr::write_volatile(map.add(i), (0, 0));
        }
    }

    // First, prepare independent stack for each core.
    //
    // NOTE: Starting from 1 is to skip BSP, and the stack slot index must be the
    // same cpu index that the trampoline will look up in the map.
    let mut stack_va = 0xffff800040200000u64;
    for i in 1..cpu_count {
        // Map to new VA
        let phys_addr_frame = FRAME_ALLOCATOR
            .lock()
            .allocate_contiguous(32)
            .expect("Failed to allocate each CPU core");
        let stack_page = Page::<Size4KiB>::containing_address(VirtAddr::new(stack_va));
        unsafe {
            for j in 0..32 {
                MAPPER
                    .lock()
                    .map_to(
                        stack_page.clone().add(j),
                        phys_addr_frame.clone().add(j),
                        PageTableFlags::PRESENT
                            | PageTableFlags::WRITABLE
                            | PageTableFlags::NO_EXECUTE,
                        &mut *FRAME_ALLOCATOR.lock(),
                    )
                    .expect("Failed to map SMP stack")
                    .flush();
            }
        }

        /* The idea of mem alloc is:
         * ############################
         * [ IST area ][ Common area ]
         * H      |0x10000|          L
         * ############################
         */
        // Kernel stack of this core, handed to the trampoline through the mailbox.
        // SAFETY: `i` is inside `0..MAX_CPUS` and the mailbox is mapped.
        unsafe {
            core::ptr::write_volatile(
                (mailbox::STACKS + (i as u64) * 8) as *mut u64,
                stack_va + 0xfff0,
            );
        }

        // Set up in TSS
        let mut tss = TaskStateSegment::new();
        // RSP0 is used when the CPU enters ring 0 from ring 3.
        tss.privilege_stack_table[0] = VirtAddr::new(stack_va + 0x17ff0);
        // IST1 is shared by the "recoverable" exceptions, IST2 by the fatal ones.
        // They must not alias RSP0, otherwise an NMI arriving while RSP0 is in
        // use would overwrite the faulting frame.
        tss.interrupt_stack_table[0] = VirtAddr::new(stack_va + 0x17ff0);
        tss.interrupt_stack_table[1] = VirtAddr::new(stack_va + 0x1fff0);

        // Set into specified index
        unsafe {
            let arr = &mut *TSS.get();
            arr[i] = tss;
        }

        // Increase stack VA
        stack_va += 0x20000;
    }

    // Then, copy trampoline code to 0x20000 and finish the mailbox.
    {
        debug!("Copying trampoline and info...");

        // SAFETY: the destination is the SIPI landing page, identity mapped and
        // reserved for the trampoline; the source is the code `build.rs` built.
        unsafe {
            let dst = core::slice::from_raw_parts_mut(
                ((SIPI_VECTOR as usize) << 12) as *mut u8,
                TRAMP_CODE.len(),
            );
            dst.copy_from_slice(TRAMP_CODE);
        }

        // SAFETY: same mailbox as above, still mapped and owned by us.
        unsafe {
            let map = core::ptr::addr_of_mut!((*info).map) as *mut (u32, u32);

            for (i, (lapic_id, cpu_idx)) in CPUS.lapic_to_cpu.get().unwrap().iter().enumerate() {
                core::ptr::write_volatile(map.add(i), (*lapic_id, *cpu_idx as u32));
            }

            // `count` and `entry` last: an AP that sees a non-zero `entry` must
            // also see a fully populated `map`.
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*info).count), cpu_count as u64);
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*info).entry),
                trampoline::trampoline as *const () as u64,
            );
        }

        // Make sure every store above is visible before the first SIPI.
        core::sync::atomic::compiler_fence(Ordering::SeqCst);
    }

    // Then, invoke INIT / SIPI.
    //
    // Intel SDM 8.4.4.1: the BSP must wait at least 10ms between INIT and SIPI,
    // and only re-send a SIPI to a core that has not started yet. Under KVM the
    // AP reacts within microseconds, so the old back-to-back `INIT; SIPI` either
    // got the SIPI dropped (AP still in the INIT-held state) or raced the BSP
    // while it was still setting up. TCG was slow enough to hide both.
    debug!("Waking each APs...");
    let ap_ids = CPUS.lapic_to_cpu.get().unwrap().clone();

    unsafe {
        // Get LAPIC
        let lapic = &mut CPUS.cpu_context.lock()[0].lapic;
        // 1) INIT to every AP. The lock is released before we wait, otherwise every
        // AP blocks in `ap_entry` on `cpu_context` and looks "stuck".
        lapic.send_init_ipi_all();

        // 2) Give every AP time to reach the "wait for SIPI" state.
        delay_ms(10);

        // 3) Invoke SIPI
        lapic.send_sipi_all(SIPI_VECTOR);
    }

    // 4) Second chance: only for the cores that never even reached `ap_entry`,
    //    i.e. whose SIPI was dropped while they were still in the INIT-held
    //    state. A core that already made it into long mode must be left alone.
    for _ in 0..3 {
        delay_ms(20);

        let ready = (1..cpu_count)
            .filter(|i| AP_READY[*i].load(Ordering::SeqCst))
            .count();
        if ready + 1 == cpu_count {
            break;
        }

        let mut cpus = CPUS.cpu_context.lock();
        let lapic = &mut cpus[0].lapic;

        for (lapic_id, cpu_idx) in ap_ids.iter() {
            if *cpu_idx == 0
                || AP_STARTED[*cpu_idx].load(Ordering::SeqCst)
                || AP_READY[*cpu_idx].load(Ordering::SeqCst)
            {
                continue;
            }

            debug!("Re-sending SIPI to CPU #{cpu_idx} (LAPIC id {lapic_id}).");
            unsafe { lapic.send_sipi(SIPI_VECTOR, *lapic_id) };
        }
    }

    let missing = wait_for_aps(cpu_count, 1000);
    if missing == 0 {
        info!("All {cpu_count} cores are online.");
    } else {
        error!("{missing} of {cpu_count} cores failed to start.");
    }
}
