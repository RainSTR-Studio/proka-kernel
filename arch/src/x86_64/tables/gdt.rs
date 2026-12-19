//! The GDT table
use crate::smp::{CPUS, MAX_CPUS};
use crate::tables::tss::init_bsp_tss;

use super::tss::TSS;
use spin::LazyLock;
use x86_64::registers::segmentation::{CS, DS, ES, FS, GS, SS, Segment};
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;

/// The GDT table
pub static GDT: LazyLock<(GlobalDescriptorTable<1024>, Selectors)> = LazyLock::new(|| {
    let mut gdt = GlobalDescriptorTable::<1024>::empty();

    // Basic Kernel/User Code/Data appending
    let kcode = gdt.append(Descriptor::kernel_code_segment());
    let kdata = gdt.append(Descriptor::kernel_data_segment());
    let udata = gdt.append(Descriptor::user_data_segment());
    let ucode = gdt.append(Descriptor::user_code_segment());

    // Append each TSS
    for i in 0..MAX_CPUS {
        let tss_ref = unsafe { &*(TSS.get().cast::<TaskStateSegment>().add(i)) };
        CPUS.cpu_context.lock()[i].tss = gdt.append(Descriptor::tss_segment(tss_ref))
    }

    (
        gdt,
        Selectors {
            kernel_code: kcode,
            kernel_data: kdata,
            user_code: ucode,
            user_data: udata,
        },
    )
});

/// The segment selectors of GDT.
#[derive(Debug, Clone, Copy)]
pub struct Selectors {
    pub kernel_code: SegmentSelector,
    pub kernel_data: SegmentSelector,
    pub user_code: SegmentSelector,
    pub user_data: SegmentSelector,
}

/// Initialize and load GDT
pub fn init() {
    // Load GDT
    GDT.0.load();

    // Reload segment selectors
    let sel = GDT.1;

    // Safety: Valid GDT segment selectors for kernel ring 0.
    unsafe {
        // Update segment registers
        CS::set_reg(sel.kernel_code);
        DS::set_reg(sel.kernel_data);
        ES::set_reg(sel.kernel_data);
        FS::set_reg(sel.kernel_data);
        GS::set_reg(sel.kernel_data);
        SS::set_reg(sel.kernel_data);
    }

    // Init TSS
    init_bsp_tss();
}
