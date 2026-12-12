//! The scheduler.
extern crate alloc;
use crate::lapic;
use crate::process::ctx;
use proka_kernel_core::process::scheduler::SCHEDULER;
use x86_64::structures::idt::InterruptStackFrame;

/// The task switcher
///
/// The order of the steps below is not free to change: the frame of the
/// leaving task is written back into its thread control block, and only then
/// the scheduler is asked for the next task. The scheduler guard is dropped
/// before the jump, because `iretq` abandons this stack frame and a live guard
/// would never be released.
#[unsafe(no_mangle)]
pub extern "x86-interrupt" fn switch_task(stack: InterruptStackFrame) {
    // First, we should save the stack info before switching stack...
    let rbp_cur: u64;
    let cr3: u64;
    unsafe {
        core::arch::asm!(
            "mov {cr3}, cr3",
            "mov cr3, {krnl_pml4}", // Fixed addr, safe
            "mfence",
            "mov {rbp}, rbp",
            krnl_pml4 = in(reg) 0x100000u64,
            cr3 = out(reg) cr3,
            rbp = out(reg) rbp_cur,
        );
    }
    let stack_base = rbp_cur as *const u64;

    // Acknowledge the timer interrupt right after switching to the kernel page
    // table. This is the actual fix for "the APIC timer only fires once".
    lapic::eoi();

    // Rebuild the whole frame of the task which is leaving the CPU. Since we
    // entered this function, the compiler has pushed every general register
    // onto the stack, and the base pointer moved, so they are read by offset.
    let mut context = [0usize; ctx::LEN];
    unsafe {
        context[ctx::RBP] = stack_base.offset(0).read_volatile() as usize;
        context[ctx::R15] = stack_base.offset(-1).read_volatile() as usize;
        context[ctx::R14] = stack_base.offset(-2).read_volatile() as usize;
        context[ctx::R13] = stack_base.offset(-3).read_volatile() as usize;
        context[ctx::R12] = stack_base.offset(-4).read_volatile() as usize;
        context[ctx::R11] = stack_base.offset(-5).read_volatile() as usize;
        context[ctx::R10] = stack_base.offset(-6).read_volatile() as usize;
        context[ctx::R9] = stack_base.offset(-7).read_volatile() as usize;
        context[ctx::R8] = stack_base.offset(-8).read_volatile() as usize;
        context[ctx::RDI] = stack_base.offset(-9).read_volatile() as usize;
        context[ctx::RSI] = stack_base.offset(-10).read_volatile() as usize;
        context[ctx::RDX] = stack_base.offset(-11).read_volatile() as usize;
        context[ctx::RCX] = stack_base.offset(-12).read_volatile() as usize;
        context[ctx::RBX] = stack_base.offset(-13).read_volatile() as usize;
        context[ctx::RAX] = stack_base.offset(-14).read_volatile() as usize;
    }
    context[ctx::RIP] = stack.instruction_pointer.as_u64() as usize;
    context[ctx::RSP] = stack.stack_pointer.as_u64() as usize;
    context[ctx::RFLAGS] = stack.cpu_flags.bits() as usize;
    context[ctx::CS] = stack.code_segment.0 as usize;
    context[ctx::SS] = stack.stack_segment.0 as usize;

    // Ask the scheduler which task runs next. `try_lock` is used on purpose: a
    // task which was interrupted while it held the scheduler lock must not
    // turn this interrupt into a deadlock, so the switch is just skipped.
    let Some((next_ctx, next_table)) = SCHEDULER.try_lock().and_then(|mut scheduler| {
        let context_vec = context.to_vec();
        scheduler.next_task(cr3 as usize, context_vec)
    }) else {
        unsafe { core::arch::asm!("mov cr3, {0}", in(reg) cr3, options(nostack)) }
        return;
    };

    let mut stack_buf: [usize; ctx::LEN] = [0; ctx::LEN];
    stack_buf.copy_from_slice(&next_ctx[..]);
    drop(next_ctx);

    // Restore the frame of the next task, then leave the kernel by `iretq`.
    // Nothing below this block executes, the frame is abandoned on purpose.
    unsafe {
        core::arch::asm!(
            // Push return stack
            "push qword ptr [rdi + {off_ss}]",
            "push qword ptr [rdi + {off_rsp}]",
            "push qword ptr [rdi + {off_rflags}]",
            "push qword ptr [rdi + {off_cs}]",
            "push qword ptr [rdi + {off_rip}]",
            // Switch table
            "mov cr3, rax",
            "mfence",
            // Restore all registers
            "mov rax, qword ptr [rdi + {off_rax}]",
            "mov rbx, qword ptr [rdi + {off_rbx}]",
            "mov rcx, qword ptr [rdi + {off_rcx}]",
            "mov rdx, qword ptr [rdi + {off_rdx}]",
            "mov rsi, qword ptr [rdi + {off_rsi}]",
            "mov rbp, qword ptr [rdi + {off_rbp}]",
            "mov r8, qword ptr [rdi + {off_r8}]",
            "mov r9, qword ptr [rdi + {off_r9}]",
            "mov r10, qword ptr [rdi + {off_r10}]",
            "mov r11, qword ptr [rdi + {off_r11}]",
            "mov r12, qword ptr [rdi + {off_r12}]",
            "mov r13, qword ptr [rdi + {off_r13}]",
            "mov r14, qword ptr [rdi + {off_r14}]",
            "mov r15, qword ptr [rdi + {off_r15}]",
            "mov rdi, qword ptr [rdi + {off_rdi}]",
            "iretq",

            off_rax = const ctx::RAX * 8,
            off_rbx = const ctx::RBX * 8,
            off_rcx = const ctx::RCX * 8,
            off_rdx = const ctx::RDX * 8,
            off_rsi = const ctx::RSI * 8,
            off_rdi = const ctx::RDI * 8,
            off_rbp = const ctx::RBP * 8,
            off_r8 = const ctx::R8 * 8,
            off_r9 = const ctx::R9 * 8,
            off_r10 = const ctx::R10 * 8,
            off_r11 = const ctx::R11 * 8,
            off_r12 = const ctx::R12 * 8,
            off_r13 = const ctx::R13 * 8,
            off_r14 = const ctx::R14 * 8,
            off_r15 = const ctx::R15 * 8,
            off_rip = const ctx::RIP * 8,
            off_cs = const ctx::CS * 8,
            off_rflags = const ctx::RFLAGS * 8,
            off_rsp = const ctx::RSP * 8,
            off_ss = const ctx::SS * 8,

            in("rdi") &stack_buf,
            in("rax") next_table,
        );
    }
}
