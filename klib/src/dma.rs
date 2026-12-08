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
}

impl Owner {
    /// The pages an owner may hold, quarantined pages included. The caps total [`PAGES`].
    pub const fn cap(self) -> usize {
        match self {
            Owner::Nvme => 72,
            Owner::Ahci => 72,
            Owner::Xhci => 112,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_fill_the_reservation() {
        assert_eq!(
            Owner::Nvme.cap() + Owner::Ahci.cap() + Owner::Xhci.cap(),
            PAGES
        );
        let mut p = Pool::default();
        assert_eq!(p.alloc(Owner::Nvme, 0), Err(Error::Invalid));
        assert_eq!(p.alloc(Owner::Nvme, 73), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Nvme, 70), Ok(0));
        assert_eq!(p.alloc(Owner::Nvme, 3), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Nvme, 2), Ok(70));
        assert_eq!(p.alloc(Owner::Nvme, 1), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Xhci, 112), Ok(72));
        assert_eq!(p.alloc(Owner::Ahci, 72), Ok(184));
        assert_eq!(p.alloc(Owner::Ahci, 1), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Nvme, usize::MAX), Err(Error::NoMemory));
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
        assert_eq!(p.alloc(Owner::Nvme, 68), Ok(5));
        assert_eq!(p.alloc(Owner::Nvme, 1), Err(Error::NoMemory));
    }

    #[test]
    fn fragmentation_is_reported() {
        let mut p = Pool::default();
        for _ in 0..PAGES / 2 {
            let x = p.alloc(Owner::Xhci, 1).unwrap_or(usize::MAX);
            if x == usize::MAX {
                break;
            }
        }
        // xHCI holds pages 0..112; NVMe and AHCI split the rest.
        assert_eq!(p.alloc(Owner::Nvme, 72), Ok(112));
        assert_eq!(p.alloc(Owner::Ahci, 72), Ok(184));
        assert_eq!(p.free(Owner::Xhci, 10, 1), Ok(()));
        assert_eq!(p.free(Owner::Xhci, 12, 1), Ok(()));
        // Two free pages that are not adjacent cannot hold a two-page run.
        assert_eq!(p.alloc(Owner::Xhci, 2), Err(Error::NoMemory));
        assert_eq!(p.alloc(Owner::Xhci, 1), Ok(10));
    }
}
