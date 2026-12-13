//! LAPIC module.
use x2apic::lapic::{LocalApic, LocalApicBuilder, TimerDivide, TimerMode, xapic_base};
use x86_64::instructions::port::Port;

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
    let mut lapic = lapic_cfg.build().unwrap();
    unsafe { lapic.enable() }
    lapic
}

pub fn eoi() {}
