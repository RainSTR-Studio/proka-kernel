//! General process management entry and definitions.
extern crate alloc;
use alloc::{vec, vec::Vec};
use core::ops::Range;
use spin::Mutex;

/// Global Process Table.
pub static PROCTABLE: Mutex<Vec<ProcControlBlk>> = Mutex::new(Vec::new());

/// Process Control Block.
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
pub struct ThreadControlBlk {
    /// Thread current instruction pointer address.
    pub instr_ptr: usize,

    /// Thread register context.
    ///
    /// This is a saved interrupt frame, indexed by the constants of [`ctx`].
    pub context: Vec<usize>,
}

impl ThreadControlBlk {
    /// Create a thread which starts to run at `instr_ptr` on `stack_top`.
    ///
    /// The frame is zeroed, only the instruction pointer, the stack pointer and
    /// the base pointer are filled, so a task which was never interrupted can
    /// still be entered by the task switcher.
    pub fn new(instr_ptr: usize, stack_top: usize) -> Self {
        let mut context = vec![0usize; ctx::LEN];
        context[ctx::RIP] = instr_ptr;
        context[ctx::RSP] = stack_top;
        context[ctx::RBP] = stack_top;
        Self { instr_ptr, context }
    }
}

/// The layout of [`ThreadControlBlk::context`].
///
/// A context is a raw copy of the interrupt frame the task switcher builds on
/// its stack, listed from the lowest slot to the highest one.
pub mod ctx {
    /// The `rax` slot.
    pub const RAX: usize = 0;

    /// The `rbx` slot.
    pub const RBX: usize = 1;

    /// The `rcx` slot.
    pub const RCX: usize = 2;

    /// The `rdx` slot.
    pub const RDX: usize = 3;

    /// The `rsi` slot.
    pub const RSI: usize = 4;

    /// The `rdi` slot.
    pub const RDI: usize = 5;

    /// The `rbp` slot.
    pub const RBP: usize = 6;

    /// The `r8` slot.
    pub const R8: usize = 7;

    /// The `r9` slot.
    pub const R9: usize = 8;

    /// The `r10` slot.
    pub const R10: usize = 9;

    /// The `r11` slot.
    pub const R11: usize = 10;

    /// The `r12` slot.
    pub const R12: usize = 11;

    /// The `r13` slot.
    pub const R13: usize = 12;

    /// The `r14` slot.
    pub const R14: usize = 13;

    /// The `r15` slot.
    pub const R15: usize = 14;

    /// The instruction pointer slot.
    pub const RIP: usize = 15;

    /// The code segment slot.
    pub const CS: usize = 16;

    /// The CPU flags slot.
    pub const RFLAGS: usize = 17;

    /// The stack pointer slot.
    pub const RSP: usize = 18;

    /// The stack segment slot.
    pub const SS: usize = 19;

    /// The total slot count of a context.
    pub const LEN: usize = 20;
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
