//! CPU multiple processor support.
use core::mem::MaybeUninit;
use proka_kernel_core::process::scheduler::Scheduler;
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
pub static CPUS: MaybeUninit<CpuContextTable> = MaybeUninit::zeroed();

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
    // TODO: Wake APs

    // Setup GS base
    let cpus_base = &CPUS;
    let addr: *const MaybeUninit<CpuContextTable> = cpus_base;
    let gs_base = VirtAddr::new(addr as u64);
    KernelGsBase::write(gs_base);
}
