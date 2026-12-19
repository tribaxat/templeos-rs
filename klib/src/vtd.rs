//! The VT-d tables of the AD22 device grant (#642, docs/AD22-Driver-Agent.md): one legacy-mode
//! domain for one bus-0 function, a 39-bit address width (three second-level levels) and
//! identity addresses confined to the DMA reservation. The kernel writes what this module
//! computes into seven zeroed pages; no memory or register is touched here.

const PAGE: u64 = 4096;
/// Root, context, the level-3 table, two level-2 tables and two level-1 tables. The second
/// table of a level is used only when the window crosses a 1 GiB or 2 MiB boundary.
pub const TABLES: usize = 7;
/// Present for root and context entries; read and write for second-level entries.
const P: u64 = 1;
const RW: u64 = 3;
/// The largest window two level-1 tables always cover, wherever it starts.
pub const WINDOW_MAX: u64 = 2 << 20;
/// Bytes a 39-bit domain translates.
const AW39: u64 = 1 << 39;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Misaligned or empty tables or window, a window over `WINDOW_MAX` or past 39 bits.
    Layout,
    /// An address outside the window or not page aligned.
    Range,
}

/// A primary fault record (FRCD): its high and low words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub high: u64,
    pub low: u64,
}

impl Fault {
    /// Whether the record holds a fault (F); an overflow alone leaves it clear.
    pub fn pending(&self) -> bool {
        self.high >> 63 != 0
    }
    pub fn sid(&self) -> u16 {
        let b = self.high.to_le_bytes();
        u16::from_le_bytes([b[0], b[1]])
    }
    pub fn reason(&self) -> u8 {
        self.high.to_le_bytes()[4]
    }
    /// T=0 is a write request.
    pub fn write(&self) -> bool {
        self.high >> 62 & 1 == 0
    }
    pub fn page(&self) -> u64 {
        self.low & !0xfff
    }
}

/// A domain: where its tables lie, the identity window it may translate and the requester.
#[derive(Clone, Copy, Debug)]
pub struct Domain {
    tables: u64,
    base: u64,
    end: u64,
    devfn: u8,
    did: u16,
}

impl Domain {
    /// `tables` is the first of `TABLES` contiguous zeroed pages; `base..end` the window.
    pub fn new(tables: u64, base: u64, end: u64, devfn: u8, did: u16) -> Result<Domain, Error> {
        let fits = tables
            .checked_add(TABLES as u64 * PAGE)
            .is_some_and(|e| e <= AW39);
        if !fits
            || !tables.is_multiple_of(PAGE)
            || !base.is_multiple_of(PAGE)
            || !end.is_multiple_of(PAGE)
            || end <= base
            || end - base > WINDOW_MAX
            || end > AW39
            || did == 0
        {
            return Err(Error::Layout);
        }
        Ok(Domain {
            tables,
            base,
            end,
            devfn,
            did,
        })
    }

    /// The root table's address, for RTADDR.
    pub fn root(&self) -> u64 {
        self.tables
    }

    fn at(page: u64, slot: u64) -> u64 {
        page * PAGE + slot * 8
    }

    fn l2(&self, iova: u64) -> u64 {
        if iova >> 30 == self.base >> 30 { 3 } else { 4 }
    }

    fn l1(&self, iova: u64) -> u64 {
        if iova >> 21 == self.base >> 21 { 5 } else { 6 }
    }

    fn page(&self, n: u64) -> u64 {
        self.tables + n * PAGE
    }

    /// The writes that build the empty domain, as (byte offset from the tables, value): the
    /// root entry of bus 0, the context entry, and the table entries down to level 1 for the
    /// window's first and last page, which repeat the first's when they share tables. No leaf
    /// is present.
    pub fn build(&self) -> [(u64, u64); 7] {
        let ctx = u64::from(self.devfn) * 2;
        let mut out = [
            (Self::at(0, 0), self.page(1) | P),
            (Self::at(1, ctx), self.page(2) | P),
            // AW=1 (39 bits, three levels), domain id in bits 23:8 of the high word.
            (Self::at(1, ctx + 1), u64::from(self.did) << 8 | 1),
            (0, 0),
            (0, 0),
            (0, 0),
            (0, 0),
        ];
        for (i, iova) in [self.base, self.end - PAGE].into_iter().enumerate() {
            let (l2, l1) = (self.l2(iova), self.l1(iova));
            out[3 + i * 2] = (Self::at(2, iova >> 30 & 511), self.page(l2) | RW);
            out[4 + i * 2] = (Self::at(l2, iova >> 21 & 511), self.page(l1) | RW);
        }
        out
    }

    /// The byte offset (from the tables) and value of the leaf that maps `iova` to itself.
    pub fn leaf(&self, iova: u64) -> Result<(u64, u64), Error> {
        if !iova.is_multiple_of(PAGE) || iova < self.base || iova >= self.end {
            return Err(Error::Range);
        }
        Ok((Self::at(self.l1(iova), iova >> 12 & 511), iova | RW))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    const MB: u64 = 1 << 20;

    /// A hardware walk of bus 0 as VT-d legacy mode does it: root, context (present, AW=1,
    /// translated), then three levels; `None` where an entry lacks read or write.
    fn translate(mem: &BTreeMap<u64, u64>, root: u64, devfn: u8, iova: u64) -> Option<u64> {
        let rd = |a: u64| mem.get(&a).copied().unwrap_or(0);
        let r = rd(root);
        if r & 1 == 0 || iova >= AW39 {
            return None;
        }
        let c = (r & !0xfff) + u64::from(devfn) * 16;
        let (lo, hi) = (rd(c), rd(c + 8));
        if lo & 1 == 0 || lo >> 2 & 3 != 0 || hi & 7 != 1 {
            return None;
        }
        let mut t = lo & !0xfff;
        for shift in [30, 21, 12] {
            let e = rd(t + (iova >> shift & 511) * 8);
            if e & 3 != 3 {
                return None;
            }
            t = e & !0xfff;
        }
        Some(t | iova & 0xfff)
    }

    fn apply(mem: &mut BTreeMap<u64, u64>, d: &Domain, w: &[(u64, u64)]) {
        for &(off, v) in w {
            mem.insert(d.root() + off, v);
        }
    }

    #[test]
    fn layout_is_checked() {
        assert!(Domain::new(0x10_0000, MB, 2 * MB, 0x30, 1).is_ok());
        for (t, b, e, did) in [
            (0x10_0001, MB, 2 * MB, 1),
            (0x10_0000, MB + 1, 2 * MB, 1),
            (0x10_0000, 2 * MB, MB, 1),
            (0x10_0000, MB, MB, 1),
            (0x10_0000, MB, MB + WINDOW_MAX + 4096, 1),
            (0x10_0000, AW39 - 4096, AW39 + 4096, 1),
            (AW39 - 4096, MB, 2 * MB, 1),
            (!0xfff, MB, 2 * MB, 1),
            (0x10_0000, MB, 2 * MB, 0),
        ] {
            assert_eq!(Domain::new(t, b, e, 0x30, did).err(), Some(Error::Layout));
        }
    }

    #[test]
    fn only_mapped_pages_translate() {
        // Windows inside one 2 MiB chunk, across a 2 MiB and across a 1 GiB boundary.
        for base in [0x7f0_0000, 0x7f8_0000, (1 << 30) - MB / 2] {
            let d = Domain::new(0x20_0000, base, base + MB, 0x30, 1).unwrap();
            let mut mem = BTreeMap::new();
            apply(&mut mem, &d, &d.build());
            assert_eq!(mem.get(&d.root()), Some(&(d.page(1) | 1)));
            // Empty domain: nothing translates, not even the window or the tables.
            for a in [base, base + MB - 4096, d.root(), 0] {
                assert_eq!(translate(&mem, d.root(), 0x30, a), None);
            }
            let first = d.leaf(base).unwrap();
            let last = d.leaf(base + MB - 4096).unwrap();
            apply(&mut mem, &d, &[first, last]);
            assert_eq!(translate(&mem, d.root(), 0x30, base + 8), Some(base + 8));
            assert_eq!(
                translate(&mem, d.root(), 0x30, base + MB - 1),
                Some(base + MB - 1)
            );
            // Neighbours, another requester and the tables themselves stay unreachable.
            for a in [base + 4096, base - 4096, base + MB, d.root()] {
                assert_eq!(translate(&mem, d.root(), 0x30, a), None, "{a:#x}");
            }
            assert_eq!(translate(&mem, d.root(), 0x38, base), None);
            // Revocation clears the leaf: the page no longer translates.
            apply(&mut mem, &d, &[(first.0, 0)]);
            assert_eq!(translate(&mem, d.root(), 0x30, base), None);
            assert!(translate(&mem, d.root(), 0x30, base + MB - 4096).is_some());
        }
    }

    #[test]
    fn fault_records() {
        // The probe's record: F, write, reason 5, requester 00:06.0, page 0x101000.
        let f = Fault {
            high: 0x8000_0005_0000_0030,
            low: 0x10_1010,
        };
        assert!(f.pending() && f.write());
        assert_eq!((f.sid(), f.reason(), f.page()), (0x30, 5, 0x10_1000));
        let read = Fault {
            high: 0x4000_0006_0000_0038,
            low: 0,
        };
        assert!(!read.pending() && !read.write());
        assert_eq!((read.sid(), read.reason()), (0x38, 6));
    }

    #[test]
    fn leaves_stay_in_the_window() {
        let d = Domain::new(0x20_0000, MB, 2 * MB, 0x30, 1).unwrap();
        for a in [MB - 4096, 2 * MB, MB + 1, 0, !0xfff] {
            assert_eq!(d.leaf(a), Err(Error::Range));
        }
        // Every leaf lies in a level-1 page, never in the root, context or upper tables.
        for a in (MB..2 * MB).step_by(4096) {
            let (off, v) = d.leaf(a).unwrap();
            assert!((5 * 4096..7 * 4096).contains(&off));
            assert_eq!(v, a | 3);
        }
    }
}
