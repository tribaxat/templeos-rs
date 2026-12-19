//! Hardware-independent NVMe logic for the block contract of docs/P7-Block-Readiness.md:
//! controller register values, 64-byte submission and 16-byte completion entries, one
//! queue pair's ring bookkeeping, Identify parsing and PRP construction. Register
//! offsets and field positions follow the NVM Express Base Specification 2.0 (sections
//! 3.1 and 4) and the NVM Command Set Specification 1.0 (Read, Write, Flush, Identify
//! Namespace). See docs/P7-NVMe-Host-Logic.md.
//!
//! Every value read from the controller is untrusted: bad values return an error and
//! never panic. No MMIO, DMA or clock is touched here; these are ordinary Rust values
//! that the kernel driver copies to and from its DMA memory.
use crate::blk;
use alloc::string::String;
use alloc::vec::Vec;

/// PCI class, subclass and programming interface of an NVMe controller.
pub const PCI_CLASS: (u8, u8, u8) = (0x01, 0x08, 0x02);
/// The memory page size the driver selects (`CC.MPS` = 0): the kernel's page size.
pub const PAGE: usize = 4096;
/// Entries per queue, admin and I/O: the project budget of the block contract.
pub const MAX_ENTRIES: u16 = 64;
/// Per-command wait of the block contract, in milliseconds.
pub const COMMAND_MS: u32 = 1000;
/// The wait of an I/O Flush: the spec gives Flush no bound, and on QEMU it lasts as long
/// as the host takes to write back its file cache (I99).
pub const FLUSH_MS: u32 = 10_000;
/// Waits per command before the controller goes offline: a command whose first wait ends
/// without its completion is given one more of the same length, never resubmitted (I99).
pub const WAITS: u32 = 2;

/// The length of each of a command's [`WAITS`] waits: [`FLUSH_MS`] for an I/O Flush,
/// [`COMMAND_MS`] for any other command (admin opcode 0 is not a flush).
pub fn wait_ms(sqe: &Sqe, admin: bool) -> u32 {
    if !admin && sqe.0[0] as u8 == OP_FLUSH {
        FLUSH_MS
    } else {
        COMMAND_MS
    }
}
/// Project cap on the controller-ready wait derived from `CAP.TO`.
pub const READY_MAX_MS: u32 = 30_000;
/// Largest transfer of one command, and the size of the driver's bounce buffer: 128 KiB,
/// so NVMe needs 38 pages of the shared 1 MiB DMA reservation (option A of
/// docs/P7-DMA-Integration.md). Larger requests are split by [`chunks`].
pub const MAX_TRANSFER: usize = PAGE << MAX_MDTS;
const MAX_MDTS: u8 = 5;

/// Register offsets in BAR0.
pub const REG_CAP: usize = 0x00;
pub const REG_VS: usize = 0x08;
pub const REG_CC: usize = 0x14;
pub const REG_CSTS: usize = 0x1C;
pub const REG_AQA: usize = 0x24;
pub const REG_ASQ: usize = 0x28;
pub const REG_ACQ: usize = 0x30;

/// `CC` to enable the controller: NVM command set, 4 KiB pages, round robin, 64-byte
/// submission and 16-byte completion entries.
pub const CC_ENABLE: u32 = 1 | (6 << 16) | (4 << 20);

/// Admin opcodes.
pub const OP_CREATE_SQ: u8 = 0x01;
pub const OP_CREATE_CQ: u8 = 0x05;
pub const OP_IDENTIFY: u8 = 0x06;
/// NVM command set opcodes.
pub const OP_FLUSH: u8 = 0x00;
pub const OP_WRITE: u8 = 0x01;
pub const OP_READ: u8 = 0x02;
/// Identify CNS values.
pub const CNS_NAMESPACE: u8 = 0x00;
pub const CNS_CONTROLLER: u8 = 0x01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An argument or a controller value outside its valid range.
    Invalid,
    /// Valid, but beyond what this driver supports.
    Unsupported,
    /// No free command identifier in the queue.
    Full,
    /// A completion that does not match an outstanding command.
    Protocol,
    /// A register reads all ones: the function is gone.
    Offline,
    /// `CSTS.CFS`: the controller reports a fatal status.
    Fault,
}

fn bits(v: u64, lo: u32, n: u32) -> u64 {
    (v >> lo) & ((1 << n) - 1)
}

/// The `CAP` register, validated for this driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    /// Entries an I/O queue may have (`MQES` + 1).
    pub max_entries: u32,
    /// Doorbell stride in bytes (`4 << DSTRD`).
    pub stride: usize,
    /// `CAP.TO` in 500 ms units.
    pub to: u8,
}

impl Cap {
    pub fn decode(cap: u64) -> Result<Self, Error> {
        if cap == u64::MAX {
            return Err(Error::Offline);
        }
        let mqes = bits(cap, 0, 16) as u32;
        let css = bits(cap, 37, 8);
        let (mps_min, mps_max) = (bits(cap, 48, 4), bits(cap, 52, 4));
        // MQES is 0-based and the spec forbids 0 (a one-entry queue cannot hold anything).
        if mqes == 0 || mps_max < mps_min {
            return Err(Error::Invalid);
        }
        // The NVM command set (CSS bit 0) with 4 KiB pages.
        if css & 1 == 0 || mps_min != 0 {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            max_entries: mqes + 1,
            stride: 4 << bits(cap, 32, 4),
            to: bits(cap, 24, 8) as u8,
        })
    }

    /// The wait for `CSTS.RDY` after a change of `CC.EN`. A `TO` of zero is still given
    /// one unit; the result is capped at [`READY_MAX_MS`].
    pub fn ready_ms(&self) -> u32 {
        (u32::from(self.to.max(1)) * 500).min(READY_MAX_MS)
    }

    /// Entries for a queue: `want` bounded by `MQES` and [`MAX_ENTRIES`].
    pub fn entries(&self, want: u16) -> Result<u16, Error> {
        let n = u32::from(want.min(MAX_ENTRIES)).min(self.max_entries);
        if n < 2 {
            return Err(Error::Invalid);
        }
        Ok(n as u16)
    }

    /// Offset in BAR0 of the submission tail (`cq` false) or completion head doorbell
    /// of queue `qid`, checked against the BAR's length.
    pub fn doorbell(&self, qid: u16, cq: bool, bar_len: usize) -> Result<usize, Error> {
        let at = (2 * usize::from(qid) + usize::from(cq))
            .checked_mul(self.stride)
            .and_then(|o| o.checked_add(0x1000))
            .ok_or(Error::Invalid)?;
        match at.checked_add(4) {
            Some(end) if end <= bar_len => Ok(at),
            _ => Err(Error::Invalid),
        }
    }
}

/// `VS`: major and minor version. Version 1.0 and later are accepted.
pub fn version(vs: u32) -> Result<(u16, u8), Error> {
    if vs == u32::MAX {
        return Err(Error::Offline);
    }
    let major = (vs >> 16) as u16;
    if major == 0 {
        return Err(Error::Unsupported);
    }
    Ok((major, (vs >> 8) as u8))
}

/// `CSTS`: whether `RDY` is set; a fatal status or a vanished function is an error.
pub fn ready(csts: u32) -> Result<bool, Error> {
    if csts == u32::MAX {
        return Err(Error::Offline);
    }
    if csts & 2 != 0 {
        return Err(Error::Fault);
    }
    Ok(csts & 1 != 0)
}

/// `AQA` for admin queues of `sq` and `cq` entries.
pub fn aqa(sq: u16, cq: u16) -> Result<u32, Error> {
    if !(2..=4096).contains(&sq) || !(2..=4096).contains(&cq) {
        return Err(Error::Invalid);
    }
    Ok((u32::from(cq) - 1) << 16 | (u32::from(sq) - 1))
}

/// A submission queue entry as sixteen command dwords.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sqe(pub [u32; 16]);

impl Sqe {
    fn new(op: u8, cid: u16, nsid: u32, prp1: u64, prp2: u64) -> Self {
        let mut d = [0; 16];
        d[0] = u32::from(op) | u32::from(cid) << 16;
        d[1] = nsid;
        d[6] = prp1 as u32;
        d[7] = (prp1 >> 32) as u32;
        d[8] = prp2 as u32;
        d[9] = (prp2 >> 32) as u32;
        Sqe(d)
    }

    pub fn encode(&self) -> [u8; 64] {
        let mut b = [0; 64];
        for (chunk, d) in b.as_chunks_mut::<4>().0.iter_mut().zip(self.0) {
            chunk.copy_from_slice(&d.to_le_bytes());
        }
        b
    }

    pub fn cid(&self) -> u16 {
        (self.0[0] >> 16) as u16
    }

    /// Identify into the 4096-byte page at `prp1`, which must not cross a page.
    pub fn identify(cid: u16, nsid: u32, cns: u8, prp1: u64) -> Result<Self, Error> {
        if !prp1.is_multiple_of(PAGE as u64) {
            return Err(Error::Invalid);
        }
        let mut s = Self::new(OP_IDENTIFY, cid, nsid, prp1, 0);
        s.0[10] = u32::from(cns);
        Ok(s)
    }

    /// Create I/O Completion Queue: physically contiguous, polled (no interrupt).
    pub fn create_cq(cid: u16, qid: u16, entries: u16, base: u64) -> Result<Self, Error> {
        let mut s = Self::new(OP_CREATE_CQ, cid, 0, queue_base(qid, entries, base)?, 0);
        s.0[10] = u32::from(qid) | (u32::from(entries) - 1) << 16;
        s.0[11] = 1;
        Ok(s)
    }

    /// Create I/O Submission Queue bound to completion queue `cqid`.
    pub fn create_sq(
        cid: u16,
        qid: u16,
        entries: u16,
        cqid: u16,
        base: u64,
    ) -> Result<Self, Error> {
        if cqid == 0 {
            return Err(Error::Invalid);
        }
        let mut s = Self::new(OP_CREATE_SQ, cid, 0, queue_base(qid, entries, base)?, 0);
        s.0[10] = u32::from(qid) | (u32::from(entries) - 1) << 16;
        s.0[11] = 1 | u32::from(cqid) << 16;
        Ok(s)
    }

    /// Read (`write` false) or Write of `blocks` blocks from `lba`.
    pub fn rw(
        write: bool,
        cid: u16,
        nsid: u32,
        lba: u64,
        blocks: u32,
        prp: &Prp,
    ) -> Result<Self, Error> {
        if blocks == 0 || blocks > 65536 || nsid == 0 {
            return Err(Error::Invalid);
        }
        let op = if write { OP_WRITE } else { OP_READ };
        let mut s = Self::new(op, cid, nsid, prp.prp1, prp.prp2);
        s.0[10] = lba as u32;
        s.0[11] = (lba >> 32) as u32;
        s.0[12] = blocks - 1;
        Ok(s)
    }

    pub fn flush(cid: u16, nsid: u32) -> Self {
        Self::new(OP_FLUSH, cid, nsid, 0, 0)
    }
}

fn queue_base(qid: u16, entries: u16, base: u64) -> Result<u64, Error> {
    if qid == 0 || entries < 2 || !base.is_multiple_of(PAGE as u64) {
        return Err(Error::Invalid);
    }
    Ok(base)
}

/// The status field of a completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Status code type: 0 generic, 1 command specific, 2 media and data integrity.
    pub sct: u8,
    pub sc: u8,
    /// Do not retry.
    pub dnr: bool,
}

impl Status {
    pub fn ok(&self) -> bool {
        self.sct == 0 && self.sc == 0
    }
}

/// A completion queue entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cqe {
    /// Command-specific dword 0.
    pub dw0: u32,
    pub sq_head: u16,
    pub sq_id: u16,
    pub cid: u16,
    pub phase: bool,
    pub status: Status,
}

impl Cqe {
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let b: &[u8; 16] = bytes.try_into().map_err(|_| Error::Invalid)?;
        let d = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (dw2, dw3) = (d(8), d(12));
        Ok(Self {
            dw0: d(0),
            sq_head: dw2 as u16,
            sq_id: (dw2 >> 16) as u16,
            cid: dw3 as u16,
            phase: dw3 & 1 << 16 != 0,
            status: Status {
                sc: (dw3 >> 17) as u8,
                sct: ((dw3 >> 25) & 7) as u8,
                dnr: dw3 & 1 << 31 != 0,
            },
        })
    }
}

/// A slot taken by [`Queue::submit`]: write the entry with command identifier `cid`
/// at submission slot `slot`, then write `tail` to the submission doorbell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submit {
    pub cid: u16,
    pub slot: u16,
    pub tail: u16,
}

/// The bookkeeping of one submission and completion queue pair of equal size.
///
/// Outstanding commands stay below the entry count, so neither ring can overflow:
/// the controller fetches no more than were submitted and posts one completion each.
/// Command identifiers are the indices of set bits in `busy`; one is reused only
/// after its completion has been consumed. `slot` records each identifier's submission
/// slot and `fetched` the identifiers the controller has fetched, as completions'
/// submission heads report it: a command can complete only after its fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Queue {
    qid: u16,
    n: u16,
    sq_tail: u16,
    sq_head: u16,
    cq_head: u16,
    phase: bool,
    busy: u64,
    fetched: u64,
    slot: [u8; MAX_ENTRIES as usize],
}

impl Queue {
    pub fn new(qid: u16, entries: u16) -> Result<Self, Error> {
        if !(2..=MAX_ENTRIES).contains(&entries) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            qid,
            n: entries,
            sq_tail: 0,
            sq_head: 0,
            cq_head: 0,
            phase: true,
            busy: 0,
            fetched: 0,
            slot: [0; MAX_ENTRIES as usize],
        })
    }

    /// Slots from `a` up to `b`, going forward around the ring.
    fn dist(&self, a: u16, b: u16) -> u16 {
        (b + self.n - a) % self.n
    }

    pub fn outstanding(&self) -> u32 {
        self.busy.count_ones()
    }

    /// The completion slot to read next.
    pub fn cq_slot(&self) -> u16 {
        self.cq_head
    }

    pub fn submit(&mut self) -> Result<Submit, Error> {
        let slot = self.sq_tail;
        if self.outstanding() + 1 >= u32::from(self.n) || (slot + 1) % self.n == self.sq_head {
            return Err(Error::Full);
        }
        let cid = (!self.busy).trailing_zeros() as u16;
        self.busy |= 1 << cid;
        self.slot[usize::from(cid)] = slot as u8;
        self.sq_tail = (slot + 1) % self.n;
        Ok(Submit {
            cid,
            slot,
            tail: self.sq_tail,
        })
    }

    /// Consumes the entry read from [`Self::cq_slot`]. `Ok(None)`: the controller has not
    /// posted it yet (phase tag unchanged). `Ok(Some(head))`: the entry completes the
    /// command `cqe.cid`; write `head` to the completion doorbell. `Err(Protocol)`: the
    /// entry names no outstanding command, a command the controller has not fetched,
    /// or a submission head behind the last one or past the tail; the state is
    /// unchanged and the controller must be reset.
    pub fn complete(&mut self, cqe: &Cqe) -> Result<Option<u16>, Error> {
        if cqe.phase != self.phase {
            return Ok(None);
        }
        let n = self.n;
        if cqe.sq_id != self.qid
            || cqe.cid >= n
            || self.busy & 1 << cqe.cid == 0
            || cqe.sq_head >= n
            || self.dist(self.sq_head, cqe.sq_head) > self.dist(self.sq_head, self.sq_tail)
        {
            return Err(Error::Protocol);
        }
        // The commands whose slots the new head has passed are fetched.
        let ahead = self.dist(self.sq_head, cqe.sq_head);
        let mut fetched = self.fetched;
        for cid in 0..n {
            let slot = u16::from(self.slot[usize::from(cid)]);
            if self.busy & 1 << cid != 0 && self.dist(self.sq_head, slot) < ahead {
                fetched |= 1 << cid;
            }
        }
        if fetched & 1 << cqe.cid == 0 {
            return Err(Error::Protocol);
        }
        self.busy &= !(1 << cqe.cid);
        self.fetched = fetched & !(1 << cqe.cid);
        self.sq_head = cqe.sq_head;
        self.cq_head = (self.cq_head + 1) % n;
        if self.cq_head == 0 {
            self.phase = !self.phase;
        }
        Ok(Some(self.cq_head))
    }
}

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn le64(b: &[u8], at: usize) -> u64 {
    u64::from(le32(b, at)) | u64::from(le32(b, at + 4)) << 32
}

/// An identify string with trailing spaces dropped and non-printable bytes as `?`.
fn ascii(b: &[u8]) -> String {
    let s: String = b
        .iter()
        .map(|&c| {
            if (0x20..0x7F).contains(&c) {
                c as char
            } else {
                '?'
            }
        })
        .collect();
    String::from(s.trim_end_matches(' '))
}

/// What the driver uses of Identify Controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctrl {
    pub serial: String,
    pub model: String,
    pub firmware: String,
    /// Bytes one command may move: `MDTS` bounded by [`MAX_TRANSFER`].
    pub max_transfer: usize,
    /// Number of namespaces (`NN`).
    pub namespaces: u32,
    /// A volatile write cache is present: Flush is needed for durability.
    pub volatile_cache: bool,
}

/// Parses the 4096-byte Identify Controller data.
pub fn identify_ctrl(b: &[u8]) -> Result<Ctrl, Error> {
    if b.len() < PAGE {
        return Err(Error::Invalid);
    }
    let (sqes, cqes) = (b[512], b[513]);
    // Required (low nibble) and maximum (high nibble) entry sizes as powers of two.
    if sqes & 15 > 6 || sqes >> 4 < 6 || cqes & 15 > 4 || cqes >> 4 < 4 {
        return Err(Error::Unsupported);
    }
    let namespaces = le32(b, 516);
    if namespaces == 0 {
        return Err(Error::Invalid);
    }
    // MDTS is a power of two in pages, 0 meaning no limit.
    let max_transfer = match b[77] {
        0 => MAX_TRANSFER,
        mdts => (PAGE << mdts.min(MAX_MDTS)).min(MAX_TRANSFER),
    };
    Ok(Ctrl {
        serial: ascii(&b[4..24]),
        model: ascii(&b[24..64]),
        firmware: ascii(&b[64..72]),
        max_transfer,
        namespaces,
        volatile_cache: b[525] & 1 != 0,
    })
}

/// What the driver uses of Identify Namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ns {
    /// `NSZE` in logical blocks.
    pub blocks: u64,
    /// Logical block size in bytes: 512 or 4096, as the block contract accepts.
    pub blk_size: usize,
}

/// Parses the 4096-byte Identify Namespace data.
pub fn identify_ns(b: &[u8]) -> Result<Ns, Error> {
    if b.len() < PAGE {
        return Err(Error::Invalid);
    }
    let blocks = le64(b, 0);
    let (nlbaf, flbas) = (b[25], b[26]);
    // FLBAS bits 3:0 form the format index. NLBAF is 0-based: only with more than 16
    // formats do bits 6:5 add its upper two bits; otherwise they are ignored.
    let high = if nlbaf >= 16 { (flbas >> 1) & 0x30 } else { 0 };
    let index = usize::from(flbas & 15 | high);
    if blocks == 0 || index > usize::from(nlbaf) {
        return Err(Error::Invalid);
    }
    let at = 128 + 4 * index;
    let (ms, lbads) = (le16(b, at), b[at + 2]);
    let blk_size = match lbads {
        9 => 512,
        12 => 4096,
        _ => return Err(Error::Unsupported),
    };
    // Per-block metadata is not supported.
    if ms != 0 {
        return Err(Error::Unsupported);
    }
    Ok(Ns { blocks, blk_size })
}

impl Ns {
    /// The namespace as the block layer sees it; requests go through [`blk::Dev::check`].
    pub fn dev(&self, read_only: bool) -> blk::Dev {
        blk::Dev {
            blk_size: self.blk_size,
            blocks: self.blocks,
            read_only,
        }
    }

    /// Blocks one command may move.
    pub fn max_blocks(&self, ctrl: &Ctrl) -> u32 {
        (ctrl.max_transfer / self.blk_size).clamp(1, 65536) as u32
    }
}

/// A request of `count` blocks from `lba` split into commands of at most `max` blocks.
/// The request has passed [`blk::Dev::check`]; one whose end overflows yields nothing.
pub fn chunks(lba: u64, count: u64, max: u32) -> impl Iterator<Item = (u64, u32)> {
    let max = u64::from(max.max(1));
    let count = if lba.checked_add(count).is_some() {
        count
    } else {
        0
    };
    (0..count.div_ceil(max)).map(move |i| {
        let off = i * max;
        (lba + off, (count - off).min(max) as u32)
    })
}

/// The data pointer of one command. `list` holds the PRP list the driver writes to
/// the page at `prp2` when it is not empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prp {
    pub prp1: u64,
    pub prp2: u64,
    pub list: Vec<u64>,
}

impl Prp {
    /// Every page the controller reaches through these PRPs: the first data page, then the
    /// second one or the list page and the pages it names. What a confined driver maps for
    /// the command's lifetime (#760).
    pub fn pages(&self) -> Vec<u64> {
        let page = |a: u64| a & !(PAGE as u64 - 1);
        let mut out = alloc::vec![page(self.prp1)];
        if self.prp2 != 0 {
            out.push(page(self.prp2));
        }
        out.extend(self.list.iter().map(|&a| page(a)));
        out
    }
}

/// The PRPs for `len` bytes at `addr` in a physically contiguous buffer (the driver's
/// bounce buffer), with a page at `list_at` for a PRP list. One list page is the limit:
/// a transfer that needs a chained list is refused.
pub fn prp(addr: u64, len: usize, list_at: u64) -> Result<Prp, Error> {
    let page = PAGE as u64;
    let len = len as u64;
    if len == 0
        || !addr.is_multiple_of(4)
        || !list_at.is_multiple_of(page)
        || addr.checked_add(len).is_none()
    {
        return Err(Error::Invalid);
    }
    let base = addr - addr % page;
    let first = page - addr % page;
    let mut p = Prp {
        prp1: addr,
        ..Prp::default()
    };
    if len <= first {
        return Ok(p);
    }
    let pages = (len - first).div_ceil(page);
    if pages == 1 {
        p.prp2 = base + page;
    } else if pages <= page / 8 {
        p.prp2 = list_at;
        p.list = (1..=pages).map(|i| base + i * page).collect();
    } else {
        return Err(Error::Invalid);
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn cap(mqes: u64, to: u64, dstrd: u64, css: u64, mps_min: u64, mps_max: u64) -> u64 {
        mqes | to << 24 | dstrd << 32 | css << 37 | mps_min << 48 | mps_max << 52
    }

    #[test]
    fn cap_fields() {
        let c = Cap::decode(cap(0x7FF, 0x0F, 0, 1, 0, 4)).unwrap();
        assert_eq!(c.max_entries, 0x800);
        assert_eq!(c.stride, 4);
        assert_eq!(c.ready_ms(), 7500);
        assert_eq!(c.entries(1024), Ok(64));
        assert_eq!(c.entries(16), Ok(16));
        assert_eq!(c.entries(1), Err(Error::Invalid));
        assert_eq!(c.doorbell(0, false, 0x2000), Ok(0x1000));
        assert_eq!(c.doorbell(1, true, 0x2000), Ok(0x100C));
        let c = Cap::decode(cap(1, 0, 3, 0x41, 0, 0)).unwrap();
        assert_eq!(c.entries(64), Ok(2));
        assert_eq!(c.ready_ms(), 500);
        assert_eq!(c.doorbell(1, true, 0x1064), Ok(0x1060));
        assert_eq!(c.doorbell(1, true, 0x1063), Err(Error::Invalid));
        assert_eq!(
            c.doorbell(u16::MAX, true, usize::MAX),
            Ok(0x1000 + 0x1FFFF * 32)
        );
        assert_eq!(
            Cap::decode(cap(1, 255, 15, 1, 0, 0)).unwrap().ready_ms(),
            READY_MAX_MS
        );
        assert_eq!(
            Cap::decode(cap(1, 255, 15, 1, 0, 0)).unwrap().stride,
            4 << 15
        );
    }

    #[test]
    fn cap_refused() {
        assert_eq!(Cap::decode(u64::MAX), Err(Error::Offline));
        assert_eq!(Cap::decode(cap(0, 1, 0, 1, 0, 0)), Err(Error::Invalid));
        assert_eq!(Cap::decode(cap(1, 1, 0, 1, 2, 1)), Err(Error::Invalid));
        assert_eq!(
            Cap::decode(cap(1, 1, 0, 0x80, 0, 0)),
            Err(Error::Unsupported)
        );
        assert_eq!(Cap::decode(cap(1, 1, 0, 1, 1, 4)), Err(Error::Unsupported));
    }

    #[test]
    fn registers() {
        assert_eq!(version(0x0001_0400), Ok((1, 4)));
        assert_eq!(version(0x0002_0000), Ok((2, 0)));
        assert_eq!(version(0x0000_0900), Err(Error::Unsupported));
        assert_eq!(version(u32::MAX), Err(Error::Offline));
        assert_eq!(ready(0), Ok(false));
        assert_eq!(ready(1), Ok(true));
        assert_eq!(ready(3), Err(Error::Fault));
        assert_eq!(ready(u32::MAX), Err(Error::Offline));
        assert_eq!(aqa(64, 64), Ok(0x003F_003F));
        assert_eq!(aqa(1, 64), Err(Error::Invalid));
        assert_eq!(aqa(64, 4097), Err(Error::Invalid));
        assert_eq!(CC_ENABLE, 0x0046_0001);
    }

    #[test]
    fn commands() {
        let p = prp(0x1_0000_2000, 8192, 0x5000).unwrap();
        let s = Sqe::rw(false, 7, 1, 0x1_2345_6789, 16, &p).unwrap();
        let b = s.encode();
        assert_eq!(&b[0..4], &[OP_READ, 0, 7, 0]);
        assert_eq!(&b[4..8], &[1, 0, 0, 0]);
        assert_eq!(&b[24..32], &0x1_0000_2000u64.to_le_bytes());
        assert_eq!(&b[32..40], &0x1_0000_3000u64.to_le_bytes());
        assert_eq!(&b[40..48], &[0x89, 0x67, 0x45, 0x23, 1, 0, 0, 0]);
        assert_eq!(&b[48..52], &[15, 0, 0, 0]);
        assert_eq!(s.cid(), 7);
        assert_eq!(Sqe::rw(true, 0, 1, 0, 1, &p).unwrap().0[0], 1);
        assert_eq!(Sqe::rw(true, 0, 1, 0, 0, &p), Err(Error::Invalid));
        assert_eq!(Sqe::rw(true, 0, 1, 0, 65537, &p), Err(Error::Invalid));
        assert_eq!(Sqe::rw(true, 0, 0, 0, 1, &p), Err(Error::Invalid));
        assert_eq!(Sqe::rw(true, 0, 1, 0, 65536, &p).unwrap().0[12], 0xFFFF);

        let f = Sqe::flush(3, 1);
        assert_eq!(f.0[0], 3 << 16);
        assert_eq!(f.0[1], 1);

        let i = Sqe::identify(1, 0, CNS_CONTROLLER, 0x8000).unwrap();
        assert_eq!((i.0[0], i.0[6], i.0[10]), (0x0001_0006, 0x8000, 1));
        assert_eq!(Sqe::identify(1, 0, 1, 0x8010), Err(Error::Invalid));

        let c = Sqe::create_cq(2, 1, 64, 0x9000).unwrap();
        assert_eq!(
            (c.0[0] & 0xFF, c.0[6], c.0[10], c.0[11]),
            (5, 0x9000, 0x003F_0001, 1)
        );
        let q = Sqe::create_sq(3, 1, 64, 1, 0xA000).unwrap();
        assert_eq!(
            (q.0[0] & 0xFF, q.0[10], q.0[11]),
            (1, 0x003F_0001, 0x0001_0001)
        );
        assert_eq!(Sqe::create_cq(2, 0, 64, 0x9000), Err(Error::Invalid));
        assert_eq!(Sqe::create_cq(2, 1, 1, 0x9000), Err(Error::Invalid));
        assert_eq!(Sqe::create_sq(2, 1, 64, 0, 0xA000), Err(Error::Invalid));
        assert_eq!(Sqe::create_sq(2, 1, 64, 1, 0xA008), Err(Error::Invalid));
    }

    #[test]
    fn command_waits() {
        let p = prp(0x10000, 512, 0x20000).unwrap();
        let flush = Sqe::flush(4, 1);
        assert_eq!(wait_ms(&flush, false), FLUSH_MS);
        // Admin opcode 0 is Delete I/O Submission Queue, not a flush.
        assert_eq!(wait_ms(&flush, true), COMMAND_MS);
        for write in [false, true] {
            assert_eq!(
                wait_ms(&Sqe::rw(write, 4, 1, 0, 1, &p).unwrap(), false),
                COMMAND_MS
            );
        }
        let id = Sqe::identify(1, 0, CNS_CONTROLLER, 0x8000).unwrap();
        assert_eq!(wait_ms(&id, true), COMMAND_MS);
        // The worst case before offline: 2 s for a read or write, 20 s for a flush, so
        // an AD15 step of 120 s survives a failing flush with room to report it.
        assert_eq!(
            WAITS * wait_ms(&Sqe::rw(true, 0, 1, 0, 1, &p).unwrap(), false),
            2000
        );
        assert_eq!(WAITS * wait_ms(&flush, false), 20_000);
    }

    fn cqe(
        cid: u16,
        sq_head: u16,
        sq_id: u16,
        phase: bool,
        sc: u8,
        sct: u8,
        dnr: bool,
    ) -> [u8; 16] {
        let mut b = [0; 16];
        b[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        b[8..12].copy_from_slice(&(u32::from(sq_head) | u32::from(sq_id) << 16).to_le_bytes());
        let dw3 = u32::from(cid)
            | u32::from(phase) << 16
            | u32::from(sc) << 17
            | u32::from(sct) << 25
            | u32::from(dnr) << 31;
        b[12..16].copy_from_slice(&dw3.to_le_bytes());
        b
    }

    #[test]
    fn completion_decode() {
        let c = Cqe::decode(&cqe(9, 5, 1, true, 0x80, 2, true)).unwrap();
        assert_eq!(
            (c.dw0, c.cid, c.sq_head, c.sq_id, c.phase),
            (0xDEAD_BEEF, 9, 5, 1, true)
        );
        assert_eq!(
            c.status,
            Status {
                sct: 2,
                sc: 0x80,
                dnr: true
            }
        );
        assert!(!c.status.ok());
        assert!(
            Cqe::decode(&cqe(0, 0, 0, false, 0, 0, false))
                .unwrap()
                .status
                .ok()
        );
        assert_eq!(Cqe::decode(&[0; 15]), Err(Error::Invalid));
        assert_eq!(
            Cqe::decode(&[0xFF; 16]).unwrap().status,
            Status {
                sct: 7,
                sc: 0xFF,
                dnr: true
            }
        );
    }

    #[test]
    fn ring_wraps_and_flips_phase() {
        let mut q = Queue::new(1, 4).unwrap();
        let mut phase = true;
        let mut sq_head = 0;
        for lap in 0..10u16 {
            let s = q.submit().unwrap();
            assert_eq!(s.slot, lap % 4);
            assert_eq!(s.tail, (lap + 1) % 4);
            assert_eq!(q.cq_slot(), lap % 4);
            // An entry left by the previous lap is not new.
            let stale = Cqe::decode(&cqe(s.cid, sq_head, 1, !phase, 0, 0, false)).unwrap();
            assert_eq!(q.complete(&stale), Ok(None));
            sq_head = s.tail;
            let done = Cqe::decode(&cqe(s.cid, sq_head, 1, phase, 0, 0, false)).unwrap();
            assert_eq!(q.complete(&done), Ok(Some((lap + 1) % 4)));
            if (lap + 1) % 4 == 0 {
                phase = !phase;
            }
            assert_eq!(q.outstanding(), 0);
        }
    }

    #[test]
    fn ring_bounds_outstanding() {
        let mut q = Queue::new(0, 4).unwrap();
        let a = q.submit().unwrap();
        let b = q.submit().unwrap();
        let c = q.submit().unwrap();
        assert_eq!((a.cid, b.cid, c.cid), (0, 1, 2));
        assert_eq!(q.submit(), Err(Error::Full));
        // The controller fetched all three and finishes the second first.
        let done = Cqe::decode(&cqe(1, 3, 0, true, 0, 0, false)).unwrap();
        assert_eq!(q.complete(&done), Ok(Some(1)));
        // Its identifier is free again; the others still are not.
        let d = q.submit().unwrap();
        assert_eq!((d.cid, d.slot), (1, 3));
        assert_eq!(q.submit(), Err(Error::Full));
    }

    #[test]
    fn ring_completes_only_fetched_commands() {
        let c =
            |cid, sq_head, phase| Cqe::decode(&cqe(cid, sq_head, 1, phase, 0, 0, false)).unwrap();
        let mut q = Queue::new(1, 4).unwrap();
        for _ in 0..3 {
            q.submit().unwrap();
        }
        let before = q;
        // Nothing fetched yet, then only the first command.
        assert_eq!(q.complete(&c(0, 0, true)), Err(Error::Protocol));
        assert_eq!(q.complete(&c(1, 1, true)), Err(Error::Protocol));
        assert_eq!(q, before);
        assert_eq!(q.submit(), Err(Error::Full));
        assert_eq!(q.complete(&c(0, 1, true)), Ok(Some(1)));
        // Out of order once fetched: the third before the second.
        assert_eq!(q.complete(&c(2, 3, true)), Ok(Some(2)));
        // A head behind the last one reported is refused.
        assert_eq!(q.complete(&c(1, 2, true)), Err(Error::Protocol));
        assert_eq!(q.complete(&c(1, 3, true)), Ok(Some(3)));
        assert_eq!(q.outstanding(), 0);
        // Identifier 0 is reused at slot 3; its completion must report the wrapped head.
        let s = q.submit().unwrap();
        assert_eq!((s.cid, s.slot, s.tail), (0, 3, 0));
        let before = q;
        assert_eq!(q.complete(&c(0, 3, true)), Err(Error::Protocol));
        assert_eq!(q, before);
        assert_eq!(q.complete(&c(0, 0, true)), Ok(Some(0)));
        // The phase flipped with the completion ring's wrap.
        let s = q.submit().unwrap();
        assert_eq!(q.complete(&c(s.cid, 1, true)), Ok(None));
        assert_eq!(q.complete(&c(s.cid, 1, false)), Ok(Some(1)));
    }

    #[test]
    fn ring_refuses_bad_completions() {
        let mut q = Queue::new(1, 8).unwrap();
        q.submit().unwrap();
        q.submit().unwrap();
        let before = q;
        for bad in [
            cqe(0, 1, 2, true, 0, 0, false),  // other queue
            cqe(5, 1, 1, true, 0, 0, false),  // identifier not outstanding
            cqe(40, 1, 1, true, 0, 0, false), // identifier beyond the queue
            cqe(0, 3, 1, true, 0, 0, false),  // head past the tail
            cqe(0, 8, 1, true, 0, 0, false),  // head beyond the queue
        ] {
            let e = Cqe::decode(&bad).unwrap();
            assert_eq!(q.complete(&e), Err(Error::Protocol));
            assert_eq!(q, before);
        }
        let ok = Cqe::decode(&cqe(0, 2, 1, true, 0, 0, false)).unwrap();
        assert_eq!(q.complete(&ok), Ok(Some(1)));
        // A second completion of the same command is refused.
        assert_eq!(q.complete(&ok), Err(Error::Protocol));
        assert_eq!(Queue::new(1, 1), Err(Error::Invalid));
        assert_eq!(Queue::new(1, 65), Err(Error::Invalid));
    }

    fn ctrl_page() -> Vec<u8> {
        let mut b = vec![0; PAGE];
        b[4..24].copy_from_slice(b"p7blk0              ");
        b[24..33].copy_from_slice(b"QEMU NVMe");
        b[33..64].fill(b' ');
        b[64..72].copy_from_slice(b"1.0\x01    ");
        b[77] = 7;
        b[512] = 0x66;
        b[513] = 0x44;
        b[516] = 1;
        b[525] = 1;
        b
    }

    #[test]
    fn identify_controller() {
        let c = identify_ctrl(&ctrl_page()).unwrap();
        assert_eq!(c.serial, "p7blk0");
        assert_eq!(c.model, "QEMU NVMe");
        assert_eq!(c.firmware, "1.0?");
        assert_eq!(c.max_transfer, MAX_TRANSFER);
        assert_eq!((c.namespaces, c.volatile_cache), (1, true));
        let mut b = ctrl_page();
        // VWC bit 0 clear: no volatile cache; the upper VWC bits do not count.
        b[525] = 0b110;
        assert!(!identify_ctrl(&b).unwrap().volatile_cache);
        b[77] = 2;
        assert_eq!(identify_ctrl(&b).unwrap().max_transfer, 16384);
        for mdts in [0, 63, 64, 255] {
            b[77] = mdts;
            assert_eq!(identify_ctrl(&b).unwrap().max_transfer, MAX_TRANSFER);
        }
        assert_eq!(identify_ctrl(&b[..PAGE - 1]), Err(Error::Invalid));
        for (at, v, e) in [
            (516, 0, Error::Invalid),
            (512, 0x77, Error::Unsupported),
            (512, 0x55, Error::Unsupported),
            (513, 0x55, Error::Unsupported),
            (513, 0x33, Error::Unsupported),
        ] {
            let mut b = ctrl_page();
            b[at] = v;
            assert_eq!(identify_ctrl(&b), Err(e));
        }
        assert_eq!(identify_ctrl(&[0xFF; PAGE]), Err(Error::Unsupported));
    }

    fn ns_page(nsze: u64, nlbaf: u8, flbas: u8, formats: &[(u16, u8)]) -> Vec<u8> {
        let mut b = vec![0; PAGE];
        b[0..8].copy_from_slice(&nsze.to_le_bytes());
        b[25] = nlbaf;
        b[26] = flbas;
        for (i, &(ms, lbads)) in formats.iter().enumerate() {
            b[128 + 4 * i..130 + 4 * i].copy_from_slice(&ms.to_le_bytes());
            b[130 + 4 * i] = lbads;
        }
        b
    }

    #[test]
    fn identify_namespace() {
        let ns = identify_ns(&ns_page(0x10000, 1, 1, &[(0, 9), (0, 12)])).unwrap();
        assert_eq!(
            ns,
            Ns {
                blocks: 0x10000,
                blk_size: 4096
            }
        );
        assert_eq!(
            identify_ns(&ns_page(8, 0, 0, &[(0, 9)])).unwrap().blk_size,
            512
        );
        // Format 17 through the upper FLBAS bits.
        let mut f = [(0u16, 10u8); 18];
        f[17] = (0, 9);
        assert_eq!(
            identify_ns(&ns_page(8, 17, 0x21, &f)).unwrap().blk_size,
            512
        );
        assert_eq!(identify_ns(&ns_page(8, 16, 0x21, &f)), Err(Error::Invalid));
        // FLBAS bits 6:5 count only with more than 16 formats (NLBAF 16 and up).
        assert_eq!(
            identify_ns(&ns_page(8, 0, 0x20, &[(0, 9)]))
                .unwrap()
                .blk_size,
            512
        );
        f[0] = (0, 9);
        f[15] = (0, 12);
        f[16] = (0, 12);
        for (nlbaf, flbas, size) in [
            (15, 0x2F, 4096),
            (15, 0x60, 512),
            (16, 0x20, 4096),
            (16, 0, 512),
        ] {
            assert_eq!(
                identify_ns(&ns_page(8, nlbaf, flbas, &f)).unwrap().blk_size,
                size
            );
        }
        assert_eq!(
            identify_ns(&ns_page(0, 0, 0, &[(0, 9)])),
            Err(Error::Invalid)
        );
        assert_eq!(
            identify_ns(&ns_page(8, 0, 1, &[(0, 9), (0, 12)])),
            Err(Error::Invalid)
        );
        assert_eq!(
            identify_ns(&ns_page(8, 0, 0, &[(8, 9)])),
            Err(Error::Unsupported)
        );
        assert_eq!(
            identify_ns(&ns_page(8, 0, 0, &[(0, 10)])),
            Err(Error::Unsupported)
        );
        assert_eq!(
            identify_ns(&ns_page(8, 0, 0, &[(0, 255)])),
            Err(Error::Unsupported)
        );
        assert_eq!(identify_ns(&[0; 100]), Err(Error::Invalid));
        // The largest index the fields can name stays inside the page.
        assert_eq!(
            identify_ns(&ns_page(8, 255, 0xFF, &[])),
            Err(Error::Unsupported)
        );
    }

    #[test]
    fn namespace_against_block_contract() {
        let ns = Ns {
            blocks: 100,
            blk_size: 512,
        };
        let dev = ns.dev(false);
        assert_eq!(dev.check(96, 4, 2048, true), Ok(2048));
        assert_eq!(dev.check(97, 4, 2048, false), Err(blk::Error::OutOfRange));
        assert_eq!(
            dev.check(u64::MAX, 2, 1024, false),
            Err(blk::Error::OutOfRange)
        );
        assert_eq!(
            ns.dev(true).check(0, 1, 512, true),
            Err(blk::Error::ReadOnly)
        );
        let mut c = identify_ctrl(&ctrl_page()).unwrap();
        assert_eq!(MAX_TRANSFER, 128 * 1024);
        assert_eq!(ns.max_blocks(&c), 256);
        c.max_transfer = 4096;
        assert_eq!(
            Ns {
                blocks: 1,
                blk_size: 4096
            }
            .max_blocks(&c),
            1
        );
    }

    #[test]
    fn request_chunks() {
        let v: Vec<_> = chunks(10, 1100, 512).collect();
        assert_eq!(v, [(10, 512), (522, 512), (1034, 76)]);
        assert_eq!(chunks(0, 0, 512).count(), 0);
        assert_eq!(chunks(u64::MAX, 2, 512).count(), 0);
        assert_eq!(
            chunks(5, 3, 0).collect::<Vec<_>>(),
            [(5, 1), (6, 1), (7, 1)]
        );
        let total: u64 = chunks(0, 1_000_003, 65536).map(|(_, n)| u64::from(n)).sum();
        assert_eq!(total, 1_000_003);
    }

    /// A request larger than one command, split as the driver will: every chunk fits
    /// `MAX_TRANSFER` and one PRP list page, and the chunks cover every byte once, in order.
    #[test]
    fn chunked_request_covers_every_byte() {
        let c = identify_ctrl(&ctrl_page()).unwrap();
        for blk_size in [512usize, 4096] {
            let ns = Ns {
                blocks: 1 << 20,
                blk_size,
            };
            let max = ns.max_blocks(&c);
            assert_eq!(max as usize * blk_size, MAX_TRANSFER);
            // 1 MiB plus one block, starting at an odd LBA.
            let (lba, count) = (7u64, (1 << 20) as u64 / blk_size as u64 + 1);
            let len = ns
                .dev(false)
                .check(lba, count, count as usize * blk_size, false)
                .unwrap();
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            let mut out = vec![0u8; len];
            let (mut next, mut done) = (lba, 0usize);
            for (at, n) in chunks(lba, count, max) {
                assert_eq!(at, next);
                let bytes = n as usize * blk_size;
                assert!(n >= 1 && bytes <= MAX_TRANSFER);
                // The bounce buffer at 0x10000 with its PRP list page; each chunk fits.
                let p = prp(0x10000, bytes, 0x40000).unwrap();
                assert!(p.list.len() <= PAGE / 8);
                Sqe::rw(true, 0, 1, at, n, &p).unwrap();
                // Bounce copy as the driver does it: caller buffer -> bounce -> device.
                let bounce = &data[done..done + bytes];
                out[done..done + bytes].copy_from_slice(bounce);
                next += u64::from(n);
                done += bytes;
            }
            assert_eq!((next, done), (lba + count, len));
            assert_eq!(out, data);
        }
        // A controller limit below ours is honoured: MDTS 2 gives 16 KiB commands.
        let mut b = ctrl_page();
        b[77] = 2;
        let small = identify_ctrl(&b).unwrap();
        let ns = Ns {
            blocks: 1 << 20,
            blk_size: 512,
        };
        assert_eq!(chunks(0, 1100, ns.max_blocks(&small)).count(), 35);
        assert!(chunks(0, 1100, ns.max_blocks(&small)).all(|(_, n)| n <= 32));
    }

    #[test]
    fn prp_shapes() {
        // One page, aligned and with an offset that stays inside it.
        assert_eq!(
            prp(0x10000, 4096, 0x20000).unwrap(),
            Prp {
                prp1: 0x10000,
                prp2: 0,
                list: vec![]
            }
        );
        assert_eq!(prp(0x10200, 512, 0x20000).unwrap().prp2, 0);
        // Crossing into a second page.
        assert_eq!(
            prp(0x10200, 4096, 0x20000).unwrap(),
            Prp {
                prp1: 0x10200,
                prp2: 0x11000,
                list: vec![]
            }
        );
        assert_eq!(prp(0x10000, 8192, 0x20000).unwrap().prp2, 0x11000);
        // Three pages need a list.
        let p = prp(0x10000, 12288, 0x20000).unwrap();
        assert_eq!((p.prp1, p.prp2), (0x10000, 0x20000));
        assert_eq!(p.list, [0x11000, 0x12000]);
        let p = prp(0x10800, 8192, 0x20000).unwrap();
        assert_eq!(p.list, [0x11000, 0x12000]);
        // The largest transfer still fits one list page.
        let p = prp(0x10000, MAX_TRANSFER, 0x20000).unwrap();
        assert_eq!(p.list.len(), MAX_TRANSFER / PAGE - 1);
        assert_eq!(prp(0x10000, PAGE * 513, 0x20000).unwrap().list.len(), 512);
        assert_eq!(prp(0x10000, PAGE * 514, 0x20000), Err(Error::Invalid));
        assert_eq!(prp(0x10000, 0, 0x20000), Err(Error::Invalid));
        assert_eq!(prp(0x10002, 512, 0x20000), Err(Error::Invalid));
        assert_eq!(prp(0x10000, 12288, 0x20008), Err(Error::Invalid));
        assert_eq!(prp(u64::MAX - 3, 512, 0x20000), Err(Error::Invalid));
    }
}
