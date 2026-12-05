//! The process system.
extern crate alloc;
use crate::memory::IdentityPageTableMapper;
use crate::memory::PDPT_HPROC_ADDR;
use crate::memory::PML4_ADDR;
use crate::memory::framealloc::FRAME_ALLOCATOR;
use crate::memory::paging::PDPT_HIGH_ADDR;
use crate::tables::gdt::GDT;
use alloc::{vec, vec::Vec};
use log::{trace, warn};
use proka_exec::sections::SectionFlag;
use proka_exec::{Parser, header::ExecMode};
use proka_kernel_core::process::{PROCTABLE, ProcControlBlk, ThreadControlBlk};
pub use proka_kernel_core::process::{ProcType, Status};
use proka_kernel_core::scheduler::{SCHEDULER, TaskDescriptor};
use x86_64::registers::rflags::RFlags;
use x86_64::structures::paging::mapper::CleanUp;
use x86_64::structures::paging::{
    MappedPageTable, Mapper, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr, align_up};

/// The max process numbers
pub const MAX_PS: usize = 16384;

/// The error of operations of process.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The memory is not enough to create process.
    MemoryNotEnough,

    /// The address is not aligned.
    AddressNotAligned,

    /// The process is not exist.
    ProcessNotExist,

    /// The index is invalid.
    InvalidIndex,

    /// The PKE format is invalid.
    InvalidFormat,

    /// An error about page table.
    PageError,
}

/// Data about a section.
#[derive(Debug, Clone, Copy)]
struct SectionData {
    pub addr: u64,
    pub pages: u64,
    pub executable: bool,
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

/// Create a process and push it into the process list by passing a valid
/// PKE format data.
///
/// # Safety
/// Caller must ensure that the data is already mapped.
///
/// # Note
/// Certain arguments are not required for specific process domains.
///
/// If an unsupported process domain is provided, it will be ignored,
/// and process creation will continue normally.
pub unsafe fn create(data: &[u8], priority: u8) -> Result<(), Error> {
    // First, parse the current data
    let mut section_info: Vec<SectionData> = Vec::new(); // (addr, pages)
    let parser = Parser::init(data).map_err(|_| Error::InvalidFormat)?;

    // Check: Is this is a valid PKE format
    if parser.validate().is_err() {
        warn!("Validation not passed, aborting process creation...");
        return Err(Error::InvalidFormat);
    }
    trace!("Process: data validation passed");

    // Decide the process type through the header info
    let proctype = if parser.header().mode.contains(ExecMode::CoreDrv) {
        ProcType::Driver
    } else {
        ProcType::Normal
    };

    // Do PKE loading
    let entry_sec = parser.header().entry_sec as usize;
    let mut entry_slot: Option<usize> = None;
    for (sec_idx, section_index) in parser.sections().enumerate() {
        let section = parser.sections().get_hdr_secindex(section_index);
        // Check is current section loadable
        if !section.flag.contains(SectionFlag::LOADABLE) {
            trace!("This section is not loadable, passing...");
            continue;
        }

        // Get the page needed
        let len = section.size;
        let pages = align_up(section.size as u64, 4096) / 4096;
        let frame = match FRAME_ALLOCATOR.lock().allocate_contiguous(pages as usize) {
            Some(frame) => frame,
            None => return Err(Error::MemoryNotEnough),
        };
        let addr = frame.start_address().as_u64();

        // Remember where the entry section landed, its virtual address is
        // only known after all of them are placed.
        if sec_idx == entry_sec && entry_slot.is_none() {
            entry_slot = Some(section_info.len());
        }

        // Construct and push into data
        let info = SectionData {
            addr,
            pages,
            executable: section.flag.contains(SectionFlag::EXECABLE),
        };
        section_info.push(info);

        // Create up a slice that will copy into
        // SAFETY: This address is alreadt mapped and writable
        let slice = unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len as usize) };
        slice.copy_from_slice(&data[section.base as usize..(section.base + len) as usize]);
        trace!("Slice length: {}, content: {:?}", slice.len(), slice);
    }

    trace!("Section iteration has completed.");

    // Get the entry point
    let entry_off = parser.header().entry_off as usize;

    // After collecting info, its time to make up a page table.
    // But first, we need to make up an PML4
    let pml4: u64 = match FRAME_ALLOCATOR.lock().allocate_contiguous(1) {
        Some(frame) => frame.start_address().as_u64(),
        None => return Err(Error::MemoryNotEnough),
    };

    // Copy kernel's PML4 to do more handling
    // SAFETY: This address of PML4 is exist and target was allocated
    let pml4_table = unsafe {
        core::ptr::copy(PML4_ADDR as *const PageTable, pml4 as *mut PageTable, 1);
        &mut *(pml4 as *mut PageTable)
    };
    pml4_table.zero();
    if proctype == ProcType::Driver {
        // This defend driver write the kernel's page table to prevent
        // table was destoryed.
        pml4_table[256].set_addr(
            PhysAddr::new(PDPT_HPROC_ADDR),
            PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
        );
    } else {
        pml4_table[256].set_addr(
            PhysAddr::new(PDPT_HIGH_ADDR),
            PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
        );
    }
    let mut proc_mapper = unsafe { MappedPageTable::new(pml4_table, IdentityPageTableMapper) };

    // Time to allocate 2MiB for stack
    const STACK_PAGES: usize = 2; // Pages of stack needed
    let stack_base = match FRAME_ALLOCATOR.lock().allocate_contiguous(STACK_PAGES) {
        Some(frame) => frame.start_address().as_u64(),
        None => return Err(Error::MemoryNotEnough),
    };

    for i in 0..STACK_PAGES as u64 {
        let virt_addr = VirtAddr::new(i * 0x1000 + 0x7fffffffe000);
        let page = Page::<Size4KiB>::containing_address(virt_addr);
        let phys_addr = PhysAddr::new(i * 0x1000 + stack_base);
        let frame = PhysFrame::<Size4KiB>::containing_address(phys_addr);
        let flags = if proctype == ProcType::Driver {
            PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE
        } else {
            PageTableFlags::PRESENT
                | PageTableFlags::WRITABLE
                | PageTableFlags::NO_EXECUTE
                | PageTableFlags::USER_ACCESSIBLE
        };
        trace!("Mapping frame: {:?}, Page: {:?}...", frame, page);

        // SAFETY: All frame are allocated by allocator and it's currently not in use
        unsafe {
            proc_mapper
                .map_to(page, frame, flags, &mut *FRAME_ALLOCATOR.lock())
                .map_err(|e| {
                    warn!("Failed to map within error \"{:?}\"", e);
                    Error::PageError
                })?
                .ignore();
        }
    }
    trace!("Stack mapping has been completed.");

    // Then, let's put each sections by order...
    let mut current_page: u64 = 0;
    for info in &section_info {
        for i in 0..info.pages {
            let virt_addr = VirtAddr::new(0x200000 + (current_page + i) * 0x1000);
            let page = Page::<Size4KiB>::containing_address(virt_addr);
            let phys_addr = PhysAddr::new(info.addr + i * 0x1000);
            let frame = PhysFrame::<Size4KiB>::containing_address(phys_addr);
            let flags = if info.executable {
                // For ring3/userapp, we still need add user accessable
                let basic = PageTableFlags::PRESENT;
                if proctype == ProcType::Normal {
                    basic | PageTableFlags::USER_ACCESSIBLE
                } else {
                    basic
                }
            } else {
                let basic =
                    PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE;
                if proctype == ProcType::Normal {
                    basic | PageTableFlags::USER_ACCESSIBLE
                } else {
                    basic
                }
            };
            trace!("Mapping frame: {:?}, Page: {:?}", frame, page);

            // SAFETY: All frame are allocated and not in use
            unsafe {
                proc_mapper
                    .map_to(page, frame, flags, &mut *FRAME_ALLOCATOR.lock())
                    .map_err(|e| {
                        warn!("Failed to map with error \"{:?}\"", e);
                        Error::PageError
                    })?
                    .ignore();
            }

            // Add the current page counter...
            current_page += 1;
        }
    }

    // Now register the PCB and scheduler queue.
    let entry_slot = entry_slot.ok_or(Error::InvalidFormat)?;
    let base_pages: u64 = section_info[..entry_slot]
        .iter()
        .map(|info| info.pages)
        .sum();
    let entry = (0x200000 + base_pages * 0x1000 + entry_off as u64) as usize;

    let mut proctable = PROCTABLE.lock();
    let id = proctable
        .iter()
        .map(|pcb| pcb.id)
        .max()
        .map_or(0, |max| max.saturating_add(1));

    // Fill the segment part of the fresh frame, the general purpose registers
    // are zeroed by `ThreadControlBlk::new` already.
    let mut tcb = ThreadControlBlk::new(ctx::LEN);
    tcb.context[ctx::RIP] = entry;
    tcb.context[ctx::RSP] = 0x7FFFFFFF000;
    tcb.context[ctx::RBP] = 0x7FFFFFFF000;
    let selectors = GDT.1;
    let (code, data) = if proctype == ProcType::Driver {
        (selectors.kernel_code.0, selectors.kernel_data.0)
    } else {
        (selectors.user_code.0, selectors.user_data.0)
    };
    tcb.context[ctx::CS] = code as usize;
    tcb.context[ctx::SS] = data as usize;
    tcb.context[ctx::RFLAGS] = (RFlags::INTERRUPT_FLAG | RFlags::IOPL_LOW).bits() as usize;

    let pcb = ProcControlBlk {
        typ: proctype,
        id,
        current_table: pml4 as usize,
        origin_table: pml4 as usize,
        status: Status::Ready,
        priority,
        stack_bottom: 0x7fffffffe000,
        heap_bottom: 0x180000000,
        heap_range: Vec::new(),
        threads: vec![tcb],
    };
    proctable.push(pcb);

    // Hand the fresh task to the scheduler, otherwise it will never be picked.
    SCHEDULER
        .lock()
        .push(TaskDescriptor::from_proc(proctype, id, 0));

    Ok(())
}

/// Remove a process from the process list by its ID.
///
/// # Note
/// The page table of the process is released, and every task which belongs to
/// it is dropped from the scheduler queue as well.
pub fn remove(id: u16) -> Result<(), Error> {
    let mut proctable = PROCTABLE.lock();

    // Check is ID valid
    let Some(proc) = proctable.iter().find(|pcb| pcb.id == id) else {
        return Err(Error::ProcessNotExist);
    };

    // Clean up the page table...
    let pml4 = unsafe { &mut *(proc.origin_table as *mut PageTable) };
    let mut mapper = unsafe { MappedPageTable::new(pml4, IdentityPageTableMapper) };
    unsafe { mapper.clean_up(&mut *FRAME_ALLOCATOR.lock()) }

    proctable.retain(|pcb| pcb.id != id);
    drop(proctable);

    // Forget it in the scheduler too.
    SCHEDULER.lock().remove(id);
    Ok(())
}
