//! The modern profile's page tables (AD6, I54, docs/AD6-Process-Contract.md "Address spaces"):
//! a supervisor-only identity map of address 0 to the mapped top in PML4 entry 0, which every
//! address space shares, user pages in entries 1 to 255, and the frame pool all of them come
//! from. The compatibility tables of `paging::init` are never built in this profile.
use crate::boot::BootInfo;
use core::sync::atomic::{AtomicU64, Ordering};
use klib::sys::{E_INVAL, E_LIMIT};
use klib::uaccess;
use uefi::mem::memory_map::MemoryMap;
use x86_64::instructions::tlb;
use x86_64::registers::control::{Cr0, Cr3, Cr3Flags, Cr4};
use x86_64::registers::model_specific::Efer;
use x86_64::structures::paging::PhysFrame;
use x86_64::{PhysAddr, VirtAddr};

const PAGE: u64 = 4096;
const MB2: u64 = 2 << 20;
const GB: u64 = 1 << 30;
const P: u64 = 1;
const W: u64 = 2;
const U: u64 = 4;
const PS: u64 = 0x80;
const NX: u64 = 1 << 63;
const ADDR: u64 = 0x000F_FFFF_FFFF_F000;
/// The frame pool (user pages, page tables and kernel stacks) holds at least 64 MiB, the fixed
/// pool before X2, and otherwise all conventional memory above 1 MiB but what the heaps keep:
/// a quarter of it, and at least 256 MiB (I90).
const POOL_MIN: u64 = 16384;
const HEAP_KEEP: u64 = (256 << 20) / PAGE;
/// Frames one process may hold by default: user pages and page-table pages together, 16 MiB.
/// The supervisor may grant more at launch (X2).
pub const PROC_FRAMES: u64 = klib::app::GRANT_MIN as u64 * (1 << 20) / PAGE;
/// The kernel stacks: the last 2 MiB of PML4 entry 0, by 4 KiB pages, above the identity map.
const KSTACKS: u64 = uaccess::START - MB2;
/// Device registers (`map_mmio`): the 2 MiB below the kernel stacks, uncached 4 KiB pages.
const MMIO: u64 = KSTACKS - MB2;
/// PWT and PCD: PAT index 3, uncached.
const UC: u64 = 0x18;
/// An available bit: a user leaf whose frame the pool never gave, a device's register or DMA
/// page (AD22). Unmapping it never returns the frame, and it counts against no bound.
const BORROWED: u64 = 1 << 9;
/// The next free page of the MMIO window.
static MMIO_NEXT: AtomicU64 = AtomicU64::new(MMIO);
/// Each slot: an unmapped guard page, then the 32 KiB stack, then unmapped pages. The slots of
/// `MAX_PROCS` processes fill the window. 16 KiB overflowed when a timer tick arrived while a
/// `screen` call composed (#752).
const KSTACK_SLOT: u64 = 0x1_0000;
const KSTACK_PAGES: u64 = 8;
/// The slots of the 2 MiB window. `proc` asserts that `MAX_PROCS` fits.
pub const KSTACK_SLOTS: usize = (MB2 / KSTACK_SLOT) as usize;
/// What the supervisor leaves unused of its kernel stack, checked by [`kstack_unused`]'s caller.
pub const KSTACK_SPARE: u64 = 2 * PAGE;

/// The head of the free frames, each holding the address of the next; 0 ends the list.
static FREE: AtomicU64 = AtomicU64::new(0);
static FREE_COUNT: AtomicU64 = AtomicU64::new(0);
/// The kernel's PML4, with entry 0 only, and that entry, which every address space copies.
static ROOT: AtomicU64 = AtomicU64::new(0);
static KERNEL_ENTRY: AtomicU64 = AtomicU64::new(0);
/// The page table of the kernel-stack window.
static KSTACK_TABLE: AtomicU64 = AtomicU64::new(0);

/// A page table by its address.
///
/// # Safety
/// `addr` is a page-table frame of this module, identity-mapped, and no other reference to it
/// is alive.
unsafe fn table<'a>(addr: u64) -> &'a mut [u64; 512] {
    // SAFETY: as the caller promises; frames are page aligned.
    unsafe { &mut *(addr as *mut [u64; 512]) }
}

/// A zeroed frame of the pool. The modern kernel runs with interrupts off, so the list does
/// not change under it.
fn frame() -> Option<u64> {
    let f = FREE.load(Ordering::Relaxed);
    if f == 0 {
        return None;
    }
    // SAFETY: a free frame of the pool, identity-mapped, holds the next one's address and
    // belongs to nobody until it leaves the list here.
    unsafe {
        FREE.store((f as *const u64).read(), Ordering::Relaxed);
        (f as *mut u8).write_bytes(0, PAGE as usize);
    }
    FREE_COUNT.fetch_sub(1, Ordering::Relaxed);
    Some(f)
}

fn free_frame(f: u64) {
    // SAFETY: `f` is a pool frame its last owner gave up; nothing maps it for a process now.
    unsafe { (f as *mut u64).write(FREE.load(Ordering::Relaxed)) };
    FREE.store(f, Ordering::Relaxed);
    FREE_COUNT.fetch_add(1, Ordering::Relaxed);
}

/// Frames left in the pool.
pub fn free_frames() -> u64 {
    FREE_COUNT.load(Ordering::Relaxed)
}

/// The kernel image's executable pages, from its PE section table: up to 16 ranges.
fn code_ranges() -> Result<[(u64, u64); 16], &'static str> {
    let (base, end) = crate::mem::image();
    let mut ranges = [(0, 0); 16];
    // SAFETY: the firmware loaded the whole image, headers included; every offset below stays
    // inside the headers, whose size the loader checked.
    unsafe {
        let b = base as *const u8;
        let u16_at = |o: usize| b.add(o).cast::<u16>().read_unaligned() as usize;
        let u32_at = |o: usize| b.add(o).cast::<u32>().read_unaligned() as u64;
        let nt = u32_at(0x3C) as usize;
        let (count, opt) = (u16_at(nt + 6), u16_at(nt + 20));
        if u32_at(nt + 24 + 32) != PAGE || count > ranges.len() {
            return Err("the kernel image's sections are not page aligned");
        }
        for (i, r) in ranges.iter_mut().enumerate().take(count) {
            let s = nt + 24 + opt + 40 * i;
            if u32_at(s + 36) & 0x2000_0000 != 0 {
                let start = base + u32_at(s + 12);
                *r = (
                    start,
                    (start + u32_at(s + 8)).next_multiple_of(PAGE).min(end),
                );
            }
        }
    }
    Ok(ranges)
}

/// Builds the kernel half and the frame pool, then turns on NX, `syscall`, SMEP, SMAP and
/// write protection and switches to the kernel's PML4. Runs once, interrupts off, while the
/// firmware's identity map is active. Returns the top of the identity map.
pub fn init(boot: &mut BootInfo) -> Result<u64, &'static str> {
    let top = super::top(boot);
    if top > MMIO {
        return Err("the mapped space reaches the MMIO window below 512 GiB");
    }
    let total: u64 = boot
        .map
        .entries()
        .filter(|d| d.ty == uefi::boot::MemoryType::CONVENTIONAL && d.phys_start >= 1 << 20)
        .map(|d| d.page_count)
        .sum();
    let pool = total.saturating_sub(HEAP_KEEP.max(total / 4)).max(POOL_MIN);
    let mut left = pool;
    while left > 0 {
        let (base, n) =
            crate::dma::take_top(boot, left).ok_or("not enough free memory for the frame pool")?;
        for i in (0..n).rev() {
            free_frame(base + i * PAGE);
        }
        left -= n;
    }
    crate::log!("modern: frame pool {} MiB", (pool * PAGE) >> 20);
    let code = code_ranges()?;
    let (lo, hi) = crate::mem::image();
    let no = "the frame pool is too small for the kernel tables";
    let (root, pdpt) = (frame().ok_or(no)?, frame().ok_or(no)?);
    // SAFETY: fresh pool frames, each borrowed once at a time.
    unsafe {
        table(root)[0] = pdpt | P | W;
        for g in 0..top.div_ceil(GB) {
            let pd = frame().ok_or(no)?;
            table(pdpt)[g as usize] = pd | P | W;
            for (i, e) in table(pd).iter_mut().enumerate() {
                let a = g * GB + i as u64 * MB2;
                if a >= top {
                    break;
                }
                if a < hi && lo < a + MB2 {
                    // The image's pages: code read and execute, everything else no-execute.
                    let pt = frame().ok_or(no)?;
                    for (j, e) in table(pt).iter_mut().enumerate() {
                        let va = a + j as u64 * PAGE;
                        let x = code.iter().any(|&(s, e)| s <= va && va < e);
                        *e = va | P | if x { 0 } else { W | NX };
                    }
                    *e = pt | P | W;
                } else {
                    // No PCD or PWT: the local APIC and HPET pages rely on the firmware's MTRRs
                    // for uncached accesses; the compatibility tables set PCD and PWT on MMIO.
                    *e = a | P | W | PS | NX;
                }
            }
        }
        let g = (KSTACKS / GB) as usize;
        let pd = match table(pdpt)[g] {
            0 => {
                let pd = frame().ok_or(no)?;
                table(pdpt)[g] = pd | P | W;
                pd
            }
            e => e & ADDR,
        };
        let pt = frame().ok_or(no)?;
        table(pd)[(KSTACKS >> 21 & 511) as usize] = pt | P | W;
        KSTACK_TABLE.store(pt, Ordering::Relaxed);
    }
    ROOT.store(root, Ordering::Relaxed);
    KERNEL_ENTRY.store(pdpt | P | W, Ordering::Relaxed);
    // SAFETY: the new tables map everything in use (this image with its code executable, the
    // stack, the heap's memory and the pool) at the same addresses as the firmware's. NXE goes
    // first, because the new entries use the no-execute bit. CR4 then sets PAE, PSE, PGE,
    // OSFXSR and OSXMMEXCPT as `paging::init` does, plus SMEP, SMAP and, where CPUID has it,
    // UMIP (ring 3 cannot read the table addresses); CR0 adds WP to the compatibility value,
    // so read-only pages bind the kernel too. `proc` checked that leaf 7 exists.
    unsafe {
        let umip = (core::arch::x86_64::__cpuid_count(7, 0).ecx >> 2 & 1) as u64;
        Efer::write_raw(Efer::read_raw() | 1 << 11 | 1); // NXE, SCE
        write_cr3(root);
        Cr4::write_raw(0x6B0 | umip << 11 | 1 << 20 | 1 << 21);
        Cr0::write_raw(0x8001_0031);
    }
    Ok(top)
}

/// The kernel's own PML4, which maps no user page.
pub fn kernel_root() -> u64 {
    ROOT.load(Ordering::Relaxed)
}

/// Switches to the address space whose PML4 is `root`.
pub fn activate(root: u64) {
    // SAFETY: `root` is the kernel's PML4 or a process's, whose entry 0 is the kernel half.
    unsafe { write_cr3(root) }
}

/// # Safety
/// `root` is a PML4 of this module, whose entry 0 is the kernel half.
unsafe fn write_cr3(root: u64) {
    let frame = PhysFrame::containing_address(PhysAddr::new(root));
    // SAFETY: as the caller promises; the kernel half maps all code and data in use.
    unsafe { Cr3::write(frame, Cr3Flags::empty()) }
}

/// Maps the device registers at physical `base`, `size` bytes, uncached, supervisor-only and
/// no-execute in the MMIO window of the kernel half, which every address space shares, and
/// returns their address there. A BAR may lie above the identity map, even in the user range
/// (QEMU's NVMe BAR is at 768 GiB under OVMF). Runs at boot, before any process exists; the
/// window's pages are never unmapped.
pub(super) fn map_mmio(base: u64, size: u64) -> Result<*mut u8, &'static str> {
    let lo = base & !(PAGE - 1);
    let end = base.checked_add(size).ok_or("MMIO extent wraps")?;
    let pages = (end.next_multiple_of(PAGE) - lo) / PAGE;
    let at = MMIO_NEXT.load(Ordering::Relaxed);
    if base == 0 || size == 0 || end > 1 << 52 || pages > (KSTACKS - at) / PAGE {
        return Err("MMIO extent is empty, too large or past the 2 MiB window");
    }
    // SAFETY: an architectural MSR, present since the leaf-1 PAT bit, which every CPU the
    // modern profile admits (SMEP, SMAP) has. Index 3 must be the firmware's strong UC.
    if unsafe { x86_64::registers::model_specific::Msr::new(0x277).read() } >> 24 & 0xff != 0 {
        return Err("PAT index 3 is not UC");
    }
    let pdpt = KERNEL_ENTRY.load(Ordering::Relaxed) & ADDR;
    // SAFETY: the kernel half's tables, built by `init`, which made the PD of the kernel-stack
    // gigabyte, which also holds the window; the window's table is made here once.
    unsafe {
        let pd = table(pdpt)[(MMIO / GB) as usize] & ADDR;
        let e = &mut table(pd)[(MMIO >> 21 & 511) as usize];
        if *e == 0 {
            *e = frame().ok_or("no frame for the MMIO window")? | P | W;
        }
        let pt = table(*e & ADDR);
        for i in 0..pages {
            pt[((at - MMIO) / PAGE + i) as usize] = (lo + i * PAGE) | P | W | NX | UC;
        }
    }
    MMIO_NEXT.store(at + pages * PAGE, Ordering::Relaxed);
    Ok((at + (base - lo)) as *mut u8)
}

/// Maps a 32 KiB kernel stack in window slot `slot`, below which the guard page stays
/// unmapped, and returns its top.
pub fn kstack(slot: usize) -> Result<u64, i64> {
    let pt = KSTACK_TABLE.load(Ordering::Relaxed);
    let first = slot * (KSTACK_SLOT / PAGE) as usize + 1;
    let mut got = 0;
    for i in 0..KSTACK_PAGES as usize {
        let Some(f) = frame() else { break };
        // SAFETY: the window's page table, entries of this slot, which is unused.
        unsafe { table(pt)[first + i] = f | P | W | NX };
        got += 1;
    }
    let base = KSTACKS + slot as u64 * KSTACK_SLOT;
    if got < KSTACK_PAGES {
        kstack_free(slot);
        return Err(E_LIMIT);
    }
    Ok(base + PAGE + KSTACK_PAGES * PAGE)
}

/// Bytes at the bottom of the mapped stack of `slot` that nothing has written since `kstack`
/// mapped it: the pool hands out zeroed frames.
///
/// # Safety
/// `slot` is below `MAX_PROCS`, and its stack is mapped by [`kstack`] and stays so during the call.
pub unsafe fn kstack_unused(slot: usize) -> u64 {
    let base = KSTACKS + slot as u64 * KSTACK_SLOT + PAGE;
    (base..base + KSTACK_PAGES * PAGE)
        .step_by(8)
        // SAFETY: the caller promises that the stack is mapped, and the read is aligned and
        // volatile, so it needs nothing of what a running frame keeps there.
        .take_while(|&a| unsafe { (a as *const u64).read_volatile() } == 0)
        .count() as u64
        * 8
}

/// Unmaps the stack of `slot` and returns its frames. Never the running stack.
pub fn kstack_free(slot: usize) {
    let pt = KSTACK_TABLE.load(Ordering::Relaxed);
    let first = slot * (KSTACK_SLOT / PAGE) as usize + 1;
    let base = KSTACKS + slot as u64 * KSTACK_SLOT;
    for i in 0..KSTACK_PAGES as usize {
        // SAFETY: the window's page table, entries of this slot.
        let e = unsafe { core::mem::take(&mut table(pt)[first + i]) };
        if e & P != 0 {
            tlb::flush(VirtAddr::new(base + PAGE * (1 + i as u64)));
            free_frame(e & ADDR);
        }
    }
}

/// One process's address space: its PML4, how many frames it holds and may hold.
pub struct Space {
    pub root: u64,
    frames: u64,
    bound: u64,
}

impl Space {
    /// An empty space whose frames, page tables included, stay within `bound`: `PROC_FRAMES`
    /// or the supervisor's grant (X2).
    pub fn new(bound: u64) -> Result<Space, i64> {
        let root = frame().ok_or(E_LIMIT)?;
        // SAFETY: a fresh frame.
        unsafe { table(root)[0] = KERNEL_ENTRY.load(Ordering::Relaxed) };
        Ok(Space {
            root,
            frames: 1,
            bound,
        })
    }

    fn take(&mut self) -> Result<u64, i64> {
        if self.frames >= self.bound {
            return Err(E_LIMIT);
        }
        let f = frame().ok_or(E_LIMIT)?;
        self.frames += 1;
        Ok(f)
    }

    /// Maps a zeroed user page at `va`, writable or executable or neither, and returns its
    /// frame for the kernel to fill through the identity map. `va` is a free user page.
    pub fn map(&mut self, va: u64, write: bool, exec: bool) -> Result<u64, i64> {
        if !va.is_multiple_of(PAGE) || uaccess::check(va, PAGE).is_err() || write && exec {
            return Err(E_INVAL);
        }
        let mut t = self.root;
        for shift in [39, 30, 21] {
            let i = (va >> shift & 511) as usize;
            // SAFETY: `t` is a table of this space.
            let e = unsafe { table(t)[i] };
            t = if e & P != 0 {
                e & ADDR
            } else {
                let n = self.take()?;
                // SAFETY: as above.
                unsafe { table(t)[i] = n | P | W | U };
                n
            };
        }
        let i = (va >> 12 & 511) as usize;
        // SAFETY: `t` is the page table of `va` in this space.
        if unsafe { table(t)[i] } != 0 {
            return Err(E_INVAL);
        }
        let f = self.take()?;
        let leaf = f | P | U | if write { W } else { 0 } | if exec { 0 } else { NX };
        // SAFETY: as above.
        unsafe { table(t)[i] = leaf };
        Ok(f)
    }

    /// Maps the borrowed page `phys` at `va`, writable and no-execute, uncached when `uc`: a
    /// granted device's registers or DMA page, which its owner frees only after `unmap`.
    /// `va` is a free user page; its page tables count against the bound as `map`'s do.
    pub fn map_borrowed(&mut self, va: u64, phys: u64, uc: bool) -> Result<(), i64> {
        if !va.is_multiple_of(PAGE) || !phys.is_multiple_of(PAGE) || phys & !ADDR != 0 {
            return Err(E_INVAL);
        }
        if uaccess::check(va, PAGE).is_err() {
            return Err(E_INVAL);
        }
        let mut t = self.root;
        for shift in [39, 30, 21] {
            let i = (va >> shift & 511) as usize;
            // SAFETY: `t` is a table of this space.
            let e = unsafe { table(t)[i] };
            t = if e & P != 0 {
                e & ADDR
            } else {
                let n = self.take()?;
                // SAFETY: as above.
                unsafe { table(t)[i] = n | P | W | U };
                n
            };
        }
        let i = (va >> 12 & 511) as usize;
        // SAFETY: `t` is the page table of `va` in this space.
        let e = unsafe { &mut table(t)[i] };
        if *e != 0 {
            return Err(E_INVAL);
        }
        *e = phys | P | U | W | NX | BORROWED | if uc { UC } else { 0 };
        Ok(())
    }

    /// Unmaps the user page at `va`, if mapped, and returns its frame to the pool. Its page
    /// tables stay, still counted. The caller passes a page-aligned user address (PML4 entries
    /// 1 to 255, never the shared kernel half), and the space is active or `va` was never used
    /// in it.
    pub fn unmap(&mut self, va: u64) {
        debug_assert!(va.is_multiple_of(PAGE) && uaccess::check(va, PAGE).is_ok());
        let mut t = self.root;
        for shift in [39, 30, 21] {
            // SAFETY: `t` is a table of this space; user entries never set PS.
            let e = unsafe { table(t)[(va >> shift & 511) as usize] };
            if e & P == 0 {
                return;
            }
            t = e & ADDR;
        }
        // SAFETY: `t` is the page table of `va` in this space.
        let e = unsafe { core::mem::take(&mut table(t)[(va >> 12 & 511) as usize]) };
        if e & P != 0 {
            tlb::flush(VirtAddr::new(va));
            if e & BORROWED == 0 {
                free_frame(e & ADDR);
                self.frames -= 1;
            }
        }
    }

    /// Whether every page of `va..va + len` is a present user page, writable if `write`.
    /// Reads only this space's tables, never user memory.
    pub fn allows(&self, va: u64, len: u64, write: bool) -> bool {
        if len == 0 {
            return true;
        }
        let need = P | U | if write { W } else { 0 };
        let Some(end) = va.checked_add(len - 1) else {
            return false;
        };
        let (first, last) = (va & !(PAGE - 1), end & !(PAGE - 1));
        (first..=last).step_by(PAGE as usize).all(|a| {
            let mut t = self.root;
            for shift in [39, 30, 21, 12] {
                // SAFETY: `t` is a table of this space; user entries never set PS.
                let e = unsafe { table(t)[(a >> shift & 511) as usize] };
                if e & need != need {
                    return false;
                }
                t = e & ADDR;
            }
            true
        })
    }

    /// Frames this space holds, page tables included.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Frames it may still take before its bound.
    pub fn room(&self) -> u64 {
        self.bound.saturating_sub(self.frames)
    }

    /// Returns every user page and table page to the pool. The space is not active.
    pub fn free(self) {
        fn walk(t: u64, level: u32) {
            // SAFETY: `t` is a table of the dying space; nothing else refers to it.
            for &e in unsafe { table(t) }.iter().filter(|&&e| e & P != 0) {
                if level > 0 {
                    walk(e & ADDR, level - 1);
                } else if e & BORROWED != 0 {
                    continue; // a device's page: its owner frees it
                }
                free_frame(e & ADDR);
            }
        }
        // SAFETY: the root of this space; entry 0 is the shared kernel half and stays.
        let user = unsafe { &table(self.root)[1..256] };
        for &e in user.iter().filter(|&&e| e & P != 0) {
            walk(e & ADDR, 2);
            free_frame(e & ADDR);
        }
        free_frame(self.root);
    }
}
