//! x86_64 architecture support.
pub mod acpi;
pub mod coredrv;
pub mod cpu;
pub mod devices;
pub mod handler;
pub mod lapic;
pub mod memory;
pub mod process;
#[cfg(feature = "output_serial")]
pub mod serial;
pub mod smp;
pub mod syscall;
pub mod tables;
