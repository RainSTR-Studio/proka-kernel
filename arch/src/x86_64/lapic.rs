//! LAPIC module.
use x2apic::lapic::{LocalApic, LocalApicBuilder, TimerDivide, TimerMode, xapic_base};
use x86_64::{
    instructions::port::Port,
    registers::model_specific::{ApicBase, ApicBaseFlags},
};

// Get up current core's LAPIC and return its instance.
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

pub fn eoi() {}

/// Get LAPIC id
pub fn id() -> u32 {
    // Get LAPIC and x2APIC status
    let lapic = set_lapic();
    let is_x2apic = {
        let (_, flags) = ApicBase::read();
        flags.contains(ApicBaseFlags::X2APIC_ENABLE)
    };

    if is_x2apic {
        unsafe { lapic.id() }
    } else {
        unsafe { (lapic.id() >> 24) & 0xff }
    }
}
