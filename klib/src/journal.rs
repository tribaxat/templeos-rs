//! Crash recovery for a RedSea drive on a hardware disk (AD8, docs/AD8-Durability.md,
//! decision I59): a redo journal of whole blocks in its own GPT partition. RedSea itself is
//! unchanged; the original was never crash-safe (`BlkWrite`, Kernel/BlkDev/DskBlk.HC:71).
//!
//! A transaction holds every block written to the drive during one file operation. Nothing
//! reaches the drive until [`Journal::commit`]: the descriptor and data blocks go to the
//! journal, a flush, the commit header, a flush (the commit point), the blocks to their
//! homes, a flush, the header cleared, a flush. [`Journal::open`] replays a committed
//! transaction at mount. Every byte read back is checked before anything is written.
//!
//! The device is assumed to promise only that a write followed by a successful flush is on
//! the media: writes between flushes land in any order or not at all, and a write cut off
//! may leave a block torn (docs/P7-Block-Readiness.md, "Errors").
//!
//! Layout, from the journal partition's first block `start`:
//! * `start`: the header. All zero when no transaction is committed. Otherwise the magic
//!   `TOSJRNL1`, `start`, `len` and `n` as `u64`, the CRC-32 of the payload as `u32` at 32,
//!   zero to 40, the drive's window `home` as two `u64` at 40 and 48, the volume's `id` as
//!   `u64` at 56, zero up to 508, and the CRC-32 of bytes 0 to 507 at 508. All little-endian.
//! * `start + 1`: `ceil(n / 64)` descriptor blocks, the home block of each data block as a
//!   `u64`, strictly ascending, zero after the last.
//! * then the `n` data blocks in the order of their homes.
//!
//! The payload CRC covers the descriptor and data blocks. CRC-32 is `gpt::crc32`'s.
use crate::gpt::crc32;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub const BLK: usize = 512;
/// The journal partition's type, 813610AB-182B-41A9-A0BA-9D3018503091 (generated for this
/// project), in on-disk byte order.
pub const TYPE: [u8; 16] = 0xab10_3681_2b18_a941_a0ba_9d30_1850_3091u128.to_be_bytes();
/// The journal blocks used, at most: 8 MiB. A larger partition is used only this far,
/// which bounds the memory a transaction holds.
pub const MAX_BLKS: u64 = 16384;
const MAGIC: &[u8; 8] = b"TOSJRNL1";
/// Home block numbers per descriptor block.
const PER_DESC: usize = BLK / 8;

/// A request to the device, absolute blocks. A buffer is whole blocks.
pub enum Io<'a> {
    Read(u64, &'a mut [u8]),
    Write(u64, &'a [u8]),
    Flush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// The device failed; what reached the media is unknown.
    Io(E),
    /// A committed transaction fails a check: it is not replayed.
    Corrupt(&'static str),
    /// The journal and the drive overlap, or the journal is too small.
    Geometry,
    /// A block outside the drive was written.
    Outside,
    /// An earlier commit failed: what is on the media is unknown until the journal is
    /// opened again, which replays or discards that commit.
    Failed,
    NoMemory,
}

/// The data blocks one transaction holds in a journal of `len` blocks.
pub fn capacity(len: u64) -> usize {
    let l = len.min(MAX_BLKS).saturating_sub(1) as usize;
    // The largest n with n + ceil(n / 64) <= l.
    l - (l + PER_DESC) / (PER_DESC + 1)
}

fn le64(b: &[u8], at: usize) -> u64 {
    let mut v = [0; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

fn zeroed(len: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).ok()?;
    v.resize(len, 0);
    Some(v)
}

/// The journal of one drive: blocks `start` to `start + len` hold it, `home` is the drive's
/// window, `id` the volume's, and `pending` the blocks written since the last commit.
pub struct Journal {
    start: u64,
    len: u64,
    home: (u64, u64),
    id: u64,
    pending: BTreeMap<u64, [u8; BLK]>,
    /// A commit failed on the device; nothing more is written (review M1 of #223).
    failed: bool,
}

impl Journal {
    /// The journal at `start`, `len` blocks, for the drive at blocks `home.0` up to
    /// `home.1` whose volume carries `id` (RedSea's `unique_id`). Replays a committed
    /// transaction first; returns the journal and the number of blocks replayed. On an error
    /// nothing was written, unless it is `Io`, after which the next mount replays again. A
    /// committed header written for another window or volume is `Corrupt("header")`.
    pub fn open<E>(
        start: u64,
        len: u64,
        home: (u64, u64),
        id: u64,
        mut io: impl FnMut(Io) -> Result<(), E>,
    ) -> Result<(Journal, usize), Error<E>> {
        let len = len.min(MAX_BLKS);
        let end = start.checked_add(len).ok_or(Error::Geometry)?;
        if capacity(len) == 0 || home.0 >= home.1 || (start < home.1 && home.0 < end) {
            return Err(Error::Geometry);
        }
        let mut j = Journal {
            start,
            len,
            home,
            id,
            pending: BTreeMap::new(),
            failed: false,
        };
        let mut h = [0; BLK];
        io(Io::Read(start, &mut h)).map_err(Error::Io)?;
        // A header that is not whole is a commit that never completed.
        if &h[..8] != MAGIC || crc32(&[&h[..508]]).to_le_bytes() != h[508..] {
            return Ok((j, 0));
        }
        let n = le64(&h, 24);
        if le64(&h, 8) != start
            || le64(&h, 16) != len
            || (le64(&h, 40), le64(&h, 48)) != home
            || h[36..40].iter().chain(&h[64..508]).any(|&b| b != 0)
            || n == 0
            || n > capacity(len) as u64
        {
            return Err(Error::Corrupt("header"));
        }
        let (n, d) = (n as usize, (n as usize).div_ceil(PER_DESC));
        let mut buf = zeroed((d + n) * BLK).ok_or(Error::NoMemory)?;
        io(Io::Read(start + 1, &mut buf)).map_err(Error::Io)?;
        if crc32(&[&buf]).to_le_bytes() != h[32..36] {
            return Err(Error::Corrupt("payload"));
        }
        let (descs, data) = buf.split_at(d * BLK);
        let mut prev = None;
        for (i, b) in data.as_chunks::<BLK>().0.iter().enumerate() {
            let lba = le64(descs, i * 8);
            if prev.is_some_and(|p| lba <= p) || lba < home.0 || lba >= home.1 {
                return Err(Error::Corrupt("home block"));
            }
            prev = Some(lba);
            j.pending.insert(lba, *b);
        }
        if descs[n * 8..].iter().any(|&b| b != 0) {
            return Err(Error::Corrupt("descriptor"));
        }
        // The header carries the id from before the transaction. A transaction that formats
        // the drive carries the new id in its boot block, which may already be home.
        let formats = j.pending.get(&home.0).is_some_and(|b| le64(b, 40) == id);
        if le64(&h, 56) != id && !formats {
            return Err(Error::Corrupt("header"));
        }
        j.apply(&mut io)?;
        Ok((j, n))
    }

    /// Stages block `lba`; a full transaction is committed first. A block outside the
    /// drive is refused.
    pub fn write<E>(
        &mut self,
        lba: u64,
        b: &[u8; BLK],
        io: impl FnMut(Io) -> Result<(), E>,
    ) -> Result<(), Error<E>> {
        if self.failed {
            return Err(Error::Failed);
        }
        if lba < self.home.0 || lba >= self.home.1 {
            return Err(Error::Outside);
        }
        if self.pending.len() >= capacity(self.len) && !self.pending.contains_key(&lba) {
            self.commit(io)?;
        }
        self.pending.insert(lba, *b);
        Ok(())
    }

    /// The staged blocks from `lba` to `lba + cnt`, with their index from `lba`: a read
    /// copies them over what the device returned.
    pub fn staged(&self, lba: u64, cnt: u64) -> impl Iterator<Item = (usize, &[u8; BLK])> {
        self.pending
            .range(lba..lba.saturating_add(cnt))
            .map(move |(&k, b)| ((k - lba) as usize, b))
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Makes the staged blocks durable as one transaction. After a device error the
    /// journal refuses every further write and commit with `Failed`: the header may be
    /// valid, and a new payload under it could be torn. The next `open` replays or discards.
    pub fn commit<E>(&mut self, io: impl FnMut(Io) -> Result<(), E>) -> Result<(), Error<E>> {
        if self.failed {
            return Err(Error::Failed);
        }
        let r = self.commit_now(io);
        // Any failure: once the header may be durable, no other payload may go under it.
        self.failed = r.is_err();
        r
    }

    fn commit_now<E>(&mut self, mut io: impl FnMut(Io) -> Result<(), E>) -> Result<(), Error<E>> {
        let n = self.pending.len();
        if n == 0 {
            return Ok(());
        }
        let d = n.div_ceil(PER_DESC);
        let mut buf = zeroed((d + n) * BLK).ok_or(Error::NoMemory)?;
        let (descs, data) = buf.split_at_mut(d * BLK);
        for (i, (lba, b)) in self.pending.iter().enumerate() {
            descs[i * 8..i * 8 + 8].copy_from_slice(&lba.to_le_bytes());
            data[i * BLK..(i + 1) * BLK].copy_from_slice(b);
        }
        let mut h = [0; BLK];
        h[..8].copy_from_slice(MAGIC);
        for (at, v) in [
            (8, self.start),
            (16, self.len),
            (24, n as u64),
            (40, self.home.0),
            (48, self.home.1),
            (56, self.id),
        ] {
            h[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        h[32..36].copy_from_slice(&crc32(&[&buf]).to_le_bytes());
        let c = crc32(&[&h[..508]]);
        h[508..].copy_from_slice(&c.to_le_bytes());
        io(Io::Write(self.start + 1, &buf)).map_err(Error::Io)?;
        io(Io::Flush).map_err(Error::Io)?;
        io(Io::Write(self.start, &h)).map_err(Error::Io)?;
        io(Io::Flush).map_err(Error::Io)?;
        self.apply(&mut io)
    }

    /// Writes the staged blocks home, a run of consecutive blocks per request, then clears
    /// the header, each step flushed.
    fn apply<E>(&mut self, io: &mut impl FnMut(Io) -> Result<(), E>) -> Result<(), Error<E>> {
        let mut run: Vec<u8> = Vec::new();
        let mut first = 0;
        let mut blks = self.pending.iter().peekable();
        while let Some((&lba, b)) = blks.next() {
            if run.is_empty() {
                first = lba;
            }
            run.try_reserve(BLK).map_err(|_| Error::NoMemory)?;
            run.extend_from_slice(b);
            if blks.peek().is_none_or(|&(&next, _)| next != lba + 1) {
                io(Io::Write(first, &run)).map_err(Error::Io)?;
                run.clear();
            }
        }
        io(Io::Flush).map_err(Error::Io)?;
        io(Io::Write(self.start, &[0; BLK])).map_err(Error::Io)?;
        io(Io::Flush).map_err(Error::Io)?;
        // A transaction that rewrote the boot block (a format) gave the volume a new id,
        // which the next mount reads and the next header must carry.
        if let Some(b) = self.pending.get(&self.home.0) {
            self.id = le64(b, 40);
        }
        self.pending.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const DISK: u64 = 400;
    const START: u64 = 300;
    const HOME: (u64, u64) = (10, 290);
    const ID: u64 = 0x1234_5678_9ABC;

    /// A journal holding the test transaction, as `write` leaves it.
    fn staged() -> Journal {
        Journal {
            start: START,
            len: DISK - START,
            home: HOME,
            id: ID,
            pending: j_pending(),
            failed: false,
        }
    }

    /// A disk whose writes are volatile until a flush. `crash_after` fails every request
    /// from that index on, as a power cut there would.
    #[derive(Clone)]
    struct Disk {
        durable: Vec<u8>,
        volatile: Vec<(u64, Vec<u8>)>,
        reqs: usize,
        crash_after: usize,
    }

    impl Disk {
        fn new() -> Disk {
            Disk {
                durable: vec![0; DISK as usize * BLK],
                volatile: Vec::new(),
                reqs: 0,
                crash_after: usize::MAX,
            }
        }

        fn view(&self) -> Vec<u8> {
            let mut v = self.durable.clone();
            for (lba, b) in &self.volatile {
                v[*lba as usize * BLK..][..b.len()].copy_from_slice(b);
            }
            v
        }

        fn io(&mut self, r: Io) -> Result<(), ()> {
            if self.reqs >= self.crash_after {
                return Err(());
            }
            self.reqs += 1;
            match r {
                Io::Read(lba, b) => {
                    let v = self.view();
                    b.copy_from_slice(&v[lba as usize * BLK..][..b.len()]);
                }
                Io::Write(lba, b) => self.volatile.push((lba, b.to_vec())),
                Io::Flush => {
                    self.durable = self.view();
                    self.volatile.clear();
                }
            }
            Ok(())
        }

        /// The disks a power cut can leave: every subset of the unflushed writes, and the
        /// last of a subset torn inside its first block, after it, and before its last.
        fn after_crash(&self) -> Vec<Disk> {
            let m = self.volatile.len();
            assert!(m <= 10, "too many unflushed writes to enumerate");
            let mut out = Vec::new();
            for mask in 0u32..1 << m {
                let picked: Vec<_> = (0..m).filter(|i| mask & 1 << i != 0).collect();
                let mut tears = vec![None];
                if let Some(&last) = picked.last() {
                    let len = self.volatile[last].1.len();
                    tears.push(Some(BLK / 2));
                    tears.extend(
                        [BLK, len - BLK]
                            .into_iter()
                            .filter(|&t| 0 < t && t < len)
                            .map(Some),
                    );
                }
                for tear in tears {
                    let mut d = Disk::new();
                    d.durable = self.durable.clone();
                    for &i in &picked {
                        let (lba, b) = &self.volatile[i];
                        let k = if Some(&i) == picked.last() {
                            tear.unwrap_or(b.len())
                        } else {
                            b.len()
                        };
                        d.durable[*lba as usize * BLK..][..k].copy_from_slice(&b[..k]);
                    }
                    out.push(d);
                }
            }
            out
        }

        fn home(&self) -> &[u8] {
            &self.durable[HOME.0 as usize * BLK..HOME.1 as usize * BLK]
        }
    }

    /// As the kernel opens it: with the id the disk's boot block holds now, which a cut in
    /// the middle of the test transaction's home writes has already replaced (review R1).
    fn open_as_mounted(d: &mut Disk) -> Result<(Journal, usize), Error<()>> {
        let id = le64(&d.durable, HOME.0 as usize * BLK + 40);
        Journal::open(START, DISK - START, HOME, id, |r| d.io(r))
    }

    fn open(d: &mut Disk) -> Result<(Journal, usize), Error<()>> {
        Journal::open(START, DISK - START, HOME, ID, |r| d.io(r))
    }

    /// The blocks a transaction writes: runs at both ends of the drive and enough blocks
    /// for two descriptor blocks.
    fn txn() -> Vec<(u64, [u8; BLK])> {
        let lbas = (10..12).chain(100..170).chain([289]);
        lbas.map(|l| (l, [l as u8 ^ 0xA5; BLK])).collect()
    }

    fn old() -> Disk {
        let mut d = Disk::new();
        for l in HOME.0..HOME.1 {
            d.durable[l as usize * BLK..][..BLK].fill(l as u8);
        }
        // The drive's id, as a RedSea boot block holds it; the test transaction replaces it.
        d.durable[HOME.0 as usize * BLK + 40..][..8].copy_from_slice(&ID.to_le_bytes());
        d
    }

    fn new_home() -> Vec<u8> {
        let mut d = old();
        for (l, b) in txn() {
            d.durable[l as usize * BLK..][..BLK].copy_from_slice(&b);
        }
        d.home().to_vec()
    }

    #[test]
    fn capacity_fits() {
        for len in 0..1000u64 {
            let n = capacity(len);
            let l = len.saturating_sub(1) as usize;
            assert!(n + n.div_ceil(PER_DESC) <= l, "{len}");
            assert!(n + 1 + (n + 1).div_ceil(PER_DESC) > l, "{len}");
        }
        assert_eq!(capacity(MAX_BLKS * 4), capacity(MAX_BLKS));
        assert_eq!(capacity(2), 0);
        assert_eq!(capacity(3), 1);
    }

    #[test]
    fn commit_writes_home_and_clears() {
        let mut d = old();
        let (mut j, n) = open(&mut d).unwrap();
        assert_eq!(n, 0);
        for (l, b) in txn() {
            j.write(l, &b, |r| d.io(r)).unwrap();
        }
        // Nothing reached the disk yet, and a read sees the staged blocks.
        assert!(d.volatile.is_empty() && d.reqs == 1);
        let got: Vec<_> = j.staged(99, 3).map(|(i, b)| (i, b[0])).collect();
        assert_eq!(got, [(1, 100 ^ 0xA5), (2, 101 ^ 0xA5)]);
        j.commit(|r| d.io(r)).unwrap();
        assert!(j.is_empty());
        assert_eq!(d.home(), new_home());
        assert!(
            d.durable[START as usize * BLK..][..BLK]
                .iter()
                .all(|&b| b == 0)
        );
        // The read of the header; the journal, header, three home runs and cleared header; four flushes.
        assert_eq!(d.reqs, 1 + 6 + 4);
        assert_eq!(j.write(9, &[0; BLK], |r| d.io(r)), Err(Error::Outside));
        assert_eq!(j.write(290, &[0; BLK], |r| d.io(r)), Err(Error::Outside));
    }

    #[test]
    fn full_transaction_commits_first() {
        let mut d = old();
        let (mut j, _) = Journal::open(START, 4, HOME, ID, |r| d.io(r)).unwrap();
        assert_eq!(capacity(4), 2);
        for l in [20, 21, 20] {
            j.write(l, &[1; BLK], |r| d.io(r)).unwrap();
        }
        assert_eq!(d.reqs, 1, "a rewrite of a staged block needs no room");
        j.write(22, &[2; BLK], |r| d.io(r)).unwrap();
        assert_eq!(d.durable[20 * BLK], 1);
        assert_eq!(
            d.durable[22 * BLK],
            22,
            "the third block waits for the next commit"
        );
        j.commit(|r| d.io(r)).unwrap();
        assert_eq!(d.durable[22 * BLK], 2);
    }

    #[test]
    fn geometry() {
        let mut d = old();
        for (start, len, home) in [
            (START, 2, HOME),
            (100, 50, HOME),
            (5, 6, HOME),
            (START, 10, (20, 20)),
            (u64::MAX - 2, 10, HOME),
        ] {
            let r = Journal::open(start, len, home, ID, |r| d.io(r));
            assert_eq!(r.err(), Some(Error::Geometry), "{start} {len}");
        }
        assert!(Journal::open(4, 6, HOME, ID, |r| d.io(r)).is_ok());
    }

    /// Every crash point of a commit, with every set of unflushed writes landing and the
    /// last of them torn: recovery leaves the old state before the commit flush and the
    /// new state after it; at the commit header's own window either. A second crash at
    /// every point of that recovery changes nothing.
    #[test]
    fn crash_points() {
        let (old_home, new_home) = (old().home().to_vec(), new_home());
        let mut clean = old();
        let (mut j, _) = open(&mut clean).unwrap();
        for (l, b) in txn() {
            j.write(l, &b, |r| clean.io(r)).unwrap();
        }
        let base = clean.reqs;
        let mut total = clean.clone();
        j.commit(|r| total.io(r)).unwrap();
        // Requests from `base`: journal, flush, header, flush (the commit point), the home
        // runs, flush, cleared header, flush.
        let commit_flush = base + 3;
        let mut cases = 0;
        for k in base..=total.reqs {
            let mut d = clean.clone();
            d.crash_after = k;
            let mut j2 = staged();
            assert_eq!(j2.commit(|r| d.io(r)).is_ok(), k == total.reqs);
            for pre in d.after_crash() {
                cases += 1;
                let mut c = pre.clone();
                let (_, n) = open_as_mounted(&mut c).unwrap();
                let home = c.home().to_vec();
                if k < commit_flush {
                    assert_eq!(home, old_home, "crash at {k}");
                    assert_eq!(n, 0);
                } else if k > commit_flush {
                    assert_eq!(home, new_home, "crash at {k}");
                } else {
                    assert!(home == old_home || home == new_home, "crash at {k}");
                }
                // The recovery itself cut off at each of its requests, then run again.
                if n > 0 {
                    for r in 0..c.reqs {
                        let mut g = pre.clone();
                        g.crash_after = r;
                        assert!(open_as_mounted(&mut g).is_err());
                        for mut g2 in g.after_crash() {
                            cases += 1;
                            open_as_mounted(&mut g2).unwrap();
                            assert_eq!(g2.home(), new_home, "crash at {k}, recovery at {r}");
                        }
                    }
                }
            }
        }
        assert!(cases > 100, "{cases}");
    }

    fn j_pending() -> BTreeMap<u64, [u8; BLK]> {
        txn().into_iter().collect()
    }

    fn committed() -> Disk {
        let mut d = old();
        let mut j = staged();
        // Stop after the commit point: journal, flush, header, flush.
        d.crash_after = d.reqs + 4;
        assert!(j.commit(|r| d.io(r)).is_err());
        d.crash_after = usize::MAX;
        d.volatile.clear();
        d
    }

    #[test]
    fn replay_counts_and_validates() {
        let mut d = committed();
        let before = d.durable.clone();
        let (_, n) = open(&mut d).unwrap();
        assert_eq!(n, txn().len());
        assert_eq!(d.home(), new_home());
        let s = START as usize * BLK;
        let reseal = |d: &mut Disk| {
            let c = crc32(&[&d.durable[s..s + 508]]);
            d.durable[s + 508..s + 512].copy_from_slice(&c.to_le_bytes());
        };
        type Edit = fn(&mut Vec<u8>, usize);
        let cases: [(&str, Edit, bool); 9] = [
            ("header", |b, s| b[s + 8] ^= 1, true),
            ("header", |b, s| b[s + 16] ^= 1, true),
            ("header", |b, s| b[s + 100] = 1, true),
            ("header", |b, s| b[s + 24..s + 32].fill(0), true),
            ("header", |b, s| b[s + 24..s + 32].fill(0xFF), true),
            ("payload", |b, s| b[s + 3 * BLK + 7] ^= 1, false),
            ("payload", |b, s| b[s + 2 * BLK - 1] ^= 1, false),
            ("clean", |b, s| b[s + 3] ^= 1, false),
            ("clean", |b, s| b[s + 509] ^= 1, false),
        ];
        for (what, edit, seal) in cases {
            let mut d = Disk::new();
            d.durable = before.clone();
            edit(&mut d.durable, s);
            if seal {
                reseal(&mut d);
            }
            let image = d.durable.clone();
            match open(&mut d) {
                Ok((_, 0)) => assert_eq!(what, "clean"),
                Err(Error::Corrupt(w)) => assert_eq!(w, what),
                r => panic!("{what}: {:?}", r.map(|(_, n)| n)),
            }
            assert_eq!(d.durable, image, "{what}: nothing written");
        }
    }

    /// Descriptors that pass the payload CRC but name blocks outside the drive or out of
    /// order, or carry bytes after the last: a journal written by something else.
    #[test]
    fn bad_descriptors() {
        let s = START as usize * BLK;
        let n = txn().len();
        type Edit = fn(&mut [u8], usize);
        let cases: [(&str, Edit); 4] = [
            ("home block", |b, _| {
                b[..8].copy_from_slice(&9u64.to_le_bytes())
            }),
            ("home block", |b, n| {
                b[(n - 1) * 8..n * 8].copy_from_slice(&290u64.to_le_bytes())
            }),
            ("home block", |b, _| {
                b[8..16].copy_from_slice(&10u64.to_le_bytes())
            }),
            ("descriptor", |b, n| b[n * 8] = 1),
        ];
        for (what, edit) in cases {
            let mut d = committed();
            let d_blks = n.div_ceil(PER_DESC);
            let p = s + BLK;
            edit(&mut d.durable[p..p + d_blks * BLK], n);
            let c = crc32(&[&d.durable[p..p + (d_blks + n) * BLK]]);
            d.durable[s + 32..s + 36].copy_from_slice(&c.to_le_bytes());
            let c = crc32(&[&d.durable[s..s + 508]]);
            d.durable[s + 508..s + 512].copy_from_slice(&c.to_le_bytes());
            let image = d.durable.clone();
            assert_eq!(open(&mut d).err(), Some(Error::Corrupt(what)));
            assert_eq!(d.durable, image);
        }
    }

    #[test]
    fn io_errors() {
        let mut d = committed();
        d.crash_after = 0;
        assert_eq!(open(&mut d).err(), Some(Error::Io(())));
        let mut d = old();
        let (mut j, _) = open(&mut d).unwrap();
        j.write(50, &[7; BLK], |r| d.io(r)).unwrap();
        d.crash_after = d.reqs + 1;
        assert_eq!(j.commit(|r| d.io(r)), Err(Error::Io(())));
        assert!(!j.is_empty(), "a failed commit keeps its blocks");
    }

    /// Review M1 of #223: a commit that fails after its header is durable leaves the header
    /// valid. A retried commit would overwrite the payload under it, so the journal refuses
    /// every write and commit until it is opened again, which replays the first commit.
    #[test]
    fn failed_commit_poisons() {
        let new = new_home();
        // Each request of a commit fails in turn: journal, flush, header, flush, three home
        // runs, flush, cleared header, flush.
        for fail_at in 0..10 {
            let mut d = old();
            let mut j = staged();
            d.crash_after = d.reqs + fail_at;
            assert_eq!(j.commit(|r| d.io(r)), Err(Error::Io(())), "{fail_at}");
            d.crash_after = usize::MAX;
            let reqs = d.reqs;
            assert_eq!(j.write(50, &[9; BLK], |r| d.io(r)), Err(Error::Failed));
            assert_eq!(j.commit(|r| d.io(r)), Err(Error::Failed));
            assert_eq!(d.reqs, reqs, "nothing more reaches the device");
            // What a power cut leaves of the unflushed writes is the next mount's to sort out;
            // with all of them landed, the reopened journal gives the old or the new state.
            let (_, n) = open(&mut d).unwrap();
            let home = d.home().to_vec();
            if fail_at >= 4 {
                // The last flush failing finds the cleared header landed: nothing to replay.
                let replayed = if fail_at == 9 { 0 } else { txn().len() };
                assert_eq!((home == new, n), (true, replayed), "{fail_at}");
            } else {
                assert!(home == old().home() || home == new, "{fail_at}");
            }
        }
    }

    /// A format rewrites the boot block and its id: once that commit is home, later headers
    /// carry the new id, so a cut after their commit point still replays at the next mount.
    #[test]
    fn format_moves_id() {
        let mut d = old();
        let (mut j, _) = open(&mut d).unwrap();
        let mut boot = [0; BLK];
        boot[40..48].copy_from_slice(&(ID + 7).to_le_bytes());
        j.write(HOME.0, &boot, |r| d.io(r)).unwrap();
        j.commit(|r| d.io(r)).unwrap();
        j.write(50, &[3; BLK], |r| d.io(r)).unwrap();
        // Cut after the commit point: journal, flush, header, flush.
        d.crash_after = d.reqs + 4;
        assert!(j.commit(|r| d.io(r)).is_err());
        d.crash_after = usize::MAX;
        let r = Journal::open(START, DISK - START, HOME, ID + 7, |r| d.io(r));
        assert_eq!(r.map(|(_, n)| n), Ok(1));
        assert_eq!(d.durable[50 * BLK], 3);
    }

    /// Review M2 of #223: a committed header is bound to the drive's window and volume id,
    /// so a header left from an earlier volume never replays over a new one.
    #[test]
    fn header_bound_to_volume() {
        for (home, id) in [((10, 289), ID), ((11, 290), ID), (HOME, ID + 1)] {
            let mut d = committed();
            let image = d.durable.clone();
            let r = Journal::open(START, DISK - START, home, id, |r| d.io(r));
            assert_eq!(r.err(), Some(Error::Corrupt("header")), "{home:?} {id}");
            assert_eq!(d.durable, image);
        }
    }
}
