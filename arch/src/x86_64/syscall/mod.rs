//! x86_64 specific syscall initializator.
pub mod memory;
pub mod power;
pub mod process;
use crate::{handler::syscall_entry, smp::CPUS, tables::gdt::GDT};
use proka_kernel_core::syscall::{SYSCALL, SyscallEntry};
use x86_64::{
    VirtAddr,
    registers::{
        model_specific::{LStar, SFMask, Star},
        rflags::RFlags,
    },
};

/// Syscall initializator.
pub fn init() {
    // Get index
    let index = unsafe {
        let id = crate::lapic::set_lapic().id();
        *CPUS.lapic_to_cpu.get().unwrap().get(&id).unwrap()
    };

    // Initialize registers.
    init_reg(index);

    // Set up kernel syscall
    // Generic half: register the kernel's own syscalls.
    // For syscall 0 (process management)
    SYSCALL.write().push(SyscallEntry {
        sysnum: 0,
        page_table: 0x100000,
        stack: 0xffff8000005ffff0,
        entry: crate::syscall::process::process,
    });

    // For syscall 1 (power action)
    SYSCALL.write().push(SyscallEntry {
        sysnum: 1,
        page_table: 0x100000,
        stack: 0xffff8000005ffff0,
        entry: self::power::power,
    });

    // For syscall 2 (memory allocation)
    SYSCALL.write().push(SyscallEntry {
        sysnum: 2,
        page_table: 0x100000,
        stack: 0xffff8000005ffff0,
        entry: crate::syscall::memory::memory,
    });

    // TODO: Add more types of syscall (0-16)
}

/// Initialize the x86_64 MSR-based syscall entry (STAR/LSTAR/SFMask).
///
/// This is the architecture-specific half of syscall setup; the generic
/// syscall registration table lives in `proka_kernel_core::syscall`.
fn init_reg(_index: usize) {
    // Firstly, update STAR registers
    let sel = GDT.1;
    Star::write(
        sel.user_code,
        sel.user_data,
        sel.kernel_code,
        sel.kernel_data,
    )
    .expect("Failed to do STAR register writing");

    // Then update LSTAR.
    let addr = syscall_entry as *const () as u64;
    LStar::write(VirtAddr::new(addr));

    // Finally write SFMask
    SFMask::write(RFlags::DIRECTION_FLAG);
}
