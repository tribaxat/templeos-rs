//! Identity-mapped page tables with 2 MB pages. Only this module writes CR3; `user` holds the
//! modern profile's tables (AD6).
//! Original: `Kernel/Mem/PageTables.HC`.
pub mod user;

use crate::boot::BootInfo;
use crate::log;
use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;
use x86_64::PhysAddr;
use x86_64::VirtAddr;
use x86_64::instructions::{interrupts::without_interrupts, tlb};
use x86_64::registers::control::{Cr0, Cr3, Cr3Flags, Cr4};
use x86_64::registers::model_specific::Efer;
use x86_64::registers::model_specific::Msr;
use x86_64::structures::paging::PhysFrame;

const PAGE: u64 = 4096;
const MB2: u64 = 2 << 20;
const GB: u64 = 1 << 30;
static ROOT: AtomicU64 = AtomicU64::new(0);
static DIRECTORIES: AtomicU64 = AtomicU64::new(0);
static TABLE_END: AtomicU64 = AtomicU64::new(0);
/// Two zeroed table pages (a PDPT and a page directory) for MMIO regions above the
/// identity map, all in one gigabyte.
static HIGH_TABLES: AtomicU64 = AtomicU64::new(0);
/// That gigabyte (address >> 30) once `map_high` has used the tables; `u64::MAX` before.
static HIGH_GB: AtomicU64 = AtomicU64::new(u64::MAX);
static MAPPED_TOP: AtomicU64 = AtomicU64::new(0);
static MMIO_LOCK: AtomicBool = AtomicBool::new(false);
static AP_TABLE_USERS: AtomicBool = AtomicBool::new(false);

/// No cache-type changes after an AP may have consumed the shared page tables.
/// Parked APs do not provide a cache/TLB shootdown protocol; this seal is permanent.
pub fn seal_mmio_for_aps() {
    AP_TABLE_USERS.store(true, Ordering::Release);
}

// AP mode transition writes CR0/CR3/CR4 and EFER here, under the same owner as
// BSP paging. The low-page GDT is temporary; cpu::init_secondary loads the final tables.
global_asm!(include_str!("ap_trampoline.S"),
    slot_size = const size_of::<crate::ap_startup::Slot>(),
    pending = const crate::ap_startup::PENDING,
    starting = const crate::ap_startup::STARTING,
    state = const crate::ap_startup::STATE_OFFSET,
    stack = const crate::ap_startup::STACK_OFFSET,
);

unsafe extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
    static ap_trampoline_32: u8;
    static ap_trampoline_64: u8;
    static ap_trampoline_gdt: u8;
    static ap_trampoline_gdt_base: u8;
    static ap_trampoline_jump32: u8;
    static ap_trampoline_jump64: u8;
    static ap_trampoline_params: u8;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ApParams {
    root: u64,
    count: u64,
    slots: u64,
    entry: u64,
    lapic: u64,
    pat: u64,
    has_pat: u64,
}
const _: () = assert!(size_of::<ApParams>() == 56);
const _: () = assert!(core::mem::offset_of!(ApParams, pat) == 40);
const _: () = assert!(core::mem::offset_of!(ApParams, has_pat) == 48);

/// Build the immutable page before any IPI. Only a boot-reserved LOADER_DATA page
/// may be passed. Kept forever so a timed-out AP can still arrive safely.
pub fn prepare_ap_page(
    page: u64,
    top: u64,
    slots: u64,
    count: usize,
    entry: u64,
    lapic: u64,
) -> Result<(), &'static str> {
    let root = Cr3::read().0.start_address().as_u64();
    let has_pat = core::arch::x86_64::__cpuid(1).edx & (1 << 16) != 0;
    // SAFETY: CPUID gated the PAT MSR read. APs copy this while paging/caching
    // are disabled, before they can use shared PAT-indexed page-table entries.
    let pat = if has_pat {
        unsafe { Msr::new(0x277).read() }
    } else {
        0
    };
    if !crate::ap_startup::low_page_valid(page)
        || root > u32::MAX as u64
        || count == 0
        || count >= klib::hc::MP_PROCESSORS_NUM as usize
        || entry >= top
        || lapic >= top
        || slots >= top
    {
        return Err("AP bootstrap address or count is unsupported");
    }
    let start = &raw const ap_trampoline_start as usize;
    let size = (&raw const ap_trampoline_end as usize)
        .checked_sub(start)
        .filter(|&n| n <= 4096)
        .ok_or("AP trampoline exceeds its page")?;
    let offset = |symbol: *const u8| -> Result<usize, &'static str> {
        (symbol as usize)
            .checked_sub(start)
            .filter(|&n| n < size)
            .ok_or("AP trampoline offset is invalid")
    };
    let target32 = page + offset(&raw const ap_trampoline_32)? as u64;
    let target64 = page + offset(&raw const ap_trampoline_64)? as u64;
    let gdt = page + offset(&raw const ap_trampoline_gdt)? as u64;
    let patches = [
        (offset(&raw const ap_trampoline_gdt_base)?, gdt as u32),
        (offset(&raw const ap_trampoline_jump32)?, target32 as u32),
        (offset(&raw const ap_trampoline_jump64)?, target64 as u32),
    ];
    let params = offset(&raw const ap_trampoline_params)?;
    if patches.iter().any(|(at, _)| at + 4 > size) || params + size_of::<ApParams>() > size {
        return Err("AP trampoline patch overruns its image");
    }
    // SAFETY: the caller verified exclusive boot ownership of this identity-mapped
    // page. The linker symbols bound the code, and each patch was checked above.
    unsafe {
        let dst = page as *mut u8;
        dst.write_bytes(0, 4096);
        core::ptr::copy_nonoverlapping(start as *const u8, dst, size);
        for (at, value) in patches {
            dst.add(at).cast::<u32>().write_unaligned(value);
        }
        dst.add(params)
            .cast::<ApParams>()
            .write_unaligned(ApParams {
                root,
                count: count as u64,
                slots,
                entry,
                lapic,
                pat,
                has_pat: has_pat as u64,
            });
    }
    Ok(())
}

/// The end of the identity map: RAM, the frame buffer and at least the low 4 GB.
fn top(boot: &BootInfo) -> u64 {
    (4 * GB)
        .max(boot.ram_top)
        .max(boot.fb.base + boot.fb.size)
        .next_multiple_of(MB2)
}

/// Builds the tables and switches to them. Returns the end of the mapped space.
///
/// The map covers address 0 up to the end of RAM and of the frame buffer, and at least the low
/// 4 GB, where the devices are (the original maps all RAM plus 4 GB, `PageTables.HC:23`).
/// The tables come out of a conventional-memory descriptor, which shrinks, so the memory
/// map never offers them to the heap.
pub fn init(boot: &mut BootInfo) -> Result<u64, &'static str> {
    let top = top(boot);
    let dirs = top.div_ceil(GB); // page directories, 1 GB each
    let pdpts = dirs.div_ceil(512);
    if pdpts > 512 {
        return Err("physical memory does not fit in one PML4");
    }
    // Plus a spare PDPT and page directory for one MMIO region above `top` (map_mmio).
    let pages = 1 + pdpts + dirs + 2;
    if Cr4::read_raw() & 1 << 12 != 0 {
        return Err("the firmware runs with 5-level paging");
    }

    let base =
        crate::dma::carve(boot, pages, u64::MAX).ok_or("no free memory for the page tables")?;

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
    ROOT.store(base, Ordering::Relaxed);
    DIRECTORIES.store(base + PAGE * (1 + pdpts), Ordering::Relaxed);
    TABLE_END.store(base + pages * PAGE, Ordering::Relaxed);
    HIGH_TABLES.store(base + (pages - 2) * PAGE, Ordering::Relaxed);
    MAPPED_TOP.store(top, Ordering::Release);
    Ok(top)
}

/// Changes only existing 2-MiB identity leaves and never adds an alias. One region wholly
/// above the identity map and inside one 1 GiB-aligned gigabyte, such as a 64-bit BAR that
/// the firmware placed high, gets new strong-UC identity leaves in the two table pages that
/// `init` kept for it. Coarse pages sharing RAM, firmware data/code or the framebuffer are
/// refused; page splitting needs a separately owned fallible page-table allocator.
///
/// # Safety
/// CPU0 is the sole active CPU using these tables, with no other virtual aliases
/// of the physical region. The caller owns/quiesced the device and has established
/// that the supplied BAR bus address is a physical address on this platform.
/// `boot` is the unchanged memory map from this boot after paging::init. No other
/// device/user may access the affected region during the cache transition.
#[allow(dead_code)] // Called by the PCI owner when controller integration lands.
pub unsafe fn map_mmio(base: u64, size: u64, boot: &BootInfo) -> Result<*mut u8, &'static str> {
    if user::kernel_root() != 0 {
        return user::map_mmio(base, size); // the modern profile's own tables
    }
    if AP_TABLE_USERS.load(Ordering::Acquire) {
        return Err("MMIO cache changes are sealed while APs share the page tables");
    }
    let top = MAPPED_TOP.load(Ordering::Acquire);
    let end = base.checked_add(size).ok_or("MMIO extent wraps")?;
    let lo = base & !(MB2 - 1);
    let hi = end.checked_add(MB2 - 1).ok_or("MMIO extent wraps")? & !(MB2 - 1);
    let high = lo >= top;
    if base == 0
        || size == 0
        || hi > top && !high
        || hi > 1 << 47
        || hi - lo > GB
        || high && lo >> 30 != (hi - 1) >> 30
    {
        return Err("MMIO extent is empty, unmapped or exceeds the 1 GiB bound");
    }
    let overlaps = |start: u64, end: u64| start < hi && lo < end;
    let root = ROOT.load(Ordering::Relaxed);
    if overlaps(root, TABLE_END.load(Ordering::Relaxed))
        || overlaps(boot.fb.base, boot.fb.base + boot.fb.size)
        || overlaps(crate::dma::range().0, crate::dma::range().1)
    {
        return Err("MMIO page shares page tables, framebuffer or DMA pages");
    }
    let image = crate::mem::image();
    if overlaps(image.0, image.1) {
        return Err("MMIO page shares the kernel image");
    }
    for d in boot.map.entries() {
        if overlaps(d.phys_start, d.phys_start + d.page_count * PAGE)
            && !matches!(d.ty, MemoryType::MMIO | MemoryType::RESERVED)
        {
            return Err("MMIO page shares RAM or firmware-owned memory");
        }
    }
    // CPUID leaf 1 is available on x86-64; it gates the PAT MSR read.
    if core::arch::x86_64::__cpuid(1).edx & (1 << 16) == 0 {
        return Err("PAT is unavailable");
    }
    without_interrupts(|| {
        if MMIO_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err("MMIO mapping is busy");
        }
        struct Unlock;
        impl Drop for Unlock {
            fn drop(&mut self) {
                MMIO_LOCK.store(false, Ordering::Release);
            }
        }
        let _unlock = Unlock;
        if Cr3::read_raw().0.start_address().as_u64() != root {
            return Err("page tables have changed");
        }
        // SAFETY: PAT support was checked above. Do not reprogram firmware PAT:
        // require index 3 (PAT=0, PCD=PWT=1) to already be strong UC, not UC-.
        if unsafe { Msr::new(0x277).read() } >> 24 & 0xff != 0 {
            return Err("PAT index 3 is not UC");
        }
        if high {
            return map_high(root, lo, hi).map(|()| base as *mut u8);
        }
        let directories = DIRECTORIES.load(Ordering::Relaxed) as *mut u64;
        // Validate every leaf before changing any. init allocated contiguous
        // directories covering exactly MAPPED_TOP; no allocations/callbacks here.
        for address in (lo..hi).step_by(MB2 as usize) {
            let pdpt = root + PAGE * (1 + (address >> 39));
            let directory = DIRECTORIES.load(Ordering::Relaxed) + PAGE * (address >> 30);
            // SAFETY: these expected table addresses/indexes are inside init's
            // retained allocation; no pointer is followed from untrusted entries.
            let (l4, l3) = unsafe {
                (
                    (root as *const u64)
                        .add((address >> 39) as usize)
                        .read_volatile(),
                    (pdpt as *const u64)
                        .add(((address >> 30) & 511) as usize)
                        .read_volatile(),
                )
            };
            if l4 & 0x81 != 1
                || l4 & 0x000f_ffff_ffff_f000 != pdpt
                || l3 & 0x81 != 1
                || l3 & 0x000f_ffff_ffff_f000 != directory
            {
                return Err("MMIO hierarchy is not the expected identity map");
            }
            // SAFETY: address is in the unchanged init identity map and indexes
            // a directory entry inside its retained page-table allocation.
            let entry = unsafe { directories.add((address / MB2) as usize).read_volatile() };
            if entry & 0x81 != 0x81 || entry & 0x000f_ffff_ffe0_0000 != address {
                return Err("MMIO leaf is not the expected identity large page");
            }
        }
        // SAFETY: privileged CPU0, sole active user, no aliases; cache writeback
        // precedes the WB->UC transition. No access to the target region occurs
        // here. Preserve permissions/address, select PAT index 3, then invalidate
        // each changed translation before exposing the pointer.
        unsafe {
            core::arch::asm!("wbinvd", options(nostack, preserves_flags));
            for address in (lo..hi).step_by(MB2 as usize) {
                let entry = directories.add((address / MB2) as usize);
                entry.write_volatile((entry.read_volatile() & !(1 << 12)) | 0x18);
                tlb::flush(VirtAddr::new(address));
            }
            core::arch::asm!("wbinvd", options(nostack, preserves_flags));
        }
        Ok(base as *mut u8)
    })
}

/// New strong-UC identity leaves for `lo..hi`, wholly above the identity map and inside
/// one gigabyte, in the spare tables of `init`. Every high region must lie in the gigabyte
/// of the first: OVMF puts all 64-bit BARs together (NVMe and xHCI on q35 share one 2 MiB
/// leaf). A leaf already present must be the same UC identity leaf. Called by `map_mmio`
/// under its lock.
fn map_high(root: u64, lo: u64, hi: u64) -> Result<(), &'static str> {
    let spare = HIGH_TABLES.load(Ordering::Relaxed);
    let (gb, used) = (lo >> 30, HIGH_GB.load(Ordering::Relaxed));
    if spare == 0 {
        return Err("no spare tables for MMIO above the identity map");
    }
    if used != u64::MAX && used != gb {
        return Err("MMIO above the identity map must share one gigabyte");
    }
    let (spare_pdpt, spare_dir) = (spare as *mut u64, (spare + PAGE) as *mut u64);
    let addr = |e: u64| e & 0x000f_ffff_ffff_f000;
    // Present, writable, user, PWT and PCD (PAT index 3, checked UC), large.
    let leaf = |a: u64| a | 0x9F;
    // SAFETY: the root and the PDPTs that `init` built, and the two spare pages, belong to
    // the page tables alone; the entries named here lie inside them (indexes below 512).
    // A leaf written here had no translation before, so no cached line or TLB entry holds
    // it; a leaf already present is left as it is.
    unsafe {
        let dir = |a: u64| spare_dir.add(((a >> 21) & 511) as usize);
        for a in (lo..hi).step_by(MB2 as usize) {
            let e = dir(a).read_volatile();
            if e != 0 && e != leaf(a) {
                return Err("MMIO leaf above the identity map maps something else");
            }
        }
        if used == u64::MAX {
            let l4 = (root as *mut u64).add((lo >> 39) as usize);
            let l4e = l4.read_volatile();
            let pdpt = match l4e {
                0 => spare_pdpt,
                e if e & 0x81 == 1 => addr(e) as *mut u64,
                _ => return Err("MMIO hierarchy is not the expected identity map"),
            };
            let l3 = pdpt.add(((lo >> 30) & 511) as usize);
            if l3.read_volatile() != 0 {
                return Err("MMIO gigabyte is already mapped");
            }
            if l4e == 0 {
                l4.write_volatile(spare | 7);
            }
            for a in (lo..hi).step_by(MB2 as usize) {
                dir(a).write_volatile(leaf(a));
            }
            l3.write_volatile(spare_dir as u64 | 7);
            HIGH_GB.store(gb, Ordering::Relaxed);
        } else {
            for a in (lo..hi).step_by(MB2 as usize) {
                if dir(a).read_volatile() == 0 {
                    dir(a).write_volatile(leaf(a));
                }
            }
        }
        for a in (lo..hi).step_by(MB2 as usize) {
            tlb::flush(VirtAddr::new(a));
        }
    }
    Ok(())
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
