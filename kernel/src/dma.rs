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

/// Takes the reservation from the first conventional descriptor that holds it between
/// 1 MiB and 4 GiB. Runs before `paging::init`, while the firmware's identity map is
/// active, so the map is unchanged after `paging::init` (`paging::map_mmio`).
pub fn init(boot: &mut BootInfo) -> Result<(), &'static str> {
    for i in 0..boot.map.len() {
        if let Some(d) = boot.map.get_mut(i)
            && d.ty == MemoryType::CONVENTIONAL
            && d.phys_start >= 1 << 20
            && d.page_count >= PAGES as u64
            // `boot` checked that phys_start + page_count * 4096 does not wrap.
            && d.phys_start + BYTES <= 1 << 32
        {
            BASE.store(d.phys_start, Ordering::Release);
            d.phys_start += BYTES;
            d.page_count -= PAGES as u64;
            return Ok(());
        }
    }
    Err("no 1 MiB of conventional memory below 4 GiB")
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
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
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
