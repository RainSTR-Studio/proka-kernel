//! LAPIC module.
use x2apic::lapic::{LocalApic, LocalApicBuilder, TimerDivide, TimerMode, xapic_base};
use x86_64::{
    instructions::port::Port,
    registers::model_specific::{ApicBase, ApicBaseFlags, Msr},
};

/* Constants */
/// `IA32_X2APIC_APICID` (x2APIC mode only, readable only while `EXTD` is set).
const IA32_X2APIC_APICID: u32 = 0x802;

/// `IA32_X2APIC_EOI` (x2APIC mode only).
const IA32_X2APIC_EOI: u32 = 0x80B;

/// Offset of the LAPIC ID register inside the xAPIC MMIO page.
const XAPIC_ID_OFFSET: u64 = 0x020;

/// Offset of the LAPIC EOI register inside the xAPIC MMIO page.
const XAPIC_EOI_OFFSET: u64 = 0x0B0;

/// Mask that keeps only the 4KiB-aligned APIC base out of `IA32_APIC_BASE`.
const APIC_BASE_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Is *this core* currently running with `IA32_APIC_BASE.EXTD = 1`?
pub fn is_x2apic() -> bool {
    let (_, flags) = ApicBase::read();
    flags.contains(ApicBaseFlags::X2APIC_ENABLE)
}

/// Get up current core's LAPIC and return its instance.
pub fn set_lapic() -> LocalApic {
    // Disable interrupts to avoid weird things during setup.
    x86_64::instructions::interrupts::disable();

    // Mask the legacy 8259 PICs.
    unsafe {
        Port::new(0x21).write(0xFFu8);
        Port::new(0xA1).write(0xFFu8);
    }

    let mut lapic_cfg = LocalApicBuilder::new();
    lapic_cfg.set_xapic_base(unsafe { xapic_base() });
    lapic_cfg.timer_divide(TimerDivide::Div16);
    lapic_cfg.timer_initial(20000);
    lapic_cfg.timer_mode(TimerMode::Periodic);
    lapic_cfg.timer_vector(0x30);
    lapic_cfg.spurious_vector(0xF0);
    lapic_cfg.error_vector(0xF1);
    lapic_cfg.build().unwrap()
}

/// Signal end-of-interrupt to **the current core's** LAPIC.
///
/// Safe to call from an interrupt handler: it never takes a lock and never
/// touches another core's APIC.
pub fn eoi() {
    if is_x2apic() {
        // SAFETY: EXTD is set, and EOI only ever writes to this core's APIC.
        unsafe { Msr::new(IA32_X2APIC_EOI).write(1) };
    } else {
        let base = ApicBase::read_raw().1 & APIC_BASE_MASK;
        // SAFETY: the 0xFEE0_0000 window is identity mapped as uncacheable
        // (see `memory::init`), and EOI only ever writes to this core's APIC.
        unsafe {
            core::ptr::write_volatile((base + XAPIC_EOI_OFFSET) as *mut u32, 1);
        }
    }
}

/// Get this core's LAPIC ID.
///
/// Reads the hardware directly instead of building a `LocalApic` first: building
/// one has side effects (PIC masking, SVR rewrite, timer reprogramming) and, worse,
/// it picks its access path from CPUID rather than from `IA32_APIC_BASE.EXTD`,
/// which turns this read into a `#GP` on a core that is still in xAPIC mode.
///
/// The returned value is normalised to the "flat" LAPIC ID that MADT entries use,
/// so it can be compared against `MadtEntry::LocalApic::apic_id` /
/// `MadtEntry::LocalX2Apic::x2apic_id` directly.
pub fn id() -> u32 {
    if is_x2apic() {
        // SAFETY: EXTD is set, so the x2APIC MSR window is legitimate.
        unsafe { Msr::new(IA32_X2APIC_APICID).read() as u32 }
    } else {
        let base = ApicBase::read_raw().1 & APIC_BASE_MASK;
        // SAFETY: the 0xFEE0_0000 window is identity mapped as uncacheable.
        let raw = unsafe { core::ptr::read_volatile((base + XAPIC_ID_OFFSET) as *const u32) };

        // In xAPIC mode only bits 31..24 carry the physical ID.
        (raw >> 24) & 0xFF
    }
}
