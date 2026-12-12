//! Generic scheduler usable value.
extern crate alloc;
use crate::process::ProcControlBlk;
use crate::process::{PROCTABLE, ProcType, Status};
use alloc::vec::Vec;
use spin::{Mutex, MutexGuard};

/// Global Scheduler statics
pub static SCHEDULER: Mutex<Scheduler> = Mutex::new(Scheduler::new());

/// The global scheduler.
#[derive(Debug)]
pub struct Scheduler {
    /// The scheduler queue.
    queue: Vec<TaskDescriptor>,

    /// The current index of scheduling tasks
    sche_idx: usize,

    /// Whether a task has ever been dispatched.
    ///
    /// Before the first dispatch the CPU runs the boot code, whose frame does
    /// not belong to any task, so it must not be written back into the task the
    /// scheduler is about to start.
    dispatched: bool,
}

impl Scheduler {
    /// Create a new scheduler method.
    pub(crate) const fn new() -> Self {
        Self {
            queue: Vec::new(),
            sche_idx: 0,
            dispatched: false,
        }
    }

    /// Put a task into the tail of the queue.
    pub fn push(&mut self, desc: TaskDescriptor) {
        self.queue.push(desc);
    }

    /// Drop every task which belongs to the process `id`.
    ///
    /// The current index is clamped afterwards, because the queue may have
    /// become shorter than the slot we were standing on.
    pub fn remove(&mut self, id: u16) {
        self.queue.retain(|desc| desc.id != id);
        if self.sche_idx >= self.queue.len() {
            self.sche_idx = 0;
        }
        if self.queue.is_empty() {
            self.dispatched = false;
        }
    }

    /// Drop the whole queue, used by the power actions.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.sche_idx = 0;
        self.dispatched = false;
    }

    /// Get the descriptor of the task which owns the CPU right now.
    pub fn current(&self) -> Option<TaskDescriptor> {
        if !self.dispatched {
            return None;
        }
        self.queue.get(self.sche_idx).copied()
    }

    /// Get the **NEXT** task's context.
    ///
    /// The `context` which is passed in is the frame of the task which is
    /// leaving the CPU. It is written back into its thread control block
    /// before the next task is picked, so the caller never has to hold the
    /// process table lock itself.
    ///
    /// Returns the context and table address of the next task.
    pub fn next_task(&mut self, table: usize, context: Vec<usize>) -> Option<(Vec<usize>, usize)> {
        // Check: is there any task at all?
        let len = self.queue.len();
        if len == 0 {
            return None;
        }

        // The very first dispatch enters the task with the frame it was born
        // with, there is no context to write back yet.
        if !self.dispatched {
            let desc = self.queue[0];
            let mut proctable = PROCTABLE.lock();
            let pidx = proctable.iter().position(|pcb| pcb.id == desc.id)?;
            let proc = proctable.get_mut(pidx)?;
            let next_ctx = proc.threads.get(desc.thread_idx)?.context.clone();
            let next_table = proc.current_table;
            proc.status = Status::Running;

            self.sche_idx = 0;
            self.dispatched = true;
            return Some((next_ctx, next_table));
        }

        // Get each descriptors
        let mut proctable = PROCTABLE.lock();
        let cur_desc = self.queue[self.sche_idx];
        let next_slot = self.find_next_ready(&proctable)?;
        let next_desc = self.queue[next_slot];

        // Get each PCB
        let cur_pidx = proctable.iter().position(|pcb| pcb.id == cur_desc.id)?;
        let next_pidx = proctable.iter().position(|pcb| pcb.id == next_desc.id)?;

        // Write back the context of this process
        {
            let cur_proc = proctable.get_mut(cur_pidx)?;
            let cur_thread = cur_proc.threads.get_mut(cur_desc.thread_idx)?;
            cur_thread.context = context;

            // Write back the current page table
            cur_proc.current_table = table;
            cur_proc.status = Status::Ready;
        }

        // Get the next process context
        let next_proc = proctable.get_mut(next_pidx)?;
        let next_ctx = next_proc.threads.get(next_desc.thread_idx)?.context.clone();
        let next_table = next_proc.current_table;
        next_proc.status = Status::Running;

        self.sche_idx = next_slot;
        Some((next_ctx, next_table))
    }

    /// Find next ready pcb, round-robin.
    /// Returns index of next ready pcb, or None if none ready.
    fn find_next_ready<'a>(
        &mut self,
        table: &'a MutexGuard<'a, Vec<ProcControlBlk>>,
    ) -> Option<usize> {
        let len = self.queue.len();
        if len == 0 {
            return None;
        }
        let start = (self.sche_idx + 1) % len;
        let mut origin = start;

        loop {
            let pcb = {
                let desc: TaskDescriptor = self.queue[origin];
                let pidx: usize = table
                    .iter()
                    .position(|pcb: &ProcControlBlk| pcb.id == desc.id)?;
                &table[pidx]
            };
            match pcb.status {
                Status::Exited => {
                    // Remove from queue
                    self.remove(origin as u16);
                    if origin >= self.queue.len() {
                        origin = 0;
                    }
                }
                Status::Suspend | Status::Running => {
                    origin = (origin + 1) % self.queue.len();
                }
                _ => {
                    return Some(origin);
                }
            }
            // No ready queue was found...
            if origin == start {
                return None;
            }
        }
    }
}

/// The task descriptor.
#[derive(Debug, Clone, Copy)]
pub struct TaskDescriptor {
    /// The task type.
    pub typ: ProcType,

    /// The process ID.
    pub id: u16,

    /// The thread index.
    pub thread_idx: usize,
}

impl TaskDescriptor {
    pub const fn new() -> Self {
        Self {
            typ: ProcType::Normal,
            id: 0,
            thread_idx: 0,
        }
    }

    /// Build a descriptor from the given process info.
    pub const fn from_proc(typ: ProcType, id: u16, thread_idx: usize) -> Self {
        Self {
            typ,
            id,
            thread_idx,
        }
    }
}
