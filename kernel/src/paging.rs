//! Identity-mapped page tables with 2 MB pages. Only this module writes CR3.
//! Original: `Kernel/Mem/PageTables.HC`.
use crate::boot::BootInfo;
use crate::log;
use uefi::boot::MemoryType;
use uefi::mem::memory_map::{MemoryMap, MemoryMapMut};
use x86_64::PhysAddr;
use x86_64::registers::control::{Cr0, Cr3, Cr3Flags, Cr4};
use x86_64::registers::model_specific::Efer;
use x86_64::structures::paging::PhysFrame;

const PAGE: u64 = 4096;
const MB2: u64 = 2 << 20;
const GB: u64 = 1 << 30;

/// Builds the tables and switches to them. Returns the end of the mapped space.
///
/// The map covers address 0 up to the end of RAM and of the frame buffer, and at least the low
/// 4 GB, where the devices are (the original maps all RAM plus 4 GB, `PageTables.HC:23`).
/// The tables come out of a conventional-memory descriptor, which shrinks, so the memory
/// map never offers them to the heap.
pub fn init(boot: &mut BootInfo) -> Result<u64, &'static str> {
    let top = (4 * GB)
        .max(boot.ram_top)
        .max(boot.fb.base + boot.fb.size)
        .next_multiple_of(MB2);
    let dirs = top.div_ceil(GB); // page directories, 1 GB each
    let pdpts = dirs.div_ceil(512);
    if pdpts > 512 {
        return Err("physical memory does not fit in one PML4");
    }
    let pages = 1 + pdpts + dirs;
    if Cr4::read_raw() & 1 << 12 != 0 {
        return Err("the firmware runs with 5-level paging");
    }

    let mut base = None;
    for i in 0..boot.map.len() {
        if let Some(d) = boot.map.get_mut(i)
            && d.ty == MemoryType::CONVENTIONAL
            && d.phys_start >= 1 << 20
            && d.page_count >= pages
        {
            base = Some(d.phys_start);
            d.phys_start += pages * PAGE;
            d.page_count -= pages;
            break;
        }
    }
    let base = base.ok_or("no free memory for the page tables")?;

    // SAFETY: the pages are conventional memory just removed from the map, so nothing else owns
    // them, and the firmware's tables, still active, identity-map them. Page aligned, so aligned for u64.
    let table = unsafe { core::slice::from_raw_parts_mut(base as *mut u64, pages as usize * 512) };
    table.fill(0);
    let (pml4, rest) = table.split_at_mut(512);
    let (pdpt, dir) = rest.split_at_mut(pdpts as usize * 512);
    // Upper levels are 7 and leaves 0x87: present, writable, user, large (`PageTables.HC:102-147`).
    // No entry is no-execute, because code runs from the heap.
    for (i, e) in pml4.iter_mut().take(pdpts as usize).enumerate() {
        *e = (base + PAGE * (1 + i as u64)) | 7;
    }
    for (i, e) in pdpt.iter_mut().take(dirs as usize).enumerate() {
        *e = (base + PAGE * (1 + pdpts + i as u64)) | 7;
    }
    for (i, e) in dir.iter_mut().take((top / MB2) as usize).enumerate() {
        *e = (i as u64 * MB2) | 0x87;
    }

    // SAFETY: the new tables identity-map everything the firmware's tables did for the memory in
    // use: this image, the stack and the frame buffer all lie below `top`.
    // The control registers get the original's values instead of whatever the firmware left:
    // CR4 = PSE, PAE, PGE (`Kernel/KStart64.HC:45-47`) plus OSFXSR and OSXMMEXCPT, which SSE2 needs;
    // CR0 = PE, ET, NE, PG (`KernelA.HH:318`, `KStart64.HC:57-59`); EFER = long mode only.
    // CR4 goes first, because it turns off SMEP (every page is a user page) and CET (needs CR0.WP).
    // EFER goes last, because the firmware's tables use the no-execute bit.
    unsafe {
        Cr4::write_raw(0x6B0);
        Cr0::write_raw(0x8000_0031);
        Cr3::write(
            PhysFrame::containing_address(PhysAddr::new(base)),
            Cr3Flags::empty(),
        );
        // LME only, as `Kernel/KStart64.HC:50-54` writes it; the CPU keeps the read-only LMA set, so it reads 0x500.
        Efer::write_raw(0x100);
    }
    Ok(top)
}

/// Logs the paging state as `ref key=value` lines, the format of `tools/scripts/probes/CpuState.HC`.
pub fn log_state(addrs: &[u64]) {
    let (root, flags) = Cr3::read_raw();
    log!("ref cr0={:X}", Cr0::read_raw());
    log!("ref cr3.flags={:X}", flags);
    log!("ref cr4={:X}", Cr4::read_raw());
    log!("ref efer={:X}", Efer::read_raw());
    // Follows one entry to the next table. Entries that are absent or are large pages end the walk.
    let next = |entry: u64, index: u64| -> u64 {
        if entry & 0x81 != 1 {
            return 0;
        }
        // SAFETY: a present entry of the tables built by `init` points at one of its identity-mapped tables.
        unsafe {
            ((entry & 0x000F_FFFF_FFFF_F000) as *const u64)
                .add(index as usize & 511)
                .read()
        }
    };
    let pml4 = |a: u64| next(root.start_address().as_u64() | 1, a >> 39);
    log!("ref page_size={:X}", MB2);
    log!("ref pml4.flags={:X}", pml4(0) & 0xFDF); // without the accessed bit
    log!("ref pml3.flags={:X}", next(pml4(0), 0) & 0xFDF);
    for &a in addrs {
        // Without the accessed and dirty bits.
        log!(
            "ref pte.{:X}={:X}",
            a,
            next(next(pml4(a), a >> 30), a >> 21) & !0x60
        );
    }
}
