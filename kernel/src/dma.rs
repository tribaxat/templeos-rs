//! The shared DMA reservation of docs/P7-DMA-Integration.md: 1 MiB of contiguous pages
//! below 4 GiB, taken out of the memory map before `paging::init`, so neither the heaps
//! nor HolyC ever see it. `klib::dma` keeps the per-page state and the caps.
use crate::boot::BootInfo;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use klib::dma::{Error, Owner, PAGES, Pool};
use uefi::boot::MemoryType;
use uefi::mem::memory_map::{MemoryMap, MemoryMapMut};
use x86_64::instructions::interrupts::without_interrupts;

const PAGE: u64 = 4096;
const BYTES: u64 = PAGES as u64 * PAGE;
static BASE: AtomicU64 = AtomicU64::new(0);
static LOCK: AtomicBool = AtomicBool::new(false);
// SAFETY: only `with_pool` touches it, under LOCK with interrupts off.
static mut POOL: Pool = Pool::new();

/// Takes `pages` pages from the front of the conventional descriptor that
/// `klib::dma::carve` chooses between 1 MiB and `hi`, and returns their start. The
/// chosen descriptor overlaps no other, so the pages are offered to nobody else. A
/// descriptor left empty becomes `RESERVED`: `mem::init` halts on a conventional
/// descriptor that does not overlap itself, which an empty one does not. Used for the
/// page tables and for this reservation.
pub fn carve(boot: &mut BootInfo, pages: u64, hi: u64) -> Option<u64> {
    let map = &mut boot.map;
    let i = klib::dma::carve(
        map.len(),
        |i| {
            map.get(i).map_or((0, 0, false), |d| {
                (d.phys_start, d.page_count, d.ty == MemoryType::CONVENTIONAL)
            })
        },
        pages,
        1 << 20,
        hi,
    )?;
    let d = map.get_mut(i)?;
    let base = d.phys_start;
    // `carve` checked that these pages lie inside the descriptor without overflow.
    d.phys_start += pages * PAGE;
    d.page_count -= pages;
    if d.page_count == 0 {
        d.ty = MemoryType::RESERVED;
    }
    Some(base)
}

/// Takes up to `pages` pages from the end of the conventional descriptor that
/// `klib::dma::highest` chooses above 1 MiB, and returns their start and count; the modern
/// profile's frame pool calls it until it has its size (X2, I90). A descriptor left empty
/// becomes `RESERVED`, as in [`carve`].
pub fn take_top(boot: &mut BootInfo, pages: u64) -> Option<(u64, u64)> {
    let map = &mut boot.map;
    let i = klib::dma::highest(
        map.len(),
        |i| {
            map.get(i).map_or((0, 0, false), |d| {
                (d.phys_start, d.page_count, d.ty == MemoryType::CONVENTIONAL)
            })
        },
        1 << 20,
    )?;
    let d = map.get_mut(i)?;
    let n = d.page_count.min(pages);
    d.page_count -= n;
    if d.page_count == 0 {
        d.ty = MemoryType::RESERVED;
    }
    // `highest` checked that the descriptor's end does not overflow.
    Some((d.phys_start + d.page_count * PAGE, n))
}

/// Takes the reservation, which must end at or below 4 GiB. Runs before `paging::init`,
/// while the firmware's identity map is active, so the map is unchanged after
/// `paging::init` (`paging::map_mmio`).
pub fn init(boot: &mut BootInfo) -> Result<(), &'static str> {
    let base = carve(boot, PAGES as u64, 1 << 32)
        .ok_or("no 1 MiB of conventional memory below 4 GiB that overlaps no other descriptor")?;
    BASE.store(base, Ordering::Release);
    Ok(())
}

/// The reservation's start and exclusive end; both 0 when there is none.
pub fn range() -> (u64, u64) {
    let base = BASE.load(Ordering::Acquire);
    (base, if base == 0 { 0 } else { base + BYTES })
}

fn with_pool<T>(f: impl FnOnce(&mut Pool) -> Result<T, Error>) -> Result<T, Error> {
    without_interrupts(|| {
        // Contention needs a second CPU or an interrupt handler; neither allocates DMA
        // memory today, so it is reported rather than waited out.
        if LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(Error::NoMemory);
        }
        let pool = &raw mut POOL;
        // SAFETY: LOCK is held with interrupts off, so this is the only reference.
        let r = f(unsafe { &mut *pool });
        LOCK.store(false, Ordering::Release);
        r
    })
}

/// Pages of the reservation that one controller owns. Neither `Clone` nor `Copy`.
/// Dropping it quarantines the pages: only [`Region::free`] gives them back.
pub struct Region {
    owner: Owner,
    first: usize,
    pages: usize,
}

/// Zero-filled, physically contiguous, 4 KiB-aligned pages for `owner`.
#[allow(dead_code)] // The controller drivers allocate once admission is accepted.
pub fn alloc(owner: Owner, pages: usize) -> Result<Region, Error> {
    if pages == 0 {
        return Err(Error::Invalid);
    }
    if BASE.load(Ordering::Acquire) == 0 {
        return Err(Error::NoMemory);
    }
    let first = with_pool(|p| p.alloc(owner, pages))?;
    let r = Region {
        owner,
        first,
        pages,
    };
    // SAFETY: the pages lie in the reservation, which nothing but this module hands
    // out, and the pool just gave them to this region alone. They are below 4 GiB,
    // inside the identity map that `paging::init` always builds.
    unsafe { (r.phys() as *mut u8).write_bytes(0, r.bytes()) };
    Ok(r)
}

#[allow(dead_code)]
impl Region {
    /// Physical (= virtual) address of the first byte.
    pub fn phys(&self) -> u64 {
        BASE.load(Ordering::Acquire) + self.first as u64 * PAGE
    }

    pub fn bytes(&self) -> usize {
        self.pages * PAGE as usize
    }

    /// Returns the pages for reuse.
    ///
    /// # Safety
    /// The controller can no longer touch them: the driver observed a stop transition
    /// (docs/P7-DMA-Integration.md, "NVMe controller states and the stop proof").
    pub unsafe fn free(self) {
        let r = core::mem::ManuallyDrop::new(self);
        if with_pool(|p| p.free(r.owner, r.first, r.pages)).is_err() {
            // Lock contention: the pages stay owned with no handle, which is quarantine.
            crate::log!("dma: free of {} pages deferred to quarantine", r.pages);
        }
    }

    /// Keeps the pages out of use for the rest of the boot.
    pub fn quarantine(self) {
        drop(self);
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // A failure leaves the pages owned with no handle: never reused either way.
        let _ = with_pool(|p| p.quarantine(self.owner, self.first, self.pages));
    }
}
