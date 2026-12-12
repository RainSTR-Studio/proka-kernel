//! General process management entry and definitions.
extern crate alloc;
pub mod scheduler;
use alloc::{vec, vec::Vec, string::String};
use core::ops::Range;
use spin::Mutex;

/// Global Process Table.
pub static PROCTABLE: Mutex<Vec<ProcControlBlk>> = Mutex::new(Vec::new());

/// Process Control Block.
#[derive(Debug, Clone)]
pub struct ProcControlBlk {
    /* Metadata */
    /// The process type.
    pub typ: ProcType,

    /// The process ID.
    pub id: u16,

    /// The process status.
    pub status: Status,

    /// The process priority.
    pub priority: u8,

    /* Paging info */
    /// The using page table address.
    pub current_table: usize,

    /// The origin page table address.
    pub origin_table: usize,

    /* Memory layout */
    /// The lowest address the stack is allowed to grow to.
    pub stack_bottom: u64,

    /// The address the heap starts to grow at.
    pub heap_bottom: u64,

    /// The heap ranges which are already allocated for this process.
    pub heap_range: Vec<Range<u64>>,

    /// Thread control block set.
    pub threads: Vec<ThreadControlBlk>,
}

/// Thread Control Block.
#[derive(Debug, Clone)]
pub struct ThreadControlBlk {
    /// Thread name.
    pub name: String,

    /// Thread register context.
    pub context: Vec<usize>,
}

impl ThreadControlBlk {
    /// Create a thread control block.
    ///
    /// A length of the context is required.
    pub fn new(len: usize) -> Self {
        let context = vec![0; len];
        let name = String::from("unnamed");
        Self { context, name }
    }
}

/// The status of the current process.
#[repr(u16)]
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Means the process is ready and being run.
    #[default]
    Ready = 0,

    /// Means the process is now running.
    Running = 1,

    /// Means the process has been suspended.
    Suspend = 2,

    /// Means the process has been exited.
    Exited = 3,
}

/// The type of processes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcType {
    /// Normal process.
    Normal,

    /// Driver process.
    Driver,
}
