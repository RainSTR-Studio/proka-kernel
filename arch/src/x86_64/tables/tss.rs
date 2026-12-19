//! The TSS module.
use core::cell::SyncUnsafeCell;
use x86_64::VirtAddr;
use x86_64::structures::tss::TaskStateSegment;

use crate::smp::{CPUS, MAX_CPUS};

// Constants
const IST1_COMMON: u64 = 0xFFFF8000400FF000;
const IST2_CRIT: u64 = 0xFFFF8000401FF000;

/// The TSS segment.
pub static TSS: SyncUnsafeCell<[TaskStateSegment; MAX_CPUS]> =
    SyncUnsafeCell::new([TaskStateSegment::new(); MAX_CPUS]);

/// Initialize BSP's TSS
pub fn init_bsp_tss() {
    // Construct TSS
    let mut tss = TaskStateSegment::new();
    tss.privilege_stack_table[0] = VirtAddr::new(IST1_COMMON);
    tss.interrupt_stack_table[0] = VirtAddr::new(IST1_COMMON);
    tss.interrupt_stack_table[1] = VirtAddr::new(IST2_CRIT);

    unsafe {
        // Load to index 0
        let arr = &mut *TSS.get();
        arr[0] = tss;

        // Load TSS
        core::arch::asm!(
            "ltr {0:x}",
            in(reg) CPUS.cpu_context.lock()[0].tss.0,
            options(nostack, preserves_flags)
        )
    }
}
