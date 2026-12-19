//! CPU multiple processor support.
extern crate alloc;
pub mod trampoline;
use crate::acpi::ACPI_PLATFORM;
use crate::memory::framealloc::FRAME_ALLOCATOR;
use crate::tables::tss::TSS;
use acpi::sdt::madt::{Madt, MadtEntry};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::{Index, IndexMut};
use core::pin::Pin;
use log::{debug, info};
use spin::{Mutex, Once};
use x2apic::lapic::LocalApic;
use x86_64::VirtAddr;
use x86_64::structures::gdt::SegmentSelector;
use x86_64::structures::tss::TaskStateSegment;

/// Max CPUs count supported.
pub const MAX_CPUS: usize = 256;

/// Trampoline machine code.
pub static TRAMP_CODE: &[u8] = include_bytes!("../../../../target/trampoline.o");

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

    /// Get CPU context.
    ///
    /// Will return `None` if not present.
    pub fn get_context(&self, index: usize) -> Option<&'static CpuContext> {
        // Check: is index out of bounds
        if index >= MAX_CPUS {
            return None;
        }

        // SAFETY: valid memory region
        let context: &CpuContext = unsafe {
            let addr: usize = self.raw.as_ptr() as usize + index * size_of::<CpuContext>();
            &*(addr as *const CpuContext)
        };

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
        let mut map = BTreeMap::new();
        let current_id = unsafe { &CPUS.cpu_context.lock()[0].lapic.id() };

        // Append BSP
        unsafe {
            let id = CPUS.cpu_context.lock()[0].lapic.id();
            map.insert(id, 0);
        }

        for (index, entry) in unsafe { Pin::new_unchecked(madt) }.entries().enumerate() {
            debug!("Detected independent MADT, index {index}");
            // x2APIC first, next is xAPIC
            match entry {
                MadtEntry::LocalX2Apic(lapic) => {
                    let id = lapic.x2apic_id;

                    // Check: is this MADT refer to BSP
                    if id != *current_id {
                        map.insert(id, index);
                        debug!("Found a core in x2APIC: ID={id}, indexed as {index} in ProkaOS.");
                    }
                }
                MadtEntry::LocalApic(lapic) => {
                    let id = lapic.apic_id as u32;

                    // Check: is this MADT refer to BSP
                    if id != *current_id {
                        map.insert(id, index);
                        debug!("Found a core in xAPIC: ID={id}, indexed as {index} in ProkaOS.");
                    }
                }
                _ => debug!("No xAPIC/x2APIC was found in this MADT({index})."),
            };
        }
        info!(
            "Totally detected {} cores of CPU in this machine.",
            &map.len()
        );
        CPUS.lapic_to_cpu.call_once(|| map);
    }

    // Check: is table contains only BSP
    if CPUS.lapic_to_cpu.get().unwrap().len() <= 1 {
        return;
    }

    // Wake APs.
    //
    // Since we have initialized LAPIC for BSP, we could send
    // SINI to let CPU jump to specified trampoline.
    {
        // First, prepare independent stack for each core.
        // NOTE: Starting from 1 is to skip BSP
        let mut base = Vec::new();
        for i in 1..CPUS.lapic_to_cpu.get().unwrap().len() {
            let addr = FRAME_ALLOCATOR
                .lock()
                .allocate_contiguous(32)
                .expect("Failed to allocate each CPU core")
                .start_address()
                .as_u64();

            /* The idea of mem alloc is:
             * ############################
             * [ IST area ][ Common area ]
             * H      |0x10000|          L
             * ############################
             */
            // Push to base address
            base.push(addr + 0xfff0);

            // Set up in TSS
            let mut tss = TaskStateSegment::new();
            tss.privilege_stack_table[0] = VirtAddr::new(addr + 0x17ff0);
            tss.interrupt_stack_table[0] = VirtAddr::new(addr + 0x17ff0);
            tss.interrupt_stack_table[1] = VirtAddr::new(addr + 0x1fff0);

            // Set into specified index
            unsafe {
                let arr = &mut *TSS.get();
                arr[i] = tss;
            }
        }

        // Then, copy trampoline code to 0x20000.
        unsafe {
            debug!("Copying trampoline and info...");
            let dst = core::slice::from_raw_parts_mut(0x20000 as *mut u8, TRAMP_CODE.len());
            dst.copy_from_slice(TRAMP_CODE);

            // Copy Rust stub addr to 0x30000
            let ptr = 0x30000 as *mut u64;
            ptr.write_volatile(trampoline::trampoline as *const () as u64);

            // Copy each core stack address to 0x30100
            for (i, &val) in base.iter().enumerate() {
                let ptr = (0x30100 + i * 8) as *mut u64;
                ptr.write_volatile(val);
            }

            // Copy CPU length to 0x30200
            (0x30200 as *mut u64).write_volatile(CPUS.lapic_to_cpu.get().unwrap().len() as u64);

            // Copy mapping table to 0x30208
            for (i, (lapic_id, cpu_idx)) in CPUS.lapic_to_cpu.get().unwrap().iter().enumerate() {
                let ptr = 0x30208 + i * 8;
                (ptr as *mut u32).write_volatile(*lapic_id);
                ((ptr + 4) as *mut u32).write_volatile(*cpu_idx as u32);
            }
        }

        // Then, invoke SIPI
        debug!("Waking each APs...");
        let lapic = &mut CPUS.cpu_context.lock()[0].lapic;
        unsafe {
            lapic.send_init_ipi_all();
            lapic.send_sipi_all(0x20); // 0x20000
            for _ in 0..0xFFFFFFFFu32 {}
        }
    }
}
