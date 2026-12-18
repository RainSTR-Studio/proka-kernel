//! Proka Kernel - A kernel for ProkaOS
//! Copyright (C) RainSTR Studio 2025. Licensed under GNU GPLv3.
//!
//! Well, welcome to the main entry of Proka Kernel!!
//!
//! If you have jumped here successfully, that means your CPU
//! can satisfy our kernel's requirements.
//!
//! Now, let's enjoy the kernel written in Rust!!!!
//!
//! For more information, see https://github.com/RainSTR-Studio/proka-kernel
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(proka_kernel::test::test_runner)]
#![reexport_test_harness_main = "test_main"]

#[macro_use]
extern crate proka_kernel;
#[macro_use]
extern crate log;
use proka_bootloader::header::Header;

// Kernel header definition
#[unsafe(link_section = ".header")]
#[used]
static KERNEL_HEADER: Header = {
    let mut header = Header::default();
    header.version = [0, 5, 1]; // 0.5.1
    header
};

#[unsafe(no_mangle)]
#[unsafe(link_section = ".main")]
pub extern "C" fn kernel_main() -> ! {
    // x86_64 only operations
    #[cfg(target_arch = "x86_64")]
    {
        // Init GDT (x86_64)
        proka_kernel_arch::tables::gdt::init();
        // Init IDT (x86_64)
        proka_kernel_arch::tables::idt::init();
    }

    // Init serial
    #[cfg(feature = "output_serial")]
    proka_kernel_arch::serial::register_hook();

    // Print messages
    println!("[INFO] Successfully loaded kernel.");

    // Copyrights
    println!("\x1b[36m[INFO] Proka Kernel v{}", proka_kernel::VERSION);
    println!("[INFO] Copyright (C) RainSTR Studio 2026. Licensed under GNU GPLv3.\x1b[0m");

    println!("[INFO] Begin to initialize kernel staff...");

    // Re-init the kernel page
    proka_kernel_arch::memory::init();
    success!("Initialized memory manager.");

    // Init logger for convenient
    proka_kernel_core::logger::init(proka_kernel::config::LOG_LEVEL);
    success!("Initialized log system.");

    // Start do MMIO mapping
    info!("Starting the device initialization process...");
    proka_kernel::devices::init();
    success!("Completed device initialization process.");

    // Init ACPI
    info!("Starting to initialize ACPI...");
    proka_kernel_arch::acpi::init();
    success!("Completed ACPI initialization process.");

    // Init SMP
    info!("Initializing SMP (including APIC)...");
    proka_kernel_arch::smp::init();
    success!("Completed SMP initialization.");

    // Init syscall
    info!("Starting to initialize syscall module...");
    proka_kernel_arch::syscall::init();
    success!("Successfully initialized syscall.");

    // Time to parse INITPRT!
    info!("Loading initprt's content to prepare for system running...");
    proka_kernel::initprt::init();
    success!("Initprt's staff load completed.");

    // Enable interrupt
    success!("All kernel staff load done, let's goooo!");
    proka_kernel_arch::cpu::enable_interrupts();

    loop {
        proka_kernel_arch::cpu::hlt();
    }
}
