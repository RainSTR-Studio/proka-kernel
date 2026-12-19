//! 64-bit AP trampoline.
use crate::{
    smp::{CPUS, CpuContext, CpuContextTable},
    tables::{gdt::GDT, idt::IDT},
};
use core::arch::naked_asm;
use spin::Mutex;
use x86_64::{VirtAddr, registers::model_specific::KernelGsBase};

#[unsafe(naked)]
pub extern "C" fn trampoline() {
    naked_asm!(
        // Is x2APIC supported?
        "mov eax, 1",
        "cpuid",
        "mov r11d, ecx",
        // Get APIC MSR
        "mov ecx, 0x1B",
        "rdmsr",
        "mov r12, rax",
        // Assert: is x2APIC mode enabled?
        "test r12, 1 << 10",
        "jnz .x2apic",
        /* xAPIC Part */
        "mov rdi, r12",
        "mov r13, 0xFFFF0000",
        "and rdi, r13",          // APIC MMIO
        "mov eax, [rdi + 0x20]", // LAPIC ID register
        "shr eax, 24",           // ID is at high-8 bit
        "jmp .lapic_id_ok",
        /* x2APIC Part */
        ".x2apic:",
        "mov ecx, 0x802",
        "rdmsr",
        ".lapic_id_ok:",
        // We move the mapping table to 0x30208, with the form
        //
        // [LAPIC ID #1] [INDEX #1] | ...
        // ----------16-B---------- |
        // 0x30200 contains map count.
        "mov rdi, 0x30208",
        "mov rdx, [0x30200]",
        "xor rcx, rcx",
        // Begin iteration
        ".search_loop:",
        // Check: is overflow?
        "cmp rcx, rdx",
        "jg .failed",
        "mov r8d, [rdi + rcx*8 + 0]",
        "cmp r8d, eax",
        "je .search_ok",
        "inc rcx",
        "jmp .search_loop",
        // Search succeed
        ".search_ok:",
        "mov r9d, [rdi + rcx*4 + 4]",
        "sub r9d, 1",
        "mov r10, [0x30100 + r9*8]",
        "mov rsp, r10",
        "mov rbp, rsp",
        "jmp ap_entry",
        // Search fail
        ".failed:",
        "cli",
        "hlt",
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn ap_entry() {
    // Init GDT/IDT
    GDT.0.load();
    IDT.load();

    // Initialize LAPIC and scheduler
    let lapic = crate::lapic::set_lapic();

    // Get index through map
    let id = crate::lapic::id();
    let index = *CPUS.lapic_to_cpu.get().unwrap().get(&id).unwrap();

    {
        // Construct CPU Context
        let context = &mut CPUS.cpu_context.lock()[index];
        context.lapic = lapic;
        context.present = true;

        // Load TR
        unsafe {
            core::arch::asm!(
                "ltr {0:x}",
                in(reg) context.tss.0,
                options(nostack, preserves_flags)
            )
        }
    }

    // Set up this core's GS base.
    {
        // Calculate the address that we shall store...
        let cpus_base = &CPUS.cpu_context;
        let addr_ptr: *const Mutex<CpuContextTable> = cpus_base;
        let addr = addr_ptr as u64 + (index * size_of::<CpuContext>()) as u64;

        // Store to `KernelGsBase`
        let gs_base = VirtAddr::new(addr as u64);
        KernelGsBase::write(gs_base);
    }

    // Then init syscall
    // crate::syscall::init();

    // Wait till CPU invokation
    // crate::cpu::enable_interrupts();

    loop {
        crate::cpu::hlt();
    }
}
