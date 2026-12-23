//! The VT-d tables of the AD22 device grants (#642, #759, docs/AD22-Driver-Agent.md): a root
//! and a bus-0 context table the unit shares, and one legacy-mode domain per granted bus-0
//! function with its own domain ID and second-level tables, a 39-bit address width (three
//! levels) and identity addresses confined to the DMA reservation. It also decides which
//! invalidations each change needs on units that require write-buffer flushing (CAP.RWBF) or
//! cache not-present entries (CAP.CM), the order in which fault records are drained, and the
//! queued-invalidation descriptors. The kernel writes what this module computes into zeroed
//! pages; no memory or register is touched here.

const PAGE: u64 = 4096;
/// The root table and the context table of bus 0, shared by every domain.
pub const ROOT_TABLES: usize = 2;
/// A domain's level-3 table, two level-2 tables and two level-1 tables. The second table of a
/// level is used only when the window crosses a 1 GiB or 2 MiB boundary.
pub const TABLES: usize = 5;
/// Domains one unit holds at most; their IDs are 1 to `DOMAINS`.
pub const DOMAINS: usize = 4;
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
    /// Whether the record holds a fault (F).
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

/// FSTS: primary fault overflow (PFO) and primary pending fault (PPF).
pub const PFO: u32 = 1;
pub const PPF: u32 = 2;

/// The fault recording registers to read after FSTS read `status` on a unit with `records`
/// of them: every one, from the record FSTS.FRI names (record 0 when FRI is out of range),
/// wrapping around. None when neither PPF nor PFO is set. The caller clears each record that
/// holds a fault, then PFO.
pub fn records(status: u32, records: usize) -> impl Iterator<Item = usize> {
    let n = if status & (PFO | PPF) == 0 {
        0
    } else {
        records
    };
    let fri = usize::from(status.to_le_bytes()[1]);
    let start = if fri < records { fri } else { 0 };
    (0..n).map(move |i| (start + i) % records)
}

/// Whether FSTS reports that faults were lost because every record was full.
pub fn overflow(status: u32) -> bool {
    status & PFO != 0
}

/// The root entry of bus 0, which names the context table, as (byte offset from the root
/// tables, value). `root` is the first of `ROOT_TABLES` contiguous zeroed pages.
pub fn root_entry(root: u64) -> (u64, u64) {
    (0, (root + PAGE) | P)
}

/// The domain IDs a unit hands out: one per domain, never reused, never 0 (a caching-mode
/// unit tags not-present entries with 0).
#[derive(Clone, Copy, Debug)]
pub struct Ids {
    next: u16,
    last: u16,
}

impl Ids {
    /// The IDs CAP.ND (bits 2:0) allows, at most `DOMAINS`. ND 7 is reserved: no ID.
    pub fn new(cap: u64) -> Ids {
        let nd = cap & 7;
        let count: u64 = if nd > 6 { 0 } else { 1 << (4 + 2 * nd) };
        let last = count.saturating_sub(1).min(DOMAINS as u64);
        Ids {
            next: 1,
            last: u16::try_from(last).unwrap_or(0),
        }
    }

    /// The ID `take` hands out next, if any is left.
    pub fn peek(&self) -> Option<u16> {
        (self.next <= self.last).then_some(self.next)
    }

    pub fn take(&mut self) -> Option<u16> {
        let id = self.peek()?;
        self.next += 1;
        Some(id)
    }
}

/// What a unit requires of the software that changes its tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// CAP.RWBF: table writes reach the unit only after a write-buffer flush.
    pub rwbf: bool,
    /// CAP.CM: the unit may cache not-present entries, so making one present invalidates.
    pub cm: bool,
    /// ECAP.QI: queued invalidation is available.
    pub qi: bool,
    /// ECAP.C: page walks snoop the CPU caches.
    pub coherent: bool,
}

/// A change to a domain's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The function's context entry was made present.
    Context,
    /// Leaves were made present.
    Map,
    /// Leaves were cleared.
    Unmap,
}

/// Which steps make a change visible to the unit. `steps` gives their order; each completes
/// before the device is told about the change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub write_buffer: bool,
    pub context: bool,
    pub iotlb: bool,
}

/// One step of a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// GCMD.WBF, so the unit sees every table write.
    WriteBuffer,
    /// A device-selective context-cache invalidation.
    Context,
    /// A domain-selective IOTLB invalidation.
    Iotlb,
}

impl Plan {
    /// The plan's steps in the order they must run: the flush first, so no invalidation lets
    /// the unit refill its caches from writes it has not seen; the context before the IOTLB.
    pub fn steps(self) -> impl Iterator<Item = Step> {
        [
            self.write_buffer.then_some(Step::WriteBuffer),
            self.context.then_some(Step::Context),
            self.iotlb.then_some(Step::Iotlb),
        ]
        .into_iter()
        .flatten()
    }
}

impl Caps {
    pub fn new(cap: u64, ecap: u64) -> Caps {
        Caps {
            rwbf: cap >> 4 & 1 != 0,
            cm: cap >> 7 & 1 != 0,
            qi: ecap >> 1 & 1 != 0,
            coherent: ecap & 1 != 0,
        }
    }

    pub fn plan(self, change: Change) -> Plan {
        Plan {
            write_buffer: self.rwbf,
            context: change == Change::Context && self.cm,
            iotlb: change == Change::Unmap || self.cm,
        }
    }
}

/// The CCMD value of a device-selective context-cache invalidation for requester `sid`
/// (ICC, CIRG=3, domain 0 as a caching-mode unit requires for formerly not-present entries).
pub fn ccmd_device(sid: u16) -> u64 {
    1 << 63 | 3 << 61 | u64::from(sid) << 16
}

/// The IOTLB register value of a domain-selective invalidation that drains reads and writes.
pub fn iotlb_domain(did: u16) -> u64 {
    1 << 63 | 2 << 60 | 1 << 49 | 1 << 48 | u64::from(did) << 32
}

/// The global forms, used once after a new root is published.
pub const CCMD_GLOBAL: u64 = 1 << 63 | 1 << 61;
pub const IOTLB_GLOBAL: u64 = 1 << 63 | 1 << 60 | 1 << 49 | 1 << 48;

/// Queued-invalidation descriptors (128-bit, legacy mode), as (low, high).
pub mod qi {
    /// Context-cache invalidation of one requester (G=3).
    pub fn context_device(sid: u16) -> [u64; 2] {
        [1 | 3 << 4 | u64::from(sid) << 32, 0]
    }
    pub const CONTEXT_GLOBAL: [u64; 2] = [1 | 1 << 4, 0];
    /// IOTLB invalidation of one domain (G=2), draining reads and writes.
    pub fn iotlb_domain(did: u16) -> [u64; 2] {
        [2 | 2 << 4 | 1 << 7 | 1 << 6 | u64::from(did) << 16, 0]
    }
    pub const IOTLB_GLOBAL: [u64; 2] = [2 | 1 << 4 | 1 << 7 | 1 << 6, 0];
    /// Invalidation wait: once every earlier descriptor completed, the unit writes `data` to
    /// the 4-byte aligned `status` (SW).
    pub fn wait(status: u64, data: u32) -> [u64; 2] {
        [5 | 1 << 5 | u64::from(data) << 32, status]
    }
    /// A fenced wait (FN): the unit processes no later descriptor before every earlier one
    /// completed. It also writes 1 to `status`, since a wait with neither SW nor IF is
    /// invalid; nothing reads that word.
    pub fn fence(status: u64) -> [u64; 2] {
        let [lo, hi] = wait(status, 1);
        [lo | 1 << 6, hi]
    }
}

/// What a storage command's release takes from the drained faults (#760).
#[derive(Debug, PartialEq, Eq)]
pub struct Taken {
    /// The faults of the command's requester, oldest first, removed from the queue.
    pub mine: alloc::vec::Vec<Fault>,
    /// Faults of other requesters dropped, oldest first, to keep the queue bounded.
    pub dropped: usize,
    /// Whether the command fails: its requester faulted, or the unit lost records
    /// (`overflow`), which may have been its own.
    pub faulted: bool,
}

/// Removes the faults of requester `sid` from `queue`, keeps at most `kept` of the others and
/// says whether the command fails.
pub fn take_of(
    queue: &mut alloc::collections::VecDeque<Fault>,
    sid: u16,
    kept: usize,
    overflow: bool,
) -> Taken {
    let mut mine = alloc::vec::Vec::new();
    queue.retain(|f| {
        let m = f.sid() == sid;
        if m {
            mine.push(*f);
        }
        !m
    });
    let dropped = queue.len().saturating_sub(kept);
    queue.drain(..dropped);
    let faulted = overflow || !mine.is_empty();
    Taken {
        mine,
        dropped,
        faulted,
    }
}

/// The pages `bytes` from `address` touch, as page addresses: what a command's buffer needs
/// mapped (#760). Empty for no bytes or an overflowing span.
pub fn span(address: u64, bytes: usize) -> impl Iterator<Item = u64> {
    let first = address & !(PAGE - 1);
    let end = address
        .checked_add(bytes as u64)
        .filter(|_| bytes > 0)
        .map_or(first, |e| e.div_ceil(PAGE) * PAGE);
    (first..end).step_by(4096)
}

/// A domain: where its tables lie, the identity window it may translate, the requester and
/// its domain ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Domain {
    tables: u64,
    base: u64,
    end: u64,
    sid: u16,
    did: u16,
}

impl Domain {
    /// `tables` is the first of `TABLES` contiguous zeroed pages; `base..end` the window.
    pub fn new(tables: u64, base: u64, end: u64, sid: u16, did: u16) -> Result<Domain, Error> {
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
            sid,
            did,
        })
    }

    /// The domain's level-3 table, which its context entry names.
    pub fn tables(&self) -> u64 {
        self.tables
    }

    pub fn did(&self) -> u16 {
        self.did
    }

    /// The function's slot in the context table of its bus.
    pub fn devfn(&self) -> u8 {
        self.sid.to_le_bytes()[0]
    }

    /// The requester ID of the function.
    pub fn sid(&self) -> u16 {
        self.sid
    }

    fn at(page: u64, slot: u64) -> u64 {
        page * PAGE + slot * 8
    }

    fn l2(&self, iova: u64) -> u64 {
        if iova >> 30 == self.base >> 30 { 1 } else { 2 }
    }

    fn l1(&self, iova: u64) -> u64 {
        if iova >> 21 == self.base >> 21 { 3 } else { 4 }
    }

    fn page(&self, n: u64) -> u64 {
        self.tables + n * PAGE
    }

    /// The writes that build the empty domain, as (byte offset from its tables, value): the
    /// table entries down to level 1 for the window's first and last page, which repeat the
    /// first's when they share tables. No leaf is present.
    pub fn build(&self) -> [(u64, u64); 4] {
        let mut out = [(0, 0); 4];
        for (i, iova) in [self.base, self.end - PAGE].into_iter().enumerate() {
            let (l2, l1) = (self.l2(iova), self.l1(iova));
            out[i * 2] = (Self::at(0, iova >> 30 & 511), self.page(l2) | RW);
            out[1 + i * 2] = (Self::at(l2, iova >> 21 & 511), self.page(l1) | RW);
        }
        out
    }

    /// The function's context entry, as (byte offset from the root tables, value): the high
    /// word (AW=1, 39 bits, three levels; the domain ID in bits 23:8) first, then the low word,
    /// whose P makes it present. Written after `build`. Only for a function on bus 0, the one
    /// bus the root tables cover.
    pub fn context(&self) -> [(u64, u64); 2] {
        debug_assert!(self.sid <= 0xff);
        let c = PAGE + u64::from(self.devfn()) * 16;
        [(c + 8, u64::from(self.did) << 8 | 1), (c, self.tables | P)]
    }

    /// The byte offset (from its tables) and value of the leaf that maps `iova` to itself.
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
    const ROOT: u64 = 0x10_0000;
    const A: u8 = 0x30;
    const B: u8 = 0x40;

    /// A unit as the VT-d specification lets it behave: with RWBF its view of memory changes
    /// only at a write-buffer flush; it caches context entries and translations, present ones
    /// always and not-present ones too with CM, until the matching invalidation.
    struct Sim {
        caps: Caps,
        cpu: BTreeMap<u64, u64>,
        seen: BTreeMap<u64, u64>,
        context: BTreeMap<u8, Option<(u64, u16)>>,
        iotlb: BTreeMap<(u16, u64), Option<u64>>,
        /// Requests a busy device keeps issuing, between any two steps of a plan.
        hot: alloc::vec::Vec<(u8, u64)>,
    }

    impl Sim {
        fn new(caps: Caps) -> Sim {
            let mut s = Sim {
                caps,
                cpu: BTreeMap::new(),
                seen: BTreeMap::new(),
                context: BTreeMap::new(),
                iotlb: BTreeMap::new(),
                hot: alloc::vec::Vec::new(),
            };
            let (off, v) = root_entry(ROOT);
            s.write(ROOT + off, v);
            s.flush();
            s
        }

        fn write(&mut self, a: u64, v: u64) {
            self.cpu.insert(a, v);
            if !self.caps.rwbf {
                self.seen.insert(a, v);
            }
        }

        fn flush(&mut self) {
            self.seen = self.cpu.clone();
        }

        fn rd(&self, a: u64) -> u64 {
            self.seen.get(&a).copied().unwrap_or(0)
        }

        /// What the kernel does: the plan's steps for `change` in `d`, in `Plan::steps` order.
        fn run(&mut self, d: &Domain, change: Change) {
            let steps: alloc::vec::Vec<Step> = self.caps.plan(change).steps().collect();
            self.run_steps(d, &steps);
        }

        /// Runs `steps`; after each one the device asks again for every `hot` address, so the
        /// unit may refill its caches from what it sees at that moment.
        fn run_steps(&mut self, d: &Domain, steps: &[Step]) {
            for step in steps {
                match step {
                    Step::WriteBuffer => self.flush(),
                    Step::Context => {
                        self.context.remove(&d.devfn());
                    }
                    Step::Iotlb => self.iotlb.retain(|k, _| k.0 != d.did()),
                }
                for (devfn, iova) in self.hot.clone() {
                    self.translate(devfn, iova);
                }
            }
        }

        /// Builds `d` and makes its context entry present, as `Unit::add_domain`.
        fn add(&mut self, d: &Domain) {
            for (off, v) in d.build() {
                self.write(d.tables() + off, v);
            }
            for (off, v) in d.context() {
                self.write(ROOT + off, v);
            }
            self.run(d, Change::Context);
        }

        fn set(&mut self, d: &Domain, iova: u64, present: bool) {
            let (off, v) = d.leaf(iova).unwrap();
            self.write(d.tables() + off, if present { v } else { 0 });
        }

        fn translate(&mut self, devfn: u8, iova: u64) -> Option<u64> {
            let ctx = match self.context.get(&devfn) {
                Some(c) => *c,
                None => {
                    let r = self.rd(ROOT);
                    let c = (r & 1 != 0)
                        .then(|| (r & !0xfff) + u64::from(devfn) * 16)
                        .and_then(|c| {
                            let (lo, hi) = (self.rd(c), self.rd(c + 8));
                            let did =
                                u16::from_le_bytes([hi.to_le_bytes()[1], hi.to_le_bytes()[2]]);
                            (lo & 1 != 0 && lo >> 2 & 3 == 0 && hi & 7 == 1)
                                .then_some((lo & !0xfff, did))
                        });
                    if c.is_some() || self.caps.cm {
                        self.context.insert(devfn, c);
                    }
                    c
                }
            };
            let (l3, did) = ctx?;
            if iova >= AW39 {
                return None;
            }
            let page = iova & !0xfff;
            let t = match self.iotlb.get(&(did, page)) {
                Some(t) => *t,
                None => {
                    let mut t = Some(l3);
                    for shift in [30, 21, 12] {
                        t = t.and_then(|t| {
                            let e = self.rd(t + (iova >> shift & 511) * 8);
                            (e & 3 == 3).then_some(e & !0xfff)
                        });
                    }
                    if t.is_some() || self.caps.cm {
                        self.iotlb.insert((did, page), t);
                    }
                    t
                }
            };
            t.map(|t| t | iova & 0xfff)
        }
    }

    fn every() -> [Caps; 4] {
        let c = |rwbf, cm| Caps {
            rwbf,
            cm,
            ..Caps::default()
        };
        [
            c(false, false),
            c(true, false),
            c(false, true),
            c(true, true),
        ]
    }

    /// Two domains over the same window, A (00:06.0) and B (00:08.0), with IDs from a unit
    /// whose CAP.ND is 0.
    fn two(base: u64) -> (Domain, Domain) {
        let mut ids = Ids::new(0);
        let a = Domain::new(0x20_0000, base, base + MB, A.into(), ids.take().unwrap()).unwrap();
        let b = Domain::new(0x30_0000, base, base + MB, B.into(), ids.take().unwrap()).unwrap();
        (a, b)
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
            for caps in every() {
                let (d, _) = two(base);
                let mut s = Sim::new(caps);
                // No context entry yet: the function is blocked.
                assert_eq!(s.translate(A, base), None);
                s.add(&d);
                // Empty domain: nothing translates, not even the window or the tables.
                for a in [base, base + MB - 4096, d.tables(), ROOT, 0] {
                    assert_eq!(s.translate(A, a), None);
                }
                s.set(&d, base, true);
                s.set(&d, base + MB - 4096, true);
                s.run(&d, Change::Map);
                assert_eq!(s.translate(A, base + 8), Some(base + 8), "{caps:?}");
                assert_eq!(s.translate(A, base + MB - 1), Some(base + MB - 1));
                // Neighbours, another requester and the tables themselves stay unreachable.
                for a in [base + 4096, base - 4096, base + MB, d.tables()] {
                    assert_eq!(s.translate(A, a), None, "{a:#x}");
                }
                assert_eq!(s.translate(0x38, base), None);
                // Revocation clears the leaf: the page no longer translates.
                s.set(&d, base, false);
                s.run(&d, Change::Unmap);
                assert_eq!(s.translate(A, base), None, "{caps:?}");
                assert!(s.translate(A, base + MB - 4096).is_some());
            }
        }
    }

    #[test]
    fn domains_stay_apart() {
        let base = 0x7f0_0000;
        let (pa, pb) = (base, base + 4096);
        for caps in every() {
            let (a, b) = two(base);
            assert_ne!(a.did(), b.did());
            let mut s = Sim::new(caps);
            s.add(&a);
            s.add(&b);
            s.set(&a, pa, true);
            s.run(&a, Change::Map);
            s.set(&b, pb, true);
            s.run(&b, Change::Map);
            // Each reaches its own page; the unit has cached A's translation of `pa`.
            assert_eq!(s.translate(A, pa), Some(pa));
            assert_eq!(s.translate(B, pb), Some(pb));
            // Edge case 1: each device's DMA to the other's page faults.
            assert_eq!(s.translate(B, pa), None, "{caps:?}");
            assert_eq!(s.translate(A, pb), None, "{caps:?}");
            // Edge case 2: A's teardown leaves B's domain and translations unchanged.
            let b_tables: alloc::vec::Vec<_> = s
                .cpu
                .range(b.tables()..b.tables() + TABLES as u64 * PAGE)
                .map(|(k, v)| (*k, *v))
                .collect();
            s.set(&a, pa, false);
            s.run(&a, Change::Unmap);
            assert_eq!(s.translate(A, pa), None);
            assert_eq!(s.translate(B, pb), Some(pb));
            assert!(
                s.cpu
                    .range(b.tables()..b.tables() + TABLES as u64 * PAGE)
                    .map(|(k, v)| (*k, *v))
                    .eq(b_tables)
            );
        }
    }

    #[test]
    fn caching_mode_invalidates_new_entries() {
        let cm = Caps {
            cm: true,
            ..Caps::default()
        };
        assert_eq!(
            cm.plan(Change::Map),
            Plan {
                iotlb: true,
                ..Plan::default()
            }
        );
        let base = 0x7f0_0000;
        let (a, _) = two(base);
        let mut s = Sim::new(cm);
        // The device asked before its context entry and its leaf existed; a caching-mode
        // unit remembers both misses.
        assert_eq!(s.translate(A, base), None);
        s.add(&a);
        assert_eq!(s.translate(A, base), None);
        s.set(&a, base, true);
        s.run(&a, Change::Map);
        // Edge case 3: the first access after the device learns of the buffer succeeds.
        assert_eq!(s.translate(A, base), Some(base));
        // Without caching mode nothing need be invalidated when an entry becomes present.
        let plain = Caps::default();
        assert_eq!(plain.plan(Change::Map), Plan::default());
        assert_eq!(plain.plan(Change::Context), Plan::default());
    }

    #[test]
    fn write_buffer_is_flushed_first() {
        let rwbf = Caps {
            rwbf: true,
            ..Caps::default()
        };
        for change in [Change::Context, Change::Map, Change::Unmap] {
            assert!(rwbf.plan(change).write_buffer);
            assert!(!Caps::default().plan(change).write_buffer);
        }
        // Edge case 4: the unit sees a new leaf, and loses a cleared one, only after the flush.
        let base = 0x7f0_0000;
        let (a, _) = two(base);
        let mut s = Sim::new(rwbf);
        s.add(&a);
        s.set(&a, base, true);
        assert_eq!(s.translate(A, base), None);
        s.run(&a, Change::Map);
        assert_eq!(s.translate(A, base), Some(base));
        s.set(&a, base, false);
        s.run(&a, Change::Unmap);
        assert_eq!(s.translate(A, base), None);
        // The order matters on a unit with both: a busy device lets an IOTLB invalidation
        // that runs before the flush refill from the stale view.
        let both = Caps {
            rwbf: true,
            cm: true,
            ..Caps::default()
        };
        let mapped = |steps: Option<&[Step]>| {
            let mut s = Sim::new(both);
            s.add(&a);
            s.hot.push((A, base));
            s.set(&a, base, true);
            match steps {
                Some(steps) => s.run_steps(&a, steps),
                None => s.run(&a, Change::Map),
            }
            s.hot.clear();
            s.translate(A, base)
        };
        assert_eq!(
            both.plan(Change::Map)
                .steps()
                .collect::<alloc::vec::Vec<_>>(),
            [Step::WriteBuffer, Step::Iotlb]
        );
        assert_eq!(mapped(None), Some(base));
        assert_eq!(mapped(Some(&[Step::Iotlb, Step::WriteBuffer])), None);
    }

    #[test]
    fn domain_ids_run_out() {
        // Edge case 7: IDs are distinct, never 0, and refused once exhausted.
        let mut ids = Ids::new(0);
        let got: alloc::vec::Vec<u16> = core::iter::from_fn(|| ids.take()).take(8).collect();
        assert_eq!(got, (1..=4).collect::<alloc::vec::Vec<u16>>());
        assert_eq!(DOMAINS, 4);
        assert_eq!(ids.take(), None);
        // ND=6 allows 65,536 IDs, still capped; ND=7 is reserved.
        let mut wide = Ids::new(6);
        assert_eq!(core::iter::from_fn(|| wide.take()).take(8).count(), DOMAINS);
        assert_eq!(Ids::new(7).take(), None);
        // QEMU's CAP: ND=6.
        assert_eq!(Ids::new(0x80d2_008c_2226_0206).take(), Some(1));
    }

    #[test]
    fn capabilities() {
        // QEMU 11.1 by default: no RWBF, no CM, QI, not coherent.
        let q = Caps::new(0x80d2_008c_2226_0206, 0xf42);
        assert_eq!(
            q,
            Caps {
                qi: true,
                ..Caps::default()
            }
        );
        // caching-mode=on sets CAP bit 7.
        assert!(Caps::new(0x80d2_008c_2226_0286, 0xf42).cm);
        assert!(Caps::new(1 << 4, 1).rwbf && Caps::new(0, 1).coherent);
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
    fn every_record_is_drained() {
        let order = |status, n| records(status, n).collect::<alloc::vec::Vec<_>>();
        // Edge case 6: from FRI on, wrapping, every record once.
        assert_eq!(order(2 << 8 | PPF | PFO, 4), [2, 3, 0, 1]);
        assert_eq!(order(PPF, 1), [0]);
        // An overflow alone still scans every record; FRI out of range starts at 0.
        assert_eq!(order(PFO, 3), [0, 1, 2]);
        assert_eq!(order(9 << 8 | PPF, 4), [0, 1, 2, 3]);
        assert!(order(0, 4).is_empty() && order(PPF, 0).is_empty());
        assert!(overflow(PFO | PPF) && !overflow(PPF));
    }

    #[test]
    fn invalidation_encodings() {
        // Register forms: ICC with CIRG, IVT with IIRG, DR and DW.
        assert_eq!(ccmd_device(0x30), 0xe000_0000_0030_0000);
        assert_eq!(CCMD_GLOBAL, 0xa000_0000_0000_0000);
        assert_eq!(iotlb_domain(2), 0xa003_0002_0000_0000);
        assert_eq!(IOTLB_GLOBAL, 0x9003_0000_0000_0000);
        // Descriptors: type in bits 3:0, granularity in 5:4, reserved bits clear.
        assert_eq!(qi::context_device(0x40), [0x0000_0040_0000_0031, 0]);
        assert_eq!(qi::iotlb_domain(3), [0x0003_00e2, 0]);
        assert_eq!(qi::wait(0x10_2000, 7), [0x0000_0007_0000_0025, 0x10_2000]);
        assert_eq!(qi::CONTEXT_GLOBAL, [0x11, 0]);
        assert_eq!(qi::IOTLB_GLOBAL, [0xd2, 0]);
    }

    #[test]
    fn leaves_stay_in_the_window() {
        let d = Domain::new(0x20_0000, MB, 2 * MB, 0x30, 1).unwrap();
        for a in [MB - 4096, 2 * MB, MB + 1, 0, !0xfff] {
            assert_eq!(d.leaf(a), Err(Error::Range));
        }
        // Every leaf lies in a level-1 page, never in the level-3 or level-2 tables.
        for a in (MB..2 * MB).step_by(4096) {
            let (off, v) = d.leaf(a).unwrap();
            assert!((3 * 4096..5 * 4096).contains(&off));
            assert_eq!(v, a | 3);
        }
        // The context entry lies in the shared context page, at the function's slot.
        assert_eq!(
            d.context(),
            [(4096 + 0x300 + 8, 0x101), (4096 + 0x300, 0x20_0001)]
        );
        assert_eq!(root_entry(ROOT), (0, (ROOT + 4096) | 1));
    }

    #[test]
    fn context_is_invalidated_before_the_iotlb() {
        // #760: a caching-mode unit whose context entry became present needs both; the
        // context must go first, or the IOTLB refills through the stale context entry.
        for rwbf in [false, true] {
            let caps = Caps {
                rwbf,
                cm: true,
                ..Caps::default()
            };
            let steps: alloc::vec::Vec<Step> = caps.plan(Change::Context).steps().collect();
            let want: &[Step] = if rwbf {
                &[Step::WriteBuffer, Step::Context, Step::Iotlb]
            } else {
                &[Step::Context, Step::Iotlb]
            };
            assert_eq!(steps, want);
        }
        // The fenced wait between them: type 5, SW and FN, the status address in the high word.
        assert_eq!(qi::fence(0x10_2004), [0x0000_0001_0000_0065, 0x10_2004]);
    }

    #[test]
    fn spans_cover_whole_pages() {
        let s = |a, b| span(a, b).collect::<alloc::vec::Vec<_>>();
        assert_eq!(s(0x1000, 512), [0x1000]);
        assert_eq!(s(0x1000, 4096), [0x1000]);
        assert_eq!(s(0x1ff0, 0x20), [0x1000, 0x2000]);
        assert_eq!(s(0x1000, 128 * 1024).len(), 32);
        assert!(s(0x1000, 0).is_empty());
        assert!(s(u64::MAX - 10, 100).is_empty());
    }

    /// The confined storage drivers' rule (#760), against simulated controllers that decode
    /// their commands as the hardware does.
    mod storage {
        use super::*;
        use crate::{ahci, blk, nvme};

        const NVME: u8 = 0x20;
        const AHCI: u8 = 0x28;
        const BASE: u64 = 0x7f0_0000;
        /// What `iommu_probe::COMMAND_PAGES` allows: 32 bounce pages and the PRP list.
        const COMMAND_PAGES: usize = 33;

        /// Every page an NVMe controller touches for a read or write: PRP1's, then PRP2 as
        /// data or as a list read from `list` (NVMe 2.0 4.1.1).
        fn nvme_touches(sqe: &nvme::Sqe, blk: usize, list: &[u64]) -> alloc::vec::Vec<u64> {
            let prp1 = u64::from(sqe.0[6]) | u64::from(sqe.0[7]) << 32;
            let prp2 = u64::from(sqe.0[8]) | u64::from(sqe.0[9]) << 32;
            let len = ((sqe.0[12] & 0xffff) as usize + 1) * blk;
            let mut out: alloc::vec::Vec<u64> =
                span(prp1, len.min(4096 - (prp1 % 4096) as usize)).collect();
            let rest = len.saturating_sub(4096 - (prp1 % 4096) as usize);
            if rest > 4096 {
                out.push(prp2 & !0xfff);
                out.extend(list.iter().take(rest.div_ceil(4096)));
            } else if rest > 0 {
                out.push(prp2 & !0xfff);
            }
            out
        }

        /// Every page an AHCI HBA touches for a command: the command table's PRDT entries
        /// (AHCI 1.3.1 4.2.3), each a data base and a byte count minus one.
        fn ahci_touches(c: &ahci::Command) -> alloc::vec::Vec<u64> {
            let prds = usize::from(u16::from_le_bytes([c.header[2], c.header[3]]));
            c.table[128..128 + prds * 16]
                .as_chunks::<16>()
                .0
                .iter()
                .flat_map(|p| {
                    let dba = u64::from_le_bytes(p[..8].try_into().unwrap());
                    let dbc = u32::from_le_bytes(p[12..16].try_into().unwrap()) & 0x3f_ffff;
                    span(dba, dbc as usize + 1)
                })
                .collect()
        }

        /// The kernel's per-command sequence: map, run, then clear and invalidate.
        fn map(s: &mut Sim, d: &Domain, pages: &[u64]) {
            assert!(pages.len() <= COMMAND_PAGES);
            for &p in pages {
                s.set(d, p, true);
            }
            s.run(d, Change::Map);
        }

        fn release(s: &mut Sim, d: &Domain, pages: &[u64]) {
            for &p in pages {
                s.set(d, p, false);
            }
            s.run(d, Change::Unmap);
        }

        fn reaches(s: &mut Sim, devfn: u8, pages: &[u64]) -> bool {
            pages.iter().all(|&p| s.translate(devfn, p) == Some(p))
        }

        #[test]
        fn nvme_maps_each_command_and_releases_it() {
            let (queues, list_at, bounce) = ([BASE, BASE + 4096], BASE + 5 * 4096, BASE + 6 * 4096);
            for caps in every() {
                let d = Domain::new(0x20_0000, BASE, BASE + MB, NVME.into(), 1).unwrap();
                let mut s = Sim::new(caps);
                s.add(&d);
                map(&mut s, &d, &queues);
                for bytes in [512, 4096, 8192, 3 * 4096, 32 * 4096] {
                    let p = nvme::prp(bounce, bytes, list_at).unwrap();
                    let blocks = u32::try_from(bytes / 512).unwrap();
                    let sqe = nvme::Sqe::rw(false, 1, 1, 0, blocks, &p).unwrap();
                    let touched = nvme_touches(&sqe, 512, &p.list);
                    let pages = p.pages();
                    // Whatever the controller touches is mapped for this command, nothing else.
                    assert!(touched.iter().all(|t| pages.contains(t)), "{bytes}");
                    assert_eq!(p.list.is_empty(), !pages.contains(&list_at));
                    assert!(!reaches(&mut s, NVME, &touched), "{caps:?} {bytes} before");
                    map(&mut s, &d, &pages);
                    assert!(reaches(&mut s, NVME, &touched), "{caps:?} {bytes}");
                    release(&mut s, &d, &pages);
                    // Edge case 3: a late DMA of the finished command faults on every page.
                    for t in &touched {
                        assert_eq!(s.translate(NVME, *t), None, "{caps:?} {bytes} {t:#x}");
                    }
                    assert!(reaches(&mut s, NVME, &queues));
                }
                // Edge case 1: a forged PRP1 names a page no command maps.
                let p = nvme::prp(bounce, 512, list_at).unwrap();
                let mut sqe = nvme::Sqe::rw(false, 1, 1, 0, 1, &p).unwrap();
                map(&mut s, &d, &p.pages());
                sqe.0[6] = u32::try_from(BASE + 2 * 4096).unwrap();
                let forged = nvme_touches(&sqe, 512, &[]);
                assert_eq!(s.translate(NVME, forged[0]), None);
                release(&mut s, &d, &p.pages());
            }
        }

        #[test]
        fn nvme_largest_command_fits_its_limit() {
            // Edge case 5: the deepest queue the driver runs is one command, and its largest
            // transfer (the whole bounce buffer) needs every data page and the list.
            let bounce = BASE + 6 * 4096;
            let p = nvme::prp(bounce, 32 * 4096, BASE + 5 * 4096).unwrap();
            assert_eq!(p.pages().len(), COMMAND_PAGES);
            let d = Domain::new(0x20_0000, BASE, BASE + MB, NVME.into(), 1).unwrap();
            assert!(p.pages().iter().all(|&a| d.leaf(a).is_ok()));
        }

        #[test]
        fn ahci_maps_each_command_and_releases_it() {
            let meta = BASE + 0x10_000;
            let bounce = meta + 4096;
            let dev = blk::Dev {
                blk_size: 512,
                blocks: 1 << 20,
                read_only: false,
            };
            for caps in every() {
                let d = Domain::new(0x20_0000, BASE, BASE + MB, AHCI.into(), 2).unwrap();
                let mut s = Sim::new(caps);
                s.add(&d);
                map(&mut s, &d, &[meta]);
                for bytes in [512, 4096, 8192, 128 * 1024] {
                    let r = ahci::Region {
                        address: bounce,
                        bytes,
                    };
                    let c = ahci::command(
                        &dev,
                        ahci::Operation::Read,
                        0,
                        (bytes / 512) as u64,
                        bytes,
                        meta + 1280,
                        &[r],
                        false,
                    )
                    .unwrap()
                    .unwrap();
                    let touched = ahci_touches(&c);
                    let pages: alloc::vec::Vec<u64> = span(r.address, r.bytes).collect();
                    assert_eq!(touched, pages);
                    assert!(pages.len() <= COMMAND_PAGES);
                    map(&mut s, &d, &pages);
                    assert!(reaches(&mut s, AHCI, &touched), "{caps:?} {bytes}");
                    release(&mut s, &d, &pages);
                    for t in &touched {
                        assert_eq!(s.translate(AHCI, *t), None, "{caps:?} {bytes} {t:#x}");
                    }
                    // The metadata page (command list, received FIS, table) stays mapped.
                    assert!(reaches(&mut s, AHCI, &[meta]));
                }
            }
        }

        #[test]
        fn release_takes_its_faults_and_fails_on_overflow() {
            let f = |sid: u16, page: u64| Fault {
                high: 1 << 63 | 5 << 32 | u64::from(sid),
                low: page,
            };
            let mut q: alloc::collections::VecDeque<Fault> = [
                f(0x30, 0x1000),
                f(0x20, 0x2000),
                f(0x40, 0x3000),
                f(0x20, 0x4000),
            ]
            .into();
            let t = take_of(&mut q, 0x20, 64, false);
            assert_eq!(t.mine, [f(0x20, 0x2000), f(0x20, 0x4000)]);
            assert!(t.faulted);
            assert_eq!(q, [f(0x30, 0x1000), f(0x40, 0x3000)]);
            // A clean command with other requesters' faults pending passes.
            let t = take_of(&mut q, 0x20, 64, false);
            assert!(!t.faulted && t.mine.is_empty() && t.dropped == 0);
            // Review F2: a stale fault of another requester held QEMU's one record, so the
            // command's own fault was lost to overflow: the command still fails.
            let t = take_of(&mut q, 0x20, 64, true);
            assert!(t.faulted && t.mine.is_empty());
            // The others are bounded, oldest dropped first.
            let t = take_of(&mut q, 0x20, 1, false);
            assert_eq!((t.dropped, q.len()), (1, 1));
            assert_eq!(q[0], f(0x40, 0x3000));
        }

        #[test]
        fn a_skipped_invalidation_leaves_the_page_reachable() {
            // The control for the cases above: a unit that caches the translation keeps it
            // when the leaf is cleared without the IOTLB invalidation.
            let d = Domain::new(0x20_0000, BASE, BASE + MB, NVME.into(), 1).unwrap();
            let mut s = Sim::new(Caps::default());
            s.add(&d);
            map(&mut s, &d, &[BASE]);
            assert!(reaches(&mut s, NVME, &[BASE]));
            s.set(&d, BASE, false);
            s.run_steps(&d, &[]);
            assert!(reaches(&mut s, NVME, &[BASE]));
        }
    }
}
