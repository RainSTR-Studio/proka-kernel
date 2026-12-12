//! CPU multiple processor support.
extern crate alloc;
use crate::acpi::ACPI_PLATFORM;
use acpi::sdt::madt::{Madt, MadtEntry};
use alloc::collections::BTreeMap;
use core::ops::{Index, IndexMut};
use core::pin::Pin;
use proka_kernel_core::process::scheduler::Scheduler;
use spin::{Mutex, Once};
use x2apic::lapic::LocalApic;
use x86_64::{VirtAddr, registers::model_specific::KernelGsBase};

/// Max CPUs count supported.
pub const MAX_CPUS: usize = 256;

/// Contexts of each CPU.
///
/// # Note
/// Since the latest x2apic crate forced !Send & !Sync, we could only use raw data.
///
/// Here we use a struct `CpuContextTable` to wrap the method
/// to access each core.
pub static CPUS: Mutex<CpuContextTable> = Mutex::new(CpuContextTable::new());

/// Mapping between LAPIC ID nad CPU index
pub static LAPIC_TO_CPU: Once<BTreeMap<u32, usize>> = Once::new();

/// Wrapper of CPU contexts.
#[derive(Debug)]
pub struct CpuContextTable {
    /// Raw data slice
    raw: [u8; MAX_CPUS * size_of::<CpuContext>()],
}

impl CpuContextTable {
    /// Initialize this table.
    pub const fn new() -> Self {
        Self {
            raw: [0u8; MAX_CPUS * size_of::<CpuContext>()],
        }
    }

    /// Check is **CPU index** present.
    pub fn is_valid(&self, index: usize) -> bool {
        // SAFETY: Force construct for check only, memory always mapped.
        let context = unsafe {
            let addr = self.raw.as_ptr() as usize + index * size_of::<CpuContext>();
            &*(addr as *const CpuContext)
        };
        context.present
    }

    /// Get CPU context.
    ///
    /// Will return `None` if not present.
    pub fn get_context(&self, index: usize) -> Option<&'static CpuContext> {
        // Check: is index out of bounds
        if index >= MAX_CPUS {
            return None;
        }

        // SAFETY: valid memory region
        let context: &CpuContext = unsafe {
            let addr: usize = self.raw.as_ptr() as usize + index * size_of::<CpuContext>();
            &*(addr as *const CpuContext)
        };

        // Check: is present
        if !context.present {
            return None;
        }

        Some(context)
    }

    /// Get **MUTABLE** CPU context.
    ///
    /// Will return `None` if not present.
    pub fn get_context_mut(&mut self, index: usize) -> Option<&'static mut CpuContext> {
        // Check: is index out of bounds
        if index >= MAX_CPUS {
            return None;
        }

        // SAFETY: valid memory region
        let addr: usize = self.raw.as_mut_ptr() as usize + index * size_of::<CpuContext>();
        let context = unsafe { &mut *(addr as *mut CpuContext) };

        // Check: is present
        if !context.present {
            return None;
        }

        Some(context)
    }
}

impl Index<usize> for CpuContextTable {
    type Output = CpuContext;

    fn index(&self, index: usize) -> &Self::Output {
        if let Some(ctx) = self.get_context(index) {
            ctx
        } else {
            panic!("index out of bounds while accessing CPU Context Table")
        }
    }
}

impl IndexMut<usize> for CpuContextTable {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        if let Some(ctx) = self.get_context_mut(index) {
            ctx
        } else {
            panic!("index out of bounds while accessing CPU Context Table")
        }
    }
}

/// Current context of this CPU.
#[derive(Debug)]
pub struct CpuContext {
    /// Is this context present
    pub present: bool,

    /// LAPIC instance.
    pub lapic: LocalApic,

    /// Schedule of this CPU core.
    pub scheduler: Scheduler,
}

/// Initializator of SMP.
pub fn init() {
    // Initialize BSP LAPIC first
    {
        let mut cpus = CPUS.lock();
        let bsp_ctx = cpus.get_context_mut(0).unwrap();
        bsp_ctx.lapic = crate::lapic::set_lapic();
        bsp_ctx.scheduler = Scheduler::new();
    }

    // Get each LAPIC ID from MADT table.
    {
        let madt = unsafe {
            &*ACPI_PLATFORM
                .tables
                .find_table::<Madt>()
                .expect("No MADT was found")
                .as_ptr()
        };
        let mut map = BTreeMap::new();
        for (index, entry) in unsafe { Pin::new_unchecked(madt) }.entries().enumerate() {
            // x2APIC first, next is xAPIC
            match entry {
                MadtEntry::LocalX2Apic(lapic) => map.insert(lapic.x2apic_id, index + 1),
                MadtEntry::LocalApic(lapic) => map.insert(lapic.apic_id as u32, index + 1),
                _ => panic!("No xAPIC/x2APIC was found."),
            };
        }
        LAPIC_TO_CPU.call_once(|| map);
    }

    // TODO: Wake APs

    // Setup GS base
    let cpus_base = &CPUS;
    let addr: *const Mutex<CpuContextTable> = cpus_base;
    let gs_base = VirtAddr::new(addr as u64);
    KernelGsBase::write(gs_base);
}
