//! The bookkeeping of the shared DMA reservation of docs/P7-DMA-Integration.md: 256 pages,
//! a page cap per controller class, and pages that, once quarantined, never come back.
//! No memory is touched here; `kernel::dma` owns the pages and the lock.

/// Pages in the reservation: 1 MiB of 4 KiB pages.
pub const PAGES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Nvme,
    Ahci,
    Xhci,
    /// HD Audio: one control page plus 47 PCM pages for a 1 s tone. No driver allocates yet.
    Hda,
    /// virtio-net: two 32-entry queues at worst case. No driver allocates yet.
    Net,
}

impl Owner {
    pub const ALL: [Owner; 5] = [
        Owner::Nvme,
        Owner::Ahci,
        Owner::Xhci,
        Owner::Hda,
        Owner::Net,
    ];

    /// The pages an owner may hold, quarantined pages included. The caps total [`PAGES`]
    /// (docs/P7-DMA-Integration.md, option A).
    pub const fn cap(self) -> usize {
        match self {
            Owner::Nvme => 38,
            Owner::Ahci => 33,
            Owner::Xhci => 112,
            Owner::Hda => 48,
            Owner::Net => 25,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The owner's cap or the reservation is exhausted.
    NoMemory,
    /// Zero pages, or a run that is not wholly owned by the caller.
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Free,
    Owned(Owner),
    Quarantined(Owner),
}

/// The state of every page of the reservation.
pub struct Pool([Page; PAGES]);

impl Default for Pool {
    fn default() -> Self {
        Self::new()
    }
}

impl Pool {
    pub const fn new() -> Self {
        Self([Page::Free; PAGES])
    }

    /// Pages `owner` holds or has quarantined.
    pub fn used(&self, owner: Owner) -> usize {
        self.0
            .iter()
            .filter(|&&p| p == Page::Owned(owner) || p == Page::Quarantined(owner))
            .count()
    }

    /// Takes the first run of `pages` free pages for `owner` and returns its first index.
    pub fn alloc(&mut self, owner: Owner, pages: usize) -> Result<usize, Error> {
        if pages == 0 {
            return Err(Error::Invalid);
        }
        if pages > owner.cap() - self.used(owner) {
            return Err(Error::NoMemory);
        }
        let mut run = 0;
        for i in 0..PAGES {
            run = if self.0[i] == Page::Free { run + 1 } else { 0 };
            if run == pages {
                let first = i + 1 - pages;
                self.0[first..=i].fill(Page::Owned(owner));
                return Ok(first);
            }
        }
        Err(Error::NoMemory)
    }

    fn owned(&self, owner: Owner, first: usize, pages: usize) -> Result<(), Error> {
        let end = first
            .checked_add(pages)
            .filter(|&e| pages != 0 && e <= PAGES);
        match end {
            Some(end) if self.0[first..end].iter().all(|&p| p == Page::Owned(owner)) => Ok(()),
            _ => Err(Error::Invalid),
        }
    }

    /// Returns an owned run to the pool. The kernel calls this only after a stop proof.
    pub fn free(&mut self, owner: Owner, first: usize, pages: usize) -> Result<(), Error> {
        self.owned(owner, first, pages)?;
        self.0[first..first + pages].fill(Page::Free);
        Ok(())
    }

    /// Marks an owned run quarantined for the rest of the boot.
    pub fn quarantine(&mut self, owner: Owner, first: usize, pages: usize) -> Result<(), Error> {
        self.owned(owner, first, pages)?;
        self.0[first..first + pages].fill(Page::Quarantined(owner));
        Ok(())
    }
}

/// A memory-map descriptor as [`carve`] sees it: start, length in 4 KiB pages, and
/// whether it is conventional memory.
pub type Desc = (u64, u64, bool);

/// Chooses where to take `pages` pages from the front of a descriptor: the index of the
/// first conventional descriptor whose first `pages` pages lie in `[lo, hi)` and which
/// overlaps no other non-empty descriptor of any type, so neither the taken pages nor
/// the rest left to the heaps can alias other memory. `at(i)` describes descriptor `i`
/// of `n`. `None` when nothing qualifies, `pages` is 0, or any descriptor's end
/// overflows. Read-only: the caller shrinks the chosen descriptor.
pub fn carve(n: usize, at: impl Fn(usize) -> Desc, pages: u64, lo: u64, hi: u64) -> Option<usize> {
    let want = pages.checked_mul(4096).filter(|_| pages != 0)?;
    ends(n, &at)?;
    (0..n).find(|&i| {
        let d = at(i);
        d.1 >= pages && d.0.checked_add(want).is_some_and(|w| w <= hi) && alone(n, &at, i, lo)
    })
}

/// The conventional descriptor with the highest start at or above `lo` that is not empty and
/// overlaps no other non-empty descriptor, as for [`carve`]. The modern profile's frame pool
/// takes its pages from the end of this one, again and again, so it fills from the top of
/// memory down and the heaps keep the low memory the code pool needs (X2, I90). `None` when
/// nothing qualifies or any descriptor's end overflows.
pub fn highest(n: usize, at: impl Fn(usize) -> Desc, lo: u64) -> Option<usize> {
    ends(n, &at)?;
    (0..n)
        .filter(|&i| alone(n, &at, i, lo))
        .max_by_key(|&i| at(i).0)
}

/// A descriptor's end, `None` when it overflows.
fn end((s, p, _): Desc) -> Option<u64> {
    p.checked_mul(4096).and_then(|b| s.checked_add(b))
}

/// `Some` when no descriptor's end overflows.
fn ends(n: usize, at: &impl Fn(usize) -> Desc) -> Option<()> {
    (0..n).try_for_each(|i| end(at(i)).map(|_| ()))
}

/// Whether descriptor `i` is conventional, not empty, starts at or above `lo` and overlaps no
/// other non-empty descriptor of any type. [`ends`] checked every end.
fn alone(n: usize, at: &impl Fn(usize) -> Desc, i: usize, lo: u64) -> bool {
    let d = at(i);
    let (s, e) = (d.0, end(d).unwrap_or(u64::MAX));
    d.2 && d.1 > 0
        && s >= lo
        && (0..n).all(|j| {
            let o = at(j);
            j == i || o.1 == 0 || !(o.0 < e && s < end(o).unwrap_or(u64::MAX))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;
    const P: u64 = 256; // 1 MiB in pages

    fn pick(map: &[Desc], hi: u64) -> Option<usize> {
        carve(map.len(), |i| map[i], P, MB, hi)
    }

    #[test]
    fn carve_exact_and_bounds() {
        // Exactly 256 pages qualifies; the caller then empties the descriptor.
        assert_eq!(pick(&[(MB, P, true)], 4 << 30), Some(0));
        assert_eq!(pick(&[(MB, P - 1, true)], 4 << 30), None);
        // Below 1 MiB, not conventional, or ending past the limit: skipped.
        assert_eq!(
            pick(&[(0, P, true), (MB, P, false), (2 * MB, P, true)], 4 << 30),
            Some(2)
        );
        assert_eq!(pick(&[((4 << 30) - MB + 4096, P, true)], 4 << 30), None);
        assert_eq!(pick(&[((4 << 30) - MB, P, true)], 4 << 30), Some(0));
        // Only the carved prefix must lie below the limit, not the whole descriptor.
        assert_eq!(pick(&[((4 << 30) - MB, 4 * P, true)], 4 << 30), Some(0));
        assert_eq!(carve(1, |_| (MB, P, true), 0, MB, u64::MAX), None);
        assert_eq!(carve(1, |_| (MB, P, true), u64::MAX, MB, u64::MAX), None);
        assert_eq!(pick(&[], u64::MAX), None);
    }

    #[test]
    fn carve_refuses_overlaps() {
        let hi = 4 << 30;
        // The PR111 case: [1, 5) MiB and [1, 2) MiB, in both orders, refuse the overlap
        // and fall through to a clean descriptor.
        let a = (MB, 4 * P, true);
        let b = (MB, P, true);
        let c = (8 * MB, P, true);
        assert_eq!(pick(&[a, b, c], hi), Some(2));
        assert_eq!(pick(&[b, a, c], hi), Some(2));
        assert_eq!(pick(&[a, b], hi), None);
        // A non-conventional descriptor inside the prefix also blocks it.
        assert_eq!(pick(&[a, (2 * MB - 4096, 1, false)], hi), None);
        // Touching ends and empty descriptors do not count as overlaps.
        assert_eq!(pick(&[(MB, P, true), (2 * MB, P, false)], hi), Some(0));
        assert_eq!(pick(&[(MB, P, true), (MB + 4096, 0, true)], hi), Some(0));
        // An overlap past the carved prefix still refuses: the rest of that descriptor is
        // offered to the heaps and would alias.
        assert_eq!(pick(&[(MB, 4 * P, true), (3 * MB, P, false)], hi), None);
        // A descriptor whose end overflows refuses the whole map.
        assert_eq!(pick(&[c, (u64::MAX - 4095, 2, false)], hi), None);
        assert_eq!(pick(&[c, (0, u64::MAX, false)], hi), None);
    }

    #[test]
    fn highest_first() {
        let top = |map: &[Desc]| highest(map.len(), |i| map[i], MB);
        let (a, b, c) = ((MB, P, true), (8 * MB, P, true), (4 * MB, P, true));
        assert_eq!(top(&[a, b, c]), Some(1));
        // Empty, not conventional, below `lo` or overlapping another: skipped.
        assert_eq!(top(&[a, (8 * MB, 0, true), c]), Some(2));
        assert_eq!(top(&[a, (8 * MB, P, false), c]), Some(2));
        assert_eq!(top(&[(0, P, true)]), None);
        assert_eq!(top(&[a, b, (8 * MB, 1, false)]), Some(0));
        // An end that overflows refuses the whole map.
        assert_eq!(top(&[a, (u64::MAX - 4095, 2, false)]), None);
        assert_eq!(top(&[]), None);
    }

    #[test]
    fn caps_fill_the_reservation() {
        assert_eq!(Owner::ALL.iter().map(|o| o.cap()).sum::<usize>(), PAGES);
        let mut p = Pool::default();
        assert_eq!(p.alloc(Owner::Nvme, 0), Err(Error::Invalid));
        let nvme = Owner::Nvme.cap();
        assert_eq!(p.alloc(Owner::Nvme, nvme + 1), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Nvme, nvme - 2), Ok(0));
        assert_eq!(p.alloc(Owner::Nvme, 3), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Nvme, 2), Ok(nvme - 2));
        assert_eq!(p.alloc(Owner::Nvme, 1), Err(Error::NoMemory));
        // Every other owner fills its whole cap, in order, and the pool is then full.
        let mut at = nvme;
        for o in [Owner::Xhci, Owner::Ahci, Owner::Hda, Owner::Net] {
            assert_eq!(p.alloc(o, o.cap()), Ok(at));
            assert_eq!(p.alloc(o, 1), Err(Error::NoMemory));
            at += o.cap();
        }
        assert_eq!(at, PAGES);
        assert_eq!(p.alloc(Owner::Nvme, usize::MAX), Err(Error::NoMemory));
    }

    #[test]
    fn new_owners_are_capped_and_isolated() {
        for o in [Owner::Hda, Owner::Net] {
            let mut p = Pool::default();
            assert_eq!(p.alloc(o, o.cap() + 1), Err(Error::NoMemory));
            assert_eq!(p.alloc(o, o.cap()), Ok(0));
            assert_eq!(p.used(o), o.cap());
            assert_eq!(p.alloc(o, 1), Err(Error::NoMemory));
            // Other owners neither see these pages nor can release them.
            for other in Owner::ALL.into_iter().filter(|&x| x != o) {
                assert_eq!(p.used(other), 0);
                assert_eq!(p.free(other, 0, 1), Err(Error::Invalid));
                assert_eq!(p.quarantine(other, 0, 1), Err(Error::Invalid));
                assert_eq!(p.alloc(other, 1), Ok(o.cap()));
                p.free(other, o.cap(), 1).unwrap();
            }
            // Quarantine keeps counting against the cap; nothing comes back.
            assert_eq!(p.quarantine(o, 0, o.cap()), Ok(()));
            assert_eq!(p.used(o), o.cap());
            assert_eq!(p.alloc(o, 1), Err(Error::NoMemory));
            assert_eq!(p.free(o, 0, o.cap()), Err(Error::Invalid));
        }
    }

    #[test]
    fn free_and_quarantine() {
        let mut p = Pool::default();
        let a = p.alloc(Owner::Nvme, 2).unwrap();
        let b = p.alloc(Owner::Nvme, 2).unwrap();
        assert_eq!(p.alloc(Owner::Ahci, 1), Ok(4));
        // Only the owner's own whole run may be released.
        assert_eq!(p.free(Owner::Ahci, a, 2), Err(Error::Invalid));
        assert_eq!(p.free(Owner::Nvme, a, 5), Err(Error::Invalid));
        assert_eq!(p.free(Owner::Nvme, a, 0), Err(Error::Invalid));
        assert_eq!(p.free(Owner::Nvme, PAGES - 1, 2), Err(Error::Invalid));
        assert_eq!(p.free(Owner::Nvme, usize::MAX, 2), Err(Error::Invalid));
        assert_eq!(p.free(Owner::Nvme, a, 2), Ok(()));
        assert_eq!(p.free(Owner::Nvme, a, 2), Err(Error::Invalid));
        // A freed run is reused; a quarantined one never is, and still counts.
        assert_eq!(p.alloc(Owner::Nvme, 2), Ok(a));
        assert_eq!(p.quarantine(Owner::Nvme, b, 2), Ok(()));
        assert_eq!(p.used(Owner::Nvme), 4);
        assert_eq!(p.free(Owner::Nvme, b, 2), Err(Error::Invalid));
        assert_eq!(p.quarantine(Owner::Nvme, b, 2), Err(Error::Invalid));
        let rest = Owner::Nvme.cap() - 4;
        assert_eq!(p.alloc(Owner::Nvme, rest), Ok(5));
        assert_eq!(p.alloc(Owner::Nvme, 1), Err(Error::NoMemory));
    }

    #[test]
    fn fragmentation_is_reported() {
        let mut p = Pool::default();
        let xhci = Owner::Xhci.cap();
        for _ in 0..xhci {
            p.alloc(Owner::Xhci, 1).unwrap();
        }
        // xHCI holds pages 0..112; the others follow in order.
        let mut at = xhci;
        for o in [Owner::Nvme, Owner::Ahci, Owner::Hda, Owner::Net] {
            assert_eq!(p.alloc(o, o.cap()), Ok(at));
            at += o.cap();
        }
        assert_eq!(p.free(Owner::Xhci, 10, 1), Ok(()));
        assert_eq!(p.free(Owner::Xhci, 12, 1), Ok(()));
        // Two free pages that are not adjacent cannot hold a two-page run.
        assert_eq!(p.alloc(Owner::Xhci, 2), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Xhci, 1), Ok(10));
    }
}
