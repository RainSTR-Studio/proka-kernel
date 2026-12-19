//! 64-bit AP trampoline.
use crate::{
    smp::{AP_READY, AP_STARTED, CPUS},
    tables::{gdt::GDT, idt::IDT},
};
use core::arch::naked_asm;
use core::sync::atomic::Ordering;
use x86_64::{
    VirtAddr,
    registers::model_specific::{GsBase, KernelGsBase},
};

#[unsafe(naked)]
pub extern "C" fn trampoline() {
    naked_asm!(
        // We are in long mode with the real-mode trampoline's bootstrap GDT.
        // Interrupts are still off (the 16-bit stub cli'd), so nothing here can
        // fault into an unloaded TSS.
        //
        // Is x2APIC *mode* active?
        "mov ecx, 0x1B",
        "rdmsr",
        // r12 = raw IA32_APIC_BASE
        "mov r12, rax",
        "test r12, 1 << 10",
        "jnz .x2apic",
        /* xAPIC Part */
        "mov rdi, r12",
        "mov r13, 0xFFFFFF000",
        "and rdi, r13",          // APIC MMIO base
        "mov eax, [rdi + 0x20]", // LAPIC ID register
        "shr eax, 24",           // ID is at high-8 bit
        "jmp .lapic_id_ok",
        /* x2APIC Part */
        ".x2apic:",
        "mov ecx, 0x802",
        "rdmsr",
        ".lapic_id_ok:",
        // Now search the LAPIC id -> cpu index table.
        //
        // Layout (see `smp::mailbox`):
        //   [0x30008] count
        //   [0x30810 + i*8] = { u32 lapic_id, u32 cpu_idx }
        "mov r12, 0x30810",
        "mov rdx, [0x30008]",
        "xor rcx, rcx",
        // Begin iteration
        ".search_loop:",
        // Check: is overflow?
        // NOTE: `jae`, not `jne`/`jg` - rcx == rdx is
        // already one past the last entry.
        "cmp rcx, rdx",
        "jae .failed",
        "mov r8d, [r12 + rcx*8 + 0]",
        "cmp r8d, eax",
        "je .search_ok",
        "inc rcx",
        "jmp .search_loop",
        // Search succeed
        ".search_ok:",
        // The second dword of the same 8-byte entry: rcx*8 + 4.
        "mov r9d, [r12 + rcx*8 + 4]",
        // Stacks are indexed by cpu index directly (no -1: index 0 is the BSP
        // and is never handed out here).
        "mov r10, [0x30010 + r9*8]",
        "test r10, r10",
        "jz .failed",
        // Mimic a `call`: stack top is 16-byte aligned, so move down by 8 to
        // give `ap_entry` the alignment it would have had after a real call.
        "mov rsp, r10",
        "sub rsp, 8",
        "mov rbp, rsp",
        // First argument: this core's ProkaOS cpu index.
        "mov rdi, r9",
        "jmp ap_entry",
        // Search fail: park this core instead of jumping into nowhere.
        ".failed:",
        "cli",
        ".park:",
        "hlt",
        "jmp .park",
    )
}

/// Entry point of every AP, in long mode with the real GDT loaded.
///
/// `cpu_idx` comes from the trampoline, which already resolved this core's
/// hardware LAPIC ID against the BSP-built map.
#[unsafe(no_mangle)]
pub extern "C" fn ap_entry(cpu_idx: u64) -> ! {
    let index = cpu_idx as usize;

    if index >= crate::smp::MAX_CPUS {
        park();
    }

    // Tell the BSP we left the real-mode trampoline, so it stops re-sending
    // SIPIs at us (a late SIPI would restart this core at 0x20000).
    AP_STARTED[index].store(true, Ordering::SeqCst);

    // Load the real GDT first: the trampoline only installed a 3-entry bootstrap
    // table, and our TSS selector lives in the real one.
    GDT.0.load();

    // Load TR *before* the IDT. Every exception gate in this kernel carries an
    // IST index, and with TR = 0 the CPU cannot even fetch the IST pointer,
    // which turns a harmless fault into a triple fault.
    {
        let tss_selector = {
            let cpus = CPUS.cpu_context.lock();
            match cpus.get_context(index) {
                Some(context) => context.tss,
                None => park(),
            }
        };

        // SAFETY: `GDT` is loaded and the selector was built from `TSS[index]`
        // by `gdt.rs`, so it points at an available 64-bit TSS descriptor.
        unsafe {
            core::arch::asm!(
                "ltr {0:x}",
                in(reg) tss_selector.0,
                options(nostack, preserves_flags)
            )
        };
    }

    // Now we can load IDT safely.
    IDT.load();

    // Initialize this core's LAPIC.
    let mut lapic = crate::lapic::set_lapic();

    // The BSP called `enable()` on its own instance, an AP has to do the same,
    // otherwise its LAPIC stays software-disabled and any IPI sent to it is
    // dropped on the floor.
    // SAFETY: interrupts are disabled and this core is in a consistent mode.
    unsafe { lapic.enable() };

    {
        // Construct CPU Context
        let mut cpus = CPUS.cpu_context.lock();
        let context = match cpus.get_context_mut(index) {
            Some(context) => context,
            None => park(),
        };

        context.lapic = lapic;
        context.present = true;
    }

    // Set up this core's GS base.
    {
        // NOTE: the per-CPU data lives inside `CpuContextTable::raw`, not at the
        // address of the `Mutex` that wraps it, so take the pointer from the
        // table itself.
        let ctx_addr = {
            let cpus = CPUS.cpu_context.lock();
            cpus.context_addr(index) as u64
        };

        let gs_base = VirtAddr::new(ctx_addr);

        // `KernelGsBase` is only reachable through `swapgs`, which this kernel
        // does not execute yet, so the live base has to be `GsBase` as well.
        GsBase::write(gs_base);
        KernelGsBase::write(gs_base);
    }

    // Tell the BSP we made it.
    AP_READY[index].store(true, Ordering::SeqCst);

    // Then init syscall
    crate::syscall::init();

    // Wait till CPU invokation
    // crate::cpu::enable_interrupts();

    park()
}

/// Park this core forever with a `hlt` loop (interrupts already disabled).
fn park() -> ! {
    loop {
        crate::cpu::hlt();
    }
}
