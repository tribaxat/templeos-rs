//! AD19 recoverable updates (docs/AD19-Update.md, decision I85): the slot header, the
//! boot-state record and the update manifest, with the slot digests through RustCrypto's
//! `sha2` (D21). Pure: the caller reads and writes the blocks.
//!
//! A slot is one 128 MiB raw partition holding a kernel and its RAM disk image behind a
//! header; the boot-state partition holds two copies of the record, and the valid copy with
//! the higher sequence number wins.
use crate::gpt::crc32;
use crate::journal::Io;
use crate::rbuild::{hex, unhex};
use alloc::format;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

pub const BLK: usize = 512;
/// System slot partitions, A16E0605-937C-4B20-B068-321C9FDB4BBC, in on-disk byte order.
pub const SLOT_TYPE: [u8; 16] = 0x0506_6ea1_7c93_204b_b068_321c_9fdb_4bbcu128.to_be_bytes();
/// The boot-state partition, 796DED8A-B292-4525-B162-04BE53B61E77.
pub const STATE_TYPE: [u8; 16] = 0x8aed_6d79_92b2_2545_b162_04be_53b6_1e77u128.to_be_bytes();

/// A slot's blocks, and where each part starts inside it.
pub const SLOT_BLKS: u64 = 128 << 11;
pub const MANIFEST_AT: u64 = 8;
pub const SIG_AT: u64 = 16;
pub const KERNEL_AT: u64 = 2048;
pub const IMAGE_AT: u64 = 32768;
pub const MANIFEST_MAX: usize = 4096;
pub const SIG_MAX: usize = 72;
/// 15 MiB and 112 MiB.
pub const KERNEL_MAX: u64 = (IMAGE_AT - KERNEL_AT) * BLK as u64;
pub const IMAGE_MAX: u64 = (SLOT_BLKS - IMAGE_AT) * BLK as u64;
/// The boot-state partition's blocks, and where the two record copies are.
pub const STATE_BLKS: u64 = 2048;
pub const COPY_AT: [u64; 2] = [0, 8];
/// The system-call table version a candidate must be built for (`crate::sys::VERSION`).
pub const ABI: u32 = crate::sys::VERSION;

const SLOT_MAGIC: &[u8; 8] = b"TOSSLOT1";
const RECORD_MAGIC: &[u8; 8] = b"TOSBOOT1";
/// "None" in the record's trial and failed-slot fields.
pub const NONE: u8 = 0xFF;

pub fn sha256(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

fn u32at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64at(b: &[u8], at: usize) -> u64 {
    let mut v = [0; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

fn sha_at(b: &[u8], at: usize) -> [u8; 32] {
    let mut v = [0; 32];
    v.copy_from_slice(&b[at..at + 32]);
    v
}

/// The CRC-32 of bytes 0 to 507, which both formats keep at 508.
fn sealed(b: &[u8; BLK]) -> bool {
    crc32(&[&b[..508]]) == u32at(b, 508)
}

fn seal(b: &mut [u8; BLK]) {
    let c = crc32(&[&b[..508]]);
    put(b, 508, &c.to_le_bytes());
}

/// A slot's header block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Random and never zero: a new one for every write of the slot.
    pub stamp: u64,
    pub manifest_len: u32,
    pub sig_len: u32,
    pub kernel_len: u64,
    pub image_len: u64,
    pub manifest_sha: [u8; 32],
    pub kernel_sha: [u8; 32],
    pub image_sha: [u8; 32],
}

impl Header {
    pub fn encode(&self) -> [u8; BLK] {
        let mut b = [0; BLK];
        put(&mut b, 0, SLOT_MAGIC);
        put(&mut b, 8, &1u32.to_le_bytes());
        put(&mut b, 16, &self.stamp.to_le_bytes());
        put(&mut b, 24, &self.manifest_len.to_le_bytes());
        put(&mut b, 28, &self.sig_len.to_le_bytes());
        put(&mut b, 32, &self.kernel_len.to_le_bytes());
        put(&mut b, 40, &self.image_len.to_le_bytes());
        put(&mut b, 48, &self.manifest_sha);
        put(&mut b, 80, &self.kernel_sha);
        put(&mut b, 112, &self.image_sha);
        seal(&mut b);
        b
    }

    /// The header if the block holds a well-formed one: magic, version, CRC, zero fields,
    /// a stamp and every length within its region. The digests are checked by `verify`.
    pub fn decode(b: &[u8; BLK]) -> Option<Header> {
        let h = Header {
            stamp: u64at(b, 16),
            manifest_len: u32at(b, 24),
            sig_len: u32at(b, 28),
            kernel_len: u64at(b, 32),
            image_len: u64at(b, 40),
            manifest_sha: sha_at(b, 48),
            kernel_sha: sha_at(b, 80),
            image_sha: sha_at(b, 112),
        };
        let ok = &b[..8] == SLOT_MAGIC
            && u32at(b, 8) == 1
            && u32at(b, 12) == 0
            && b[144..508].iter().all(|&x| x == 0)
            && sealed(b)
            && h.stamp != 0
            && (1..=MANIFEST_MAX).contains(&(h.manifest_len as usize))
            && h.sig_len as usize <= SIG_MAX
            && (1..=KERNEL_MAX).contains(&h.kernel_len)
            && (1..=IMAGE_MAX).contains(&h.image_len);
        ok.then_some(h)
    }
}

/// The contents of a slot to write: its parts and the header that describes them.
pub struct Slot<'a> {
    parts: [&'a [u8]; 4],
    pub header: Header,
}

impl<'a> Slot<'a> {
    /// `None` when a part does not fit its region or the manifest is empty.
    pub fn new(
        manifest: &'a [u8],
        sig: &'a [u8],
        kernel: &'a [u8],
        image: &'a [u8],
        stamp: u64,
    ) -> Option<Slot<'a>> {
        let header = Header {
            stamp,
            manifest_len: u32::try_from(manifest.len()).ok()?,
            sig_len: u32::try_from(sig.len()).ok()?,
            kernel_len: kernel.len() as u64,
            image_len: image.len() as u64,
            manifest_sha: sha256(manifest),
            kernel_sha: sha256(kernel),
            image_sha: sha256(image),
        };
        Header::decode(&header.encode())?;
        Some(Slot {
            parts: [manifest, sig, kernel, image],
            header,
        })
    }

    /// One past the last block that holds data; blocks from there on are not written.
    pub fn used(&self) -> u64 {
        IMAGE_AT + (self.parts[3].len() as u64).div_ceil(BLK as u64)
    }

    /// Block `i` (at least 1) of the slot's body into `out`, a whole block: the parts at
    /// their offsets, zero elsewhere. Block 0, the header, is `header.encode()`.
    pub fn block(&self, i: u64, out: &mut [u8]) {
        out.fill(0);
        for (k, at) in [MANIFEST_AT, SIG_AT, KERNEL_AT, IMAGE_AT]
            .into_iter()
            .enumerate()
        {
            let p = self.parts[k];
            if let Some(o) = i
                .checked_sub(at)
                .and_then(|o| usize::try_from(o).ok()?.checked_mul(BLK))
                && o < p.len()
            {
                let n = (p.len() - o).min(BLK);
                out[..n].copy_from_slice(&p[o..o + n]);
            }
        }
    }
}

/// Reads and checks a whole slot through `read(block, buf)`, whose blocks are counted from
/// the slot's first: the header must decode and the three digests must match the bytes
/// read. Returns the header. Nothing is cached.
pub fn verify(mut read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<Header, &'static str> {
    let mut b = [0; BLK];
    if !read(0, &mut b) {
        return Err("the slot header cannot be read");
    }
    let h = Header::decode(&b).ok_or("the slot has no valid header")?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(128 * BLK).map_err(|_| "no memory")?;
    buf.resize(128 * BLK, 0);
    for (at, len, want, what) in [
        (
            MANIFEST_AT,
            u64::from(h.manifest_len),
            h.manifest_sha,
            "manifest",
        ),
        (KERNEL_AT, h.kernel_len, h.kernel_sha, "kernel"),
        (IMAGE_AT, h.image_len, h.image_sha, "image"),
    ] {
        let mut s = Sha256::new();
        let mut done = 0;
        while done < len {
            let n = (len - done).min(buf.len() as u64);
            let blks = (n as usize).div_ceil(BLK);
            if !read(at + done / BLK as u64, &mut buf[..blks * BLK]) {
                return Err("the slot cannot be read");
            }
            s.update(&buf[..n as usize]);
            done += n;
        }
        if <[u8; 32]>::from(s.finalize()) != want {
            return Err(match what {
                "manifest" => "the manifest digest differs",
                "kernel" => "the kernel digest differs",
                _ => "the image digest differs",
            });
        }
    }
    Ok(h)
}

/// The boot-state record. Slots are 0 for A and 1 for B; `NONE` marks no trial or no failed
/// slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    pub seq: u64,
    pub active: u8,
    pub trial: u8,
    pub tries: u8,
    /// Bit 0 for A, bit 1 for B.
    pub confirmed: u8,
    pub failed: u8,
    /// 0 none, 1 the trial did not verify, 2 its tries were used up.
    pub reason: u8,
    pub stamps: [u64; 2],
    pub failed_stamp: u64,
}

impl Record {
    /// What the installer writes: slot A active and confirmed with its stamp, no trial.
    pub fn installed(stamp_a: u64) -> Record {
        Record {
            seq: 1,
            active: 0,
            trial: NONE,
            tries: 0,
            confirmed: 1,
            failed: NONE,
            reason: 0,
            stamps: [stamp_a, 0],
            failed_stamp: 0,
        }
    }

    pub fn encode(&self) -> [u8; BLK] {
        let mut b = [0; BLK];
        put(&mut b, 0, RECORD_MAGIC);
        put(&mut b, 8, &self.seq.to_le_bytes());
        put(
            &mut b,
            16,
            &[
                self.active,
                self.trial,
                self.tries,
                self.confirmed,
                self.failed,
                self.reason,
            ],
        );
        put(&mut b, 24, &self.stamps[0].to_le_bytes());
        put(&mut b, 32, &self.stamps[1].to_le_bytes());
        put(&mut b, 40, &self.failed_stamp.to_le_bytes());
        seal(&mut b);
        b
    }

    /// The record if the copy is valid: magic, CRC, zero padding, fields in range and the
    /// rules of the format (the trial is never the active slot and has tries only while it
    /// exists, the active slot is confirmed, a failed slot comes with its reason).
    pub fn decode(b: &[u8; BLK]) -> Option<Record> {
        let r = Record {
            seq: u64at(b, 8),
            active: b[16],
            trial: b[17],
            tries: b[18],
            confirmed: b[19],
            failed: b[20],
            reason: b[21],
            stamps: [u64at(b, 24), u64at(b, 32)],
            failed_stamp: u64at(b, 40),
        };
        let slot_or_none = |s: u8| s <= 1 || s == NONE;
        let ok = &b[..8] == RECORD_MAGIC
            && sealed(b)
            && b[22..24] == [0, 0]
            && b[48..508].iter().all(|&x| x == 0)
            && r.seq >= 1
            && r.active <= 1
            && slot_or_none(r.trial)
            && r.trial != r.active
            && r.tries <= 2
            && (r.trial != NONE || r.tries == 0)
            && r.confirmed <= 3
            && r.confirmed & (1 << r.active) != 0
            && slot_or_none(r.failed)
            && r.reason <= 2
            && (r.failed == NONE) == (r.reason == 0);
        ok.then_some(r)
    }
}

/// What the two copies say, and where the next record goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// The winning copy and its record: the valid copy with the higher sequence number, copy
    /// 0 on a tie; `None` when neither copy is valid.
    pub winner: Option<(usize, Record)>,
    /// The copy the next record is written over: never the winner.
    pub next_copy: usize,
    /// `None` once a copy holds `u64::MAX`: the record is terminal and is never written again.
    pub next_seq: Option<u64>,
}

pub fn state(copies: [&[u8; BLK]; 2]) -> State {
    let recs = copies.map(Record::decode);
    let winner = match recs {
        [Some(a), Some(b)] if b.seq > a.seq => Some((1, b)),
        [Some(a), _] => Some((0, a)),
        [None, Some(b)] => Some((1, b)),
        [None, None] => None,
    };
    match winner {
        Some((c, r)) => State {
            winner,
            next_copy: 1 - c,
            next_seq: r.seq.checked_add(1),
        },
        None => {
            // Above every copy whose CRC holds, so an older torn copy never wins later.
            let seq = copies
                .iter()
                .filter(|b| sealed(b))
                .map(|b| u64at(*b, 8))
                .max()
                .unwrap_or(0);
            State {
                winner,
                next_copy: 0,
                next_seq: seq.checked_add(1),
            }
        }
    }
}

/// The first block of slot A and of slot B.
pub const SLOTS: [u64; 2] = [crate::install::SLOT_A, crate::install::SLOT_B];

/// Whether a write of `n` bytes at block `lba` is whole blocks inside the `blks` blocks at
/// `start`: the write fence of the selector (the boot-state partition) and of the kernel (that
/// and the target slot), a second layer behind D16's checks (#340).
pub fn within(lba: u64, n: usize, start: u64, blks: u64) -> bool {
    n.is_multiple_of(BLK)
        && lba >= start
        && lba
            .checked_add((n / BLK) as u64)
            .is_some_and(|e| e <= start + blks)
}

/// Writes slot `s` at block `start` through a [`Stage`], as the staging call does: the
/// manifest must parse and name the kernel and the image.
pub fn write_slot<E>(
    start: u64,
    s: &Slot,
    mut io: impl FnMut(Io) -> Result<(), E>,
) -> Result<(), &'static str> {
    let [manifest, sig, kernel, image] = s.parts;
    let mut st = Stage::new(start, manifest, sig).map_err(|e| e.1)?;
    st.begin(&mut io).map_err(|e| e.1)?;
    for d in kernel.chunks(DATA_MAX).chain(image.chunks(DATA_MAX)) {
        st.data(d, &mut io).map_err(|e| e.1)?;
    }
    st.body(&mut io).map_err(|e| e.1)?;
    match st.seal(s.header.stamp, &mut io).map_err(|e| e.1)? {
        h if h == s.header => Ok(()),
        _ => Err("the slot differs from its description"),
    }
}

/// A refusal of the staging or activation calls: the `crate::sys` error and why.
pub type Refused = (i64, &'static str);
/// Bytes of one `DATA` request at most, and of one write request of a slot.
pub const DATA_MAX: usize = 64 << 10;
/// `update_stage` (call 37) operations.
pub const BEGIN: u64 = 0;
pub const DATA: u64 = 1;
pub const END: u64 = 2;
pub const ABORT: u64 = 3;
/// `boot_slot` (call 38) operations.
pub const STATUS: u64 = 0;
pub const ACTIVATE: u64 = 1;
pub const CONFIRM: u64 = 2;

const DEVICE: Refused = (crate::sys::E_IO, "the device failed");

/// A slot write in the order of docs/AD19-Update.md "Write order", fed in pieces as the
/// staging call receives them: `begin` writes the header as zeros and flushes; `data` writes
/// the kernel bytes and then the image bytes as they pass, hashing them; `body` writes the
/// manifest and the signature, flushes, and reads the body back against the manifest's
/// digests; `seal` writes the header, flushes and verifies the whole slot once more. The blocks
/// between the parts are not written: verification reads only the parts.
pub struct Stage {
    start: u64,
    /// The header to write, its stamp set by `seal`.
    header: Header,
    manifest: Vec<u8>,
    sig: Vec<u8>,
    /// Kernel and image bytes received.
    done: u64,
    kernel: Sha256,
    image: Sha256,
    /// Received bytes of the current part from its last block boundary on, not yet written.
    pend: Vec<u8>,
}

impl Stage {
    /// A staging of slot `start` for `manifest` and `sig`, nothing written: `E_LIMIT` for a
    /// manifest, signature or part size over its region, `E_INVAL` for a manifest that does not
    /// parse (another `abi` included).
    pub fn new(start: u64, manifest: &[u8], sig: &[u8]) -> Result<Stage, Refused> {
        use crate::sys::{E_INVAL, E_LIMIT};
        if manifest.len() > MANIFEST_MAX || sig.len() > SIG_MAX {
            return Err((E_LIMIT, "the manifest or the signature is too long"));
        }
        let m =
            parse(manifest).map_err(|e| (if e == OUT_OF_REGION { E_LIMIT } else { E_INVAL }, e))?;
        let v = |b: &[u8]| {
            let mut v = Vec::new();
            v.try_reserve_exact(b.len())
                .map(|()| v.extend_from_slice(b))
                .map(|()| v)
        };
        let nomem = |_| (E_LIMIT, "no memory");
        let (manifest, sig) = (v(manifest).map_err(nomem)?, v(sig).map_err(nomem)?);
        let mut pend = Vec::new();
        pend.try_reserve_exact(DATA_MAX + BLK).map_err(nomem)?;
        Ok(Stage {
            start,
            header: Header {
                stamp: 0,
                manifest_len: manifest.len() as u32,
                sig_len: sig.len() as u32,
                kernel_len: m.kernel_len,
                image_len: m.image_len,
                manifest_sha: sha256(&manifest),
                kernel_sha: m.kernel_sha,
                image_sha: m.image_sha,
            },
            manifest,
            sig,
            done: 0,
            kernel: Sha256::new(),
            image: Sha256::new(),
            pend,
        })
    }

    /// Step 1: the header as zeros, flushed. From here the slot does not verify.
    pub fn begin<E>(&self, io: &mut impl FnMut(Io) -> Result<(), E>) -> Result<(), Refused> {
        io(Io::Write(self.start, &[0; BLK])).map_err(|_| DEVICE)?;
        io(Io::Flush).map_err(|_| DEVICE)
    }

    /// The next at most `DATA_MAX` bytes of the kernel followed by the image. `E_LIMIT` for a
    /// longer piece and `E_INVAL` for bytes past the manifest's sizes, both with nothing
    /// written; `E_IO` when a write fails.
    pub fn data<E>(
        &mut self,
        d: &[u8],
        io: &mut impl FnMut(Io) -> Result<(), E>,
    ) -> Result<(), Refused> {
        let (kl, il) = (self.header.kernel_len, self.header.image_len);
        if d.len() > DATA_MAX {
            return Err((crate::sys::E_LIMIT, "a piece is over 64 KiB"));
        }
        if self.done + d.len() as u64 > kl + il {
            return Err((crate::sys::E_INVAL, "more bytes than the manifest names"));
        }
        let mut d = d;
        while !d.is_empty() {
            let (at, off, len) = if self.done < kl {
                (KERNEL_AT, self.done, kl)
            } else {
                (IMAGE_AT, self.done - kl, il)
            };
            let n = (len - off).min(d.len() as u64) as usize;
            if at == KERNEL_AT {
                self.kernel.update(&d[..n]);
            } else {
                self.image.update(&d[..n]);
            }
            self.pend.extend_from_slice(&d[..n]);
            self.done += n as u64;
            let end = off + n as u64;
            // `pend` starts on a block boundary of the part; its last block is padded once
            // the part is complete.
            let first = self.start + at + (end - self.pend.len() as u64) / BLK as u64;
            if end == len {
                self.pend.resize(self.pend.len().next_multiple_of(BLK), 0);
            }
            let whole = self.pend.len() / BLK * BLK;
            for (k, c) in self.pend[..whole].chunks(DATA_MAX).enumerate() {
                let lba = first + (k * DATA_MAX / BLK) as u64;
                io(Io::Write(lba, c)).map_err(|_| DEVICE)?;
            }
            self.pend.drain(..whole);
            d = &d[n..];
        }
        Ok(())
    }

    /// Steps 2 and 3: `E_INVAL` when the byte count or a digest of what passed differs from
    /// the manifest's, with nothing more written; otherwise the manifest and the signature,
    /// a flush, and the body read back against the digests (`E_IO` when it differs).
    pub fn body<E>(&mut self, io: &mut impl FnMut(Io) -> Result<(), E>) -> Result<(), Refused> {
        let h = self.header;
        if self.done != h.kernel_len + h.image_len {
            return Err((
                crate::sys::E_INVAL,
                "the byte count differs from the manifest's",
            ));
        }
        let sha = |s: &Sha256| <[u8; 32]>::from(s.clone().finalize());
        if sha(&self.kernel) != h.kernel_sha || sha(&self.image) != h.image_sha {
            return Err((crate::sys::E_INVAL, "a digest differs from the manifest's"));
        }
        for (p, at) in [(&self.manifest, MANIFEST_AT), (&self.sig, SIG_AT)] {
            if !p.is_empty() {
                let mut b = [0; MANIFEST_MAX];
                let n = p.len().next_multiple_of(BLK);
                b[..p.len()].copy_from_slice(p);
                io(Io::Write(self.start + at, &b[..n])).map_err(|_| DEVICE)?;
            }
        }
        io(Io::Flush).map_err(|_| DEVICE)?;
        let head = Header { stamp: 1, ..h }.encode();
        let start = self.start;
        let read = verify(|l, b| {
            if l == 0 {
                b.copy_from_slice(&head);
                true
            } else {
                io(Io::Read(start + l, b)).is_ok()
            }
        });
        match read {
            Ok(_) => Ok(()),
            Err(e) => Err((crate::sys::E_IO, e)),
        }
    }

    /// Steps 4 and 5 after `body`: the header with `stamp` (nonzero), a flush, and the whole
    /// slot verified once more. Returns the header written.
    pub fn seal<E>(
        &self,
        stamp: u64,
        io: &mut impl FnMut(Io) -> Result<(), E>,
    ) -> Result<Header, Refused> {
        let h = Header {
            stamp,
            ..self.header
        };
        io(Io::Write(self.start, &h.encode())).map_err(|_| DEVICE)?;
        io(Io::Flush).map_err(|_| DEVICE)?;
        match verify(|l, b| io(Io::Read(self.start + l, b)).is_ok()) {
            Ok(r) if r == h => Ok(h),
            Ok(_) => Err((crate::sys::E_IO, "the header read back differs")),
            Err(e) => Err((crate::sys::E_IO, e)),
        }
    }
}

/// Whether `BEGIN` may stage the other slot: the record names no trial and names the running
/// slot `s` active, confirmed and vouched for at `stamp`, the stamp it booted with.
pub fn may_stage(w: &Record, s: u8, stamp: u64) -> bool {
    s < 2
        && w.trial == NONE
        && w.active == s
        && w.confirmed & (1 << s) != 0
        && w.stamps[usize::from(s)] == stamp
}

/// Whether the `len` bytes at `at` miss every non-empty span `(start, len)` of `own`: the
/// kernel's check that a handed-over image does not overlap its own memory (#340).
pub fn clear_of(own: &[(u64, u64)], at: u64, len: u64) -> bool {
    let end = at.saturating_add(len);
    !own.iter()
        .any(|&(s, n)| n > 0 && s < end && at < s.saturating_add(n))
}

/// The record that makes slot `s` the trial with two tries ("The two calls", `ACTIVATE`):
/// vouched for at `stamp`, the stamp just verified, and not confirmed.
pub fn activate(w: &Record, s: u8, stamp: u64) -> Record {
    let mut r = Record {
        trial: s,
        tries: 2,
        ..*w
    };
    r.stamps[usize::from(s)] = stamp;
    r.confirmed &= !(1 << s);
    r
}

/// Bytes of `boot_slot`'s `STATUS` block.
pub const STATUS_LEN: usize = 680;

/// What one slot looks like for `STATUS`: its header's stamp when the header is valid, and
/// its manifest's `version` when the manifest parses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotStatus {
    pub stamp: Option<u64>,
    pub version: [u8; 64],
    pub version_len: usize,
}

/// The `STATUS` block (docs/AD19-Update.md "38 boot_slot"): the winning record's block as on
/// disk (zeros when none), the booted slot, the trial flag, and per slot at 520 and 600 a valid
/// header flag, the version length, six zeros, the header's stamp and 64 bytes of version.
pub fn status(
    w: Option<&Record>,
    booted: u8,
    trial: bool,
    slots: &[SlotStatus; 2],
) -> [u8; STATUS_LEN] {
    let mut b = [0; STATUS_LEN];
    if let Some(w) = w {
        put(&mut b, 0, &w.encode());
    }
    b[512] = booted;
    b[513] = u8::from(trial);
    for (s, at) in slots.iter().zip([520, 600]) {
        b[at] = u8::from(s.stamp.is_some());
        b[at + 1] = s.version_len as u8;
        put(&mut b, at + 8, &s.stamp.unwrap_or(0).to_le_bytes());
        put(&mut b, at + 16, &s.version);
    }
    b
}

/// Slot `s` as Settings shows it (GUI29, call 56): `slot.a=<state>`, the manifest's version after
/// a space when it has one, and LF. `booted` is the running slot, on trial until the record
/// confirms it. Only the header is read, so no state says that the slot verifies.
pub fn slot_line(w: &Record, booted: u8, s: u8, slot: &SlotStatus) -> Vec<u8> {
    let i = usize::from(s & 1);
    let state = if s == booted {
        if w.trial == s { "trial" } else { "running" }
    } else if w.trial == s {
        // As `decide`: without a try or the vouched stamp the next boot rolls back.
        if w.tries > 0 && slot.stamp == Some(w.stamps[i]) {
            "pending"
        } else {
            "failed"
        }
    } else if w.confirmed & (1 << i) != 0 && slot.stamp == Some(w.stamps[i]) {
        "confirmed"
    } else if w.failed == s && slot.stamp.is_none_or(|x| x == w.failed_stamp) {
        "failed"
    } else if slot.stamp.is_some() {
        "staged"
    } else {
        "empty"
    };
    let mut line = format!("slot.{}={state}", ["a", "b"][i]).into_bytes();
    if slot.version_len > 0 {
        line.push(b' ');
        line.extend_from_slice(&slot.version[..slot.version_len]);
    }
    line.push(b'\n');
    line
}

/// Slot `at`'s status through `io`: the header block and the manifest region.
pub fn slot_status<E>(at: u64, io: &mut impl FnMut(Io) -> Result<(), E>) -> Option<SlotStatus> {
    let mut h = [0; BLK];
    io(Io::Read(at, &mut h)).ok()?;
    let mut s = SlotStatus {
        stamp: None,
        version: [0; 64],
        version_len: 0,
    };
    if let Some(h) = Header::decode(&h) {
        s.stamp = Some(h.stamp);
        let mut m = [0; MANIFEST_MAX];
        io(Io::Read(at + MANIFEST_AT, &mut m)).ok()?;
        if let Ok(p) = parse(&m[..h.manifest_len as usize]) {
            s.version_len = p.version.len();
            s.version[..s.version_len].copy_from_slice(p.version);
        }
    }
    Some(s)
}

/// Both record copies of a disk with the layout, through `io`; `None` when a read fails.
pub fn read_state<E>(io: &mut impl FnMut(Io) -> Result<(), E>) -> Option<State> {
    let mut c = [[0; BLK]; 2];
    for (b, at) in c.iter_mut().zip(COPY_AT) {
        io(Io::Read(crate::install::STATE_START + at, b)).ok()?;
    }
    Some(state([&c[0], &c[1]]))
}

/// Writes `r` with the next sequence number over the copy that is not the winner, then
/// flushes ("Writing"). False when the record is terminal or the device failed: the record is
/// then the old one or the new one, and the caller treats the change as not made.
pub fn write_record<E>(st: &State, r: &Record, io: &mut impl FnMut(Io) -> Result<(), E>) -> bool {
    let Some(seq) = st.next_seq else {
        return false;
    };
    let b = Record { seq, ..*r }.encode();
    let at = crate::install::STATE_START + COPY_AT[st.next_copy];
    io(Io::Write(at, &b)).is_ok() && io(Io::Flush).is_ok()
}

/// Makes `w` the winner again after the menu tried to write over it and the slot did not
/// start (#416, #421). A write that failed at its flush may still have landed, so the copies
/// are read rather than trusted: `Some(false)` when `w` still wins and nothing was written,
/// `Some(true)` when it was written back, `None` when that failed twice. A failed attempt is
/// retried once from a fresh read, because a write that landed without its flush moves the
/// copy the next record goes to; a write-back that landed so is flushed, not written again.
pub fn restore<E>(w: &Record, io: &mut impl FnMut(Io) -> Result<(), E>) -> Option<bool> {
    for _ in 0..2 {
        let Some(st) = read_state(io) else {
            continue;
        };
        if let Some((_, r)) = st.winner.filter(|(_, r)| Record { seq: w.seq, ..*r } == *w) {
            if r.seq == w.seq {
                return Some(false);
            }
            if io(Io::Flush).is_ok() {
                return Some(true);
            }
            continue;
        }
        if write_record(&st, w, io) {
            return Some(true);
        }
    }
    None
}

/// What the selector may do with the record this boot (docs/AD19-Update.md "Safety").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A `KERNEL_NVME=qemu` build on a disk that passed both checks.
    Write,
    /// A record write failed this boot: nothing is written again, and the rows that wanted a
    /// write act as if the record were unchanged.
    Failed,
    /// Any other build or disk: no write, no trial, no rollback.
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boot {
    pub slot: u8,
    pub trial: bool,
}

/// One step of the decision table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Write the record (the writer sets its sequence number) and flush; then boot, or with
    /// `None` decide again on the new record. A failed write decides again in `Mode::Failed`.
    Write(Record, Option<Boot>),
    Boot(Boot),
    /// Open the menu, with the reason.
    Menu(&'static str),
}

impl Record {
    /// Slot `s` active and the trial dropped: the menu's choice, and the fallback to the other
    /// confirmed slot.
    pub fn make_active(&self, s: u8) -> Record {
        Record {
            active: s,
            trial: NONE,
            tries: 0,
            ..*self
        }
    }
}

/// The decision table of docs/AD19-Update.md for the winning record `w`. `stamp(s)` is slot
/// `s`'s header stamp when the slot verifies; it is asked only for the slots a row needs.
pub fn decide(w: Option<&Record>, mode: Mode, mut stamp: impl FnMut(u8) -> Option<u64>) -> Act {
    let Some(w) = w else {
        let Some((s, x)) = (0..2).find_map(|s| stamp(s).map(|x| (s, x))) else {
            return Act::Menu("there is no boot-state record and no slot verifies");
        };
        let boot = Boot {
            slot: s,
            trial: false,
        };
        let mut stamps = [0; 2];
        stamps[usize::from(s)] = x;
        return match mode {
            Mode::ReadOnly => Act::Menu("there is no boot-state record"),
            Mode::Failed => Act::Boot(boot),
            Mode::Write => Act::Write(
                Record {
                    seq: 0,
                    active: s,
                    trial: NONE,
                    tries: 0,
                    confirmed: 1 << s,
                    failed: NONE,
                    reason: 0,
                    stamps,
                    failed_stamp: 0,
                },
                Some(boot),
            ),
        };
    };
    let mut vouched = |s: u8| stamp(s) == Some(w.stamps[usize::from(s)]);
    if mode == Mode::Write && w.trial != NONE {
        let t = w.trial;
        if w.tries > 0 && vouched(t) {
            let r = Record {
                tries: w.tries - 1,
                ..*w
            };
            return Act::Write(
                r,
                Some(Boot {
                    slot: t,
                    trial: true,
                }),
            );
        }
        let mut r = Record {
            trial: NONE,
            tries: 0,
            failed: t,
            reason: if w.tries > 0 { 1 } else { 2 },
            failed_stamp: w.stamps[usize::from(t)],
            ..*w
        };
        if w.tries == 0 {
            r.confirmed &= !(1 << t);
        }
        return Act::Write(r, None);
    }
    let (a, o) = (w.active, 1 - w.active);
    if vouched(a) {
        return Act::Boot(Boot {
            slot: a,
            trial: false,
        });
    }
    if w.confirmed & 1 << o != 0 && vouched(o) {
        let boot = Boot {
            slot: o,
            trial: false,
        };
        return match mode {
            Mode::Write => Act::Write(w.make_active(o), Some(boot)),
            Mode::Failed => Act::Boot(boot),
            Mode::ReadOnly => Act::Menu("the active slot cannot be booted"),
        };
    }
    Act::Menu("no slot can be booted")
}

/// What `select` decided, and each slot's verification where a row needed it.
#[derive(Debug)]
pub struct Selected {
    /// `Boot` or `Menu`, never `Write`.
    pub act: Act,
    pub slots: [Option<Result<Header, &'static str>>; 2],
}

/// The selector's decision on a disk with the layout, through `io` on the disk's blocks: it
/// reads both record copies, verifies the slots the table's rows ask for (each at most once),
/// and writes each record the table asks for over the losing copy, flushed, before it boots.
pub fn select<E>(mode: Mode, mut io: impl FnMut(Io) -> Result<(), E>) -> Selected {
    let mut slots = [None, None];
    let mut stamp = |io: &mut _, s: u8| {
        let at = SLOTS[usize::from(s)];
        slots[usize::from(s)]
            .get_or_insert_with(|| verify(|l, b| read_at(io, at + l, b)))
            .as_ref()
            .ok()
            .map(|h: &Header| h.stamp)
    };
    let mut act = Act::Menu("the boot-state record does not settle");
    // A row that writes without booting leaves a record no row writes again.
    for _ in 0..3 {
        let Some(st) = read_state(&mut io) else {
            act = Act::Menu("the boot-state record cannot be read");
            break;
        };
        let w = st.winner.map(|(_, r)| r);
        let m = if st.next_seq.is_none() {
            Mode::ReadOnly
        } else {
            mode
        };
        match decide(w.as_ref(), m, |s| stamp(&mut io, s)) {
            Act::Write(r, then) => {
                if !write_record(&st, &r, &mut io) {
                    act = decide(w.as_ref(), Mode::Failed, |s| stamp(&mut io, s));
                    break;
                }
                if let Some(b) = then {
                    act = Act::Boot(b);
                    break;
                }
            }
            a => {
                act = a;
                break;
            }
        }
    }
    Selected { act, slots }
}

fn read_at<E>(io: &mut impl FnMut(Io) -> Result<(), E>, lba: u64, b: &mut [u8]) -> bool {
    io(Io::Read(lba, b)).is_ok()
}

/// Whether a disk whose last block is `last` has exactly the layout of docs/AD19-Update.md:
/// both GPT copies valid and equal, and the six partitions at array indices 0 to 5 with their
/// types and blocks, the data partition ending where the disk's size puts it.
pub fn layout_ok(g: &crate::gpt::Gpt, last: u64) -> Result<(), &'static str> {
    if g.degraded {
        return Err("the GPT is degraded");
    }
    let blocks = last.checked_add(1).ok_or("the disk is too large")?;
    let l = crate::install::Layout::new(blocks).map_err(|_| "the disk does not fit the layout")?;
    if g.parts.len() != 6 {
        return Err("the disk does not have six partitions");
    }
    for (i, (p, (ty, start, end, _))) in g.parts.iter().zip(l.parts()).enumerate() {
        if (p.index as usize, p.type_guid, p.start, p.end) != (i, ty, start, end) {
            return Err("a partition differs from the layout");
        }
    }
    Ok(())
}

/// The record after the kernel confirms its trial ("Confirmation"): `None` unless `w` still
/// names `slot` as the trial with `stamp`. The slot becomes active and confirmed, the trial is
/// dropped, and the previous slot stays confirmed.
pub fn confirm(w: &Record, slot: u8, stamp: u64) -> Option<Record> {
    (slot <= 1 && w.trial == slot && w.stamps[usize::from(slot)] == stamp).then(|| Record {
        confirmed: w.confirmed | 1 << slot,
        ..w.make_active(slot)
    })
}

/// The hand-over table's GUID, 569448F7-E676-403A-A54D-E05DA42AB57C, in on-disk byte order.
pub const HANDOVER_GUID: [u8; 16] = 0xf748_9456_76e6_3a40_a54d_e05d_a42a_b57cu128.to_be_bytes();
pub const HANDOVER_LEN: usize = 144;
const HANDOVER_MAGIC: &[u8; 8] = b"TOSHAND1";
/// The longest profile text the hand-over carries, as `\PROFILE.TXT` (I54).
pub const PROFILE_MAX: usize = 64;

/// The record the selector hands the kernel as a UEFI configuration table ("Hand-over to the
/// kernel"): where the verified RAM disk image lies, the profile text, the booted slot, its
/// stamp, the sequence number of the record and the disk's GPT GUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handover {
    /// Confirmed live installer only. Both Try choices leave this clear.
    pub install: bool,
    pub trial: bool,
    /// The profile was forced from the menu.
    pub forced: bool,
    pub image: u64,
    pub image_len: u64,
    /// NONE on the live medium, which has no boot-state record.
    pub slot: u8,
    pub stamp: u64,
    pub seq: u64,
    pub profile: [u8; PROFILE_MAX],
    pub profile_len: usize,
    pub disk: [u8; 16],
}

impl Handover {
    pub fn encode(&self) -> [u8; HANDOVER_LEN] {
        let mut b = [0; HANDOVER_LEN];
        put(&mut b, 0, HANDOVER_MAGIC);
        put(&mut b, 8, &1u32.to_le_bytes());
        let flags =
            u32::from(self.trial) | u32::from(self.forced) << 1 | u32::from(self.install) << 2;
        put(&mut b, 12, &flags.to_le_bytes());
        put(&mut b, 16, &self.image.to_le_bytes());
        put(&mut b, 24, &self.image_len.to_le_bytes());
        b[32] = self.slot;
        put(&mut b, 40, &self.stamp.to_le_bytes());
        put(&mut b, 48, &self.seq.to_le_bytes());
        put(&mut b, 56, &(self.profile_len as u32).to_le_bytes());
        put(
            &mut b,
            64,
            &self.profile[..self.profile_len.min(PROFILE_MAX)],
        );
        put(&mut b, 128, &self.disk);
        b
    }

    /// The record if every field is in range: magic, version 1, known flags, an image of 1 to
    /// 112 MiB at a nonzero address that does not wrap, a slot with a stamp or a live choice, a
    /// profile of at most 64 bytes, and zero padding. Where the image lies in memory is the
    /// caller's check.
    pub fn decode(b: &[u8; HANDOVER_LEN]) -> Result<Handover, &'static str> {
        if &b[..8] != HANDOVER_MAGIC || u32at(b, 8) != 1 {
            return Err("the magic or the version is wrong");
        }
        let flags = u32at(b, 12);
        let (image, image_len) = (u64at(b, 16), u64at(b, 24));
        let profile_len = u32at(b, 56) as usize;
        let live = b[32] == NONE;
        if (!live && (flags & !3 != 0 || b[32] > 1))
            || b[33..40].iter().any(|&x| x != 0)
            || u32at(b, 60) != 0
        {
            return Err("a flag, the slot or padding is out of range");
        }
        if image == 0
            || !(1..=IMAGE_MAX).contains(&image_len)
            || image.checked_add(image_len).is_none()
        {
            return Err("the image's address or length is out of range");
        }
        if profile_len > PROFILE_MAX || b[64 + profile_len..128].iter().any(|&x| x != 0) {
            return Err("the profile text is over 64 bytes");
        }
        let stamp = u64at(b, 40);
        if live {
            if !matches!(flags, 0 | 4)
                || stamp != 0
                || u64at(b, 48) != 0
                || b[128..].iter().any(|&x| x != 0)
                // Install (flag 4) boots live Eve since #775, or Adam in a KERNEL_ADAM=dev selector.
                || !matches!(&b[64..64 + profile_len], b"compatibility" | b"modern")
            {
                return Err("invalid live choice");
            }
        } else if stamp == 0 {
            return Err("the slot's stamp is zero");
        }
        let mut profile = [0; PROFILE_MAX];
        profile.copy_from_slice(&b[64..128]);
        let mut disk = [0; 16];
        disk.copy_from_slice(&b[128..144]);
        Ok(Handover {
            install: flags == 4,
            trial: flags & 1 != 0,
            forced: flags & 2 != 0,
            image,
            image_len,
            slot: b[32],
            stamp,
            seq: u64at(b, 48),
            profile,
            profile_len,
            disk,
        })
    }
}

/// An update manifest: LF-terminated lines in a fixed order (docs/AD19-Update.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Manifest<'a> {
    /// 1 to 64 printable bytes.
    pub version: &'a [u8],
    pub kernel_len: u64,
    pub kernel_sha: [u8; 32],
    pub image_len: u64,
    pub image_sha: [u8; 32],
    /// The source revision; zeros for the slot the installer writes.
    pub source: [u8; 20],
}

impl Manifest<'_> {
    /// The manifest's bytes; `None` unless they parse: a version of 1 to 64 printable bytes
    /// and sizes within their regions.
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut v = Vec::new();
        v.extend_from_slice(b"templeos-update 1\nversion ");
        v.extend_from_slice(self.version);
        v.extend_from_slice(
            format!(
                "\nabi {ABI}\nkernel {} {}\nimage {} {}\nsource {}\n",
                self.kernel_len,
                hex(&self.kernel_sha),
                self.image_len,
                hex(&self.image_sha),
                hex(&self.source)
            )
            .as_bytes(),
        );
        parse(&v).is_ok().then_some(v)
    }
}

/// A decimal number without a sign or a leading zero.
fn number(s: &[u8]) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || (s[0] == b'0' && s.len() > 1) {
        return None;
    }
    s.iter().try_fold(0u64, |n, &c| {
        c.is_ascii_digit()
            .then(|| n.checked_mul(10)?.checked_add(u64::from(c - b'0')))?
    })
}

fn digest<const N: usize>(s: &[u8]) -> Option<[u8; N]> {
    if s.len() != 2 * N {
        return None;
    }
    unhex(s)?.try_into().ok()
}

const OUT_OF_REGION: &str = "a size is out of its region";

/// `<size> <sha256>` of a part whose size lies in `1..=max`.
fn part(v: &[u8], max: u64) -> Result<(u64, [u8; 32]), &'static str> {
    let (n, d) = v
        .iter()
        .position(|&c| c == b' ')
        .map(|i| (&v[..i], &v[i + 1..]))
        .ok_or("a part line is malformed")?;
    let n = number(n).ok_or("a size is malformed")?;
    if !(1..=max).contains(&n) {
        return Err(OUT_OF_REGION);
    }
    Ok((n, digest(d).ok_or("a digest is malformed")?))
}

/// Parses a manifest strictly: an unknown, missing, repeated or reordered line, a size out
/// of its region, an upper-case or short digest, another `abi`, a missing final LF or a
/// byte after the last line is refused.
pub fn parse(m: &[u8]) -> Result<Manifest<'_>, &'static str> {
    if m.len() > MANIFEST_MAX {
        return Err("the manifest is over 4096 bytes");
    }
    let body = m
        .strip_suffix(b"\n")
        .ok_or("the manifest does not end in LF")?;
    let lines: Vec<&[u8]> = body.split(|&c| c == b'\n').collect();
    let keys: [&[u8]; 6] = [
        b"templeos-update ",
        b"version ",
        b"abi ",
        b"kernel ",
        b"image ",
        b"source ",
    ];
    if lines.len() != keys.len() {
        return Err("the manifest has the wrong number of lines");
    }
    let mut v = [&[][..]; 6];
    for (i, (l, k)) in lines.iter().zip(keys).enumerate() {
        v[i] = l
            .strip_prefix(k)
            .ok_or("a line is unknown or out of order")?;
    }
    if v[0] != b"1" {
        return Err("the manifest format is not 1");
    }
    if !(1..=64).contains(&v[1].len()) || !v[1].iter().all(|c| (0x20..0x7F).contains(c)) {
        return Err("the version is malformed");
    }
    if number(v[2]) != Some(u64::from(ABI)) {
        return Err("the manifest is for another call table");
    }
    let (kernel_len, kernel_sha) = part(v[3], KERNEL_MAX)?;
    let (image_len, image_sha) = part(v[4], IMAGE_MAX)?;
    Ok(Manifest {
        version: v[1],
        kernel_len,
        kernel_sha,
        image_len,
        image_sha,
        source: digest(v[5]).ok_or("the source revision is malformed")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec;

    /// The fixed slot of `klib/tests/ref/Update.txt`, written there by
    /// `check_install.py fixture` with Python's hashlib and zlib.
    fn fixed() -> (Vec<u8>, Vec<u8>) {
        let kernel = (0..70_001u32).map(|i| (i * 7 + 3) as u8).collect();
        let image = (0..1_000_000u32).map(|i| (i >> 5) as u8).collect();
        (kernel, image)
    }

    fn reference(key: &str) -> String {
        let t = include_str!("../tests/ref/Update.txt");
        let l = t.lines().find(|l| l.starts_with(key)).expect("key");
        String::from(&l[key.len() + 1..])
    }

    fn installed(kernel: &[u8], image: &[u8]) -> Vec<u8> {
        crate::install::manifest(kernel, image).unwrap()
    }

    #[test]
    fn fixed_slot_matches_python() {
        let (kernel, image) = fixed();
        assert_eq!(hex(&sha256(&kernel)), reference("kernel_sha256"));
        assert_eq!(hex(&sha256(&image)), reference("image_sha256"));
        let m = installed(&kernel, &image);
        assert_eq!(
            String::from_utf8(m.clone()).unwrap(),
            reference("manifest").replace("\\n", "\n")
        );
        let s = Slot::new(&m, &[], &kernel, &image, 0x0123_4567_89AB_CDEF).unwrap();
        assert_eq!(hex(&s.header.encode()), reference("header"));
        let r = Record::installed(0x0123_4567_89AB_CDEF);
        assert_eq!(hex(&r.encode()), reference("record"));
    }

    #[test]
    fn slot_round_trip_and_verify() {
        let (kernel, image) = fixed();
        let m = installed(&kernel, &image);
        let s = Slot::new(&m, &[1; 70], &kernel, &image, 9).unwrap();
        let mut disk: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        disk.insert(0, s.header.encode().to_vec());
        for i in 1..s.used() {
            let mut b = vec![0; BLK];
            s.block(i, &mut b);
            disk.insert(i, b);
        }
        let read = |d: &BTreeMap<u64, Vec<u8>>, lba: u64, buf: &mut [u8]| {
            for (k, c) in buf.chunks_mut(BLK).enumerate() {
                match d.get(&(lba + k as u64)) {
                    Some(b) => c.copy_from_slice(b),
                    None => c.fill(0),
                }
            }
            lba + (buf.len() / BLK) as u64 <= SLOT_BLKS
        };
        assert_eq!(verify(|l, b| read(&disk, l, b)), Ok(s.header));
        assert_eq!(Header::decode(&s.header.encode()), Some(s.header));
        assert_eq!(disk[&SIG_AT][..71], [[1; 70].as_slice(), &[0]].concat());
        // One flipped byte in each part, and a zero header.
        for (at, err) in [
            (MANIFEST_AT, "the manifest digest differs"),
            (KERNEL_AT + 136, "the kernel digest differs"),
            (s.used() - 1, "the image digest differs"),
        ] {
            let mut d = disk.clone();
            d.get_mut(&at).unwrap()[0] ^= 1;
            assert_eq!(verify(|l, b| read(&d, l, b)), Err(err));
        }
        let mut d = disk.clone();
        d.insert(0, vec![0; BLK]);
        assert_eq!(
            verify(|l, b| read(&d, l, b)),
            Err("the slot has no valid header")
        );
        assert_eq!(verify(|_, _| false), Err("the slot header cannot be read"));
    }

    #[test]
    fn header_refusals() {
        let (kernel, image) = fixed();
        let m = installed(&kernel, &image);
        let good = Slot::new(&m, &[], &kernel, &image, 5).unwrap().header;
        let bad = |f: &dyn Fn(&mut Header)| {
            let mut h = good;
            f(&mut h);
            Header::decode(&h.encode())
        };
        assert_eq!(bad(&|_| ()), Some(good));
        assert_eq!(bad(&|h| h.stamp = 0), None);
        assert_eq!(bad(&|h| h.manifest_len = 0), None);
        assert_eq!(bad(&|h| h.manifest_len = 4097), None);
        assert_eq!(bad(&|h| h.sig_len = 73), None);
        assert_eq!(bad(&|h| h.kernel_len = 0), None);
        assert_eq!(bad(&|h| h.kernel_len = KERNEL_MAX + 1), None);
        assert_eq!(bad(&|h| h.image_len = IMAGE_MAX + 1), None);
        assert!(bad(&|h| h.image_len = IMAGE_MAX).is_some());
        let enc = good.encode();
        // The magic, the version, a zero field and the padding, each with its CRC
        // recomputed, and the CRC itself.
        for at in [0, 8, 12, 200, 507] {
            let mut b = enc;
            b[at] = b[at].wrapping_add(1);
            seal(&mut b);
            assert_eq!(Header::decode(&b), None, "byte {at}");
        }
        let mut b = enc;
        b[508] ^= 1;
        assert_eq!(Header::decode(&b), None);
        assert!(Slot::new(&m, &[], &[], &image, 5).is_none());
        assert!(Slot::new(&[], &[], &kernel, &image, 5).is_none());
        assert!(Slot::new(&m, &[0; 73], &kernel, &image, 5).is_none());
    }

    #[test]
    fn record_round_trip_and_rules() {
        let r = Record::installed(77);
        assert_eq!(Record::decode(&r.encode()), Some(r));
        let trial = Record {
            seq: 4,
            trial: 1,
            tries: 2,
            stamps: [77, 88],
            ..r
        };
        assert_eq!(Record::decode(&trial.encode()), Some(trial));
        let failed = Record {
            failed: 1,
            reason: 2,
            failed_stamp: 88,
            ..r
        };
        assert_eq!(Record::decode(&failed.encode()), Some(failed));
        for bad in [
            Record { seq: 0, ..r },
            Record { active: 2, ..r },
            Record { trial: 0, ..r },
            Record { trial: 2, ..r },
            Record { tries: 1, ..r },
            Record { tries: 3, ..trial },
            Record { confirmed: 2, ..r },
            Record {
                confirmed: 4 | 1,
                ..r
            },
            Record { failed: 1, ..r },
            Record { reason: 1, ..r },
            Record {
                failed: 2,
                reason: 1,
                ..r
            },
            Record {
                failed: 1,
                reason: 3,
                ..r
            },
        ] {
            assert_eq!(Record::decode(&bad.encode()), None, "{bad:?}");
        }
        // The magic and the padding with the CRC recomputed, and the CRC itself.
        for at in [0, 22, 48, 507] {
            let mut b = r.encode();
            b[at] ^= 1;
            seal(&mut b);
            assert_eq!(Record::decode(&b), None, "byte {at}");
        }
        let mut b = r.encode();
        b[508] ^= 1;
        assert_eq!(Record::decode(&b), None);
    }

    #[test]
    fn winner_and_next_write() {
        let zero = [0u8; BLK];
        let r = |seq| {
            Record {
                seq,
                ..Record::installed(5)
            }
            .encode()
        };
        let st = |a: &[u8; BLK], b: &[u8; BLK]| {
            let s = state([a, b]);
            (
                s.winner.map(|(c, r)| (c, r.seq)),
                s.next_copy,
                s.next_seq.unwrap_or(0),
            )
        };
        assert_eq!(st(&r(1), &zero), (Some((0, 1)), 1, 2));
        assert_eq!(st(&r(1), &r(2)), (Some((1, 2)), 0, 3));
        assert_eq!(st(&r(3), &r(2)), (Some((0, 3)), 1, 4));
        assert_eq!(st(&r(2), &r(2)), (Some((0, 2)), 1, 3));
        assert_eq!(st(&zero, &r(6)), (Some((1, 6)), 0, 7));
        assert_eq!(st(&zero, &zero), (None, 0, 1));
        // A torn copy loses whatever its number; with no valid copy the next number is above
        // every copy whose CRC holds, here one that breaks a rule.
        let mut torn = r(9);
        torn[100] = 1;
        assert_eq!(st(&r(1), &torn), (Some((0, 1)), 1, 2));
        let broken = Record {
            seq: 7,
            trial: 0,
            ..Record::installed(5)
        }
        .encode();
        assert_eq!(st(&broken, &torn), (None, 0, 8));
        assert_eq!(state([&r(u64::MAX), &zero]).next_seq, None);
    }

    /// A sparse disk whose writes stay volatile until a flush, as in `journal`'s tests: from
    /// request `crash_after` on every request fails, as a power cut there would; request
    /// `fail_at` alone fails, as a device error.
    #[derive(Clone, Default)]
    struct Disk {
        durable: BTreeMap<u64, [u8; BLK]>,
        volatile: Vec<(u64, Vec<u8>)>,
        reqs: usize,
        crash_after: Option<usize>,
        fail_at: Option<usize>,
    }

    impl Disk {
        fn peek(&self, lba: u64) -> [u8; BLK] {
            let mut b = *self.durable.get(&lba).unwrap_or(&[0; BLK]);
            for (at, w) in &self.volatile {
                if let Some(c) = lba
                    .checked_sub(*at)
                    .and_then(|k| w.chunks(BLK).nth(k as usize))
                {
                    b.copy_from_slice(c);
                }
            }
            b
        }

        fn apply(&mut self, lba: u64, w: &[u8]) {
            for (k, c) in w.chunks(BLK).enumerate() {
                let b = self.durable.entry(lba + k as u64).or_insert([0; BLK]);
                b[..c.len()].copy_from_slice(c);
            }
        }

        fn io(&mut self, r: Io) -> Result<(), ()> {
            if self.crash_after.is_some_and(|c| self.reqs >= c) {
                return Err(());
            }
            self.reqs += 1;
            if self.fail_at == Some(self.reqs - 1) {
                return Err(());
            }
            match r {
                Io::Read(lba, b) => {
                    for (k, c) in b.chunks_mut(BLK).enumerate() {
                        c.copy_from_slice(&self.peek(lba + k as u64));
                    }
                }
                Io::Write(lba, b) => self.volatile.push((lba, b.to_vec())),
                Io::Flush => {
                    for (lba, w) in core::mem::take(&mut self.volatile) {
                        self.apply(lba, &w);
                    }
                }
            }
            Ok(())
        }

        /// The disks a power cut can leave: every subset of the unflushed writes, and the last
        /// of a subset torn inside its first block, after it, and before its last.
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
                    let mut d = Disk {
                        durable: self.durable.clone(),
                        ..Disk::default()
                    };
                    for &i in &picked {
                        let (lba, w) = &self.volatile[i];
                        let k = match tear {
                            Some(t) if Some(&i) == picked.last() => t,
                            _ => w.len(),
                        };
                        d.apply(*lba, &w[..k]);
                    }
                    out.push(d);
                }
            }
            out
        }

        fn verify(&self, s: u8) -> Result<Header, &'static str> {
            verify(|l, b| {
                for (k, c) in b.chunks_mut(BLK).enumerate() {
                    c.copy_from_slice(&self.peek(SLOTS[usize::from(s)] + l + k as u64));
                }
                true
            })
        }

        fn state(&self) -> State {
            let at = |c: usize| self.peek(crate::install::STATE_START + COPY_AT[c]);
            state([&at(0), &at(1)])
        }

        fn winner(&self) -> Option<Record> {
            self.state().winner.map(|(_, r)| r)
        }

        /// What a cut may change: the winning record and the slot headers.
        fn snap(&self) -> (Option<Record>, [Option<Header>; 2]) {
            let h = |s: usize| Header::decode(&self.peek(SLOTS[s]));
            (self.winner(), [h(0), h(1)])
        }

        fn select(&mut self, mode: Mode) -> Act {
            self.select_full(mode).act
        }

        fn select_full(&mut self, mode: Mode) -> Selected {
            select(mode, |r| self.io(r))
        }

        fn record(&mut self, r: &Record) -> bool {
            let st = self.state();
            write_record(&st, r, &mut |q| self.io(q))
        }
    }

    const BOOT_A: Act = Act::Boot(Boot {
        slot: 0,
        trial: false,
    });
    const TRIAL_B: Act = Act::Boot(Boot {
        slot: 1,
        trial: true,
    });

    /// A small system for slot `s`: its manifest, kernel and image.
    fn system(tag: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let kernel: Vec<u8> = (0..1300u32).map(|i| i as u8 ^ tag).collect();
        let image: Vec<u8> = (0..1700u32).map(|i| (i >> 3) as u8 ^ tag).collect();
        (installed(&kernel, &image), kernel, image)
    }

    fn stage(d: &mut Disk, s: u8, stamp: u64) -> Result<(), &'static str> {
        let (m, k, i) = system(s + 1);
        let slot = Slot::new(&m, &[], &k, &i, stamp).unwrap();
        write_slot(SLOTS[usize::from(s)], &slot, |r| d.io(r))
    }

    /// What the kernel's confirmation writes: the trial active and confirmed.
    fn confirm(w: &Record) -> Record {
        let t = w.trial;
        super::confirm(w, t, w.stamps[usize::from(t)]).expect("a trial")
    }

    const A: u64 = 0xA0A0;
    const B: u64 = 0xB0B0;

    /// A disk as the installer leaves it: slot A, record copy 0, slot B and copy 1 blank.
    fn installed_disk() -> Disk {
        let mut d = Disk::default();
        stage(&mut d, 0, A).unwrap();
        d.apply(crate::install::STATE_START, &Record::installed(A).encode());
        d.reqs = 0;
        d
    }

    fn staged() -> Disk {
        let mut d = installed_disk();
        stage(&mut d, 1, B).unwrap();
        d
    }

    fn activated(tries: u8) -> Disk {
        let mut d = staged();
        let w = d.winner().unwrap();
        assert!(d.record(&Record {
            tries,
            ..activate(&w, 1, B)
        }));
        d.reqs = 0;
        d
    }

    fn flip(d: &mut Disk, lba: u64) {
        let mut b = d.peek(lba);
        b[0] ^= 1;
        d.apply(lba, &b);
    }

    /// The selector's next decision on a disk a cut left: it boots only a vouched slot, makes
    /// every write durable before it boots, and keeps slot `keep`, the last confirmed one,
    /// confirmed, vouched and verifying.
    fn next(mut d: Disk, keep: Option<u8>, what: &str) {
        let act = d.select(Mode::Write);
        assert!(
            d.volatile.is_empty(),
            "{what}: unflushed writes at the boot"
        );
        let w = d.winner();
        if let Act::Boot(b) = act {
            let w = w.unwrap_or_else(|| panic!("{what}: a boot without a record"));
            let h = d
                .verify(b.slot)
                .unwrap_or_else(|e| panic!("{what}: booted slot {}: {e}", b.slot));
            assert_eq!(
                h.stamp,
                w.stamps[usize::from(b.slot)],
                "{what}: not vouched"
            );
            assert_eq!(b.trial, w.trial == b.slot, "{what}: {w:?}");
        }
        if let Some(k) = keep {
            let w = w.unwrap_or_else(|| panic!("{what}: the record is lost"));
            let h = d.verify(k).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(w.confirmed & 1 << k != 0, "{what}: {w:?}");
            assert_eq!(w.stamps[usize::from(k)], h.stamp, "{what}");
        }
    }

    /// Runs `op` on `before` whole, then cut before each of its requests. Every disk a cut can
    /// leave holds the old state or the new one (the winning record and the slot headers), a
    /// slot header that decodes always describes a slot that verifies, and the selector's next
    /// decision on it passes `next`. Returns the number of disks checked.
    fn cuts(what: &str, before: &Disk, keep: Option<u8>, op: &dyn Fn(&mut Disk)) -> usize {
        let before = &Disk {
            reqs: 0,
            ..before.clone()
        };
        let mut whole = before.clone();
        op(&mut whole);
        assert!(
            whole.volatile.is_empty(),
            "{what}: unflushed writes at the end"
        );
        let (old, new) = (before.snap(), whole.snap());
        let mut n = 0;
        for k in 0..=whole.reqs {
            let mut d = before.clone();
            d.crash_after = Some(k);
            op(&mut d);
            for pre in d.after_crash() {
                n += 1;
                let at = format!("{what}, cut at {k}");
                let s = pre.snap();
                // A slot the operation rewrites may also be left without a header.
                let headerless = s.0 == old.0
                    && (0..2)
                        .all(|i| s.1[i] == old.1[i] || (s.1[i].is_none() && old.1[i] != new.1[i]));
                assert!(s == old || s == new || headerless, "{at}: {s:?}");
                if k == whole.reqs {
                    assert_eq!(s, new, "{at}");
                }
                // Only a slot the operation writes: a fixture may damage one on purpose.
                for (slot, h) in s.1.iter().enumerate() {
                    if h.is_some() && old.1[slot] != new.1[slot] {
                        assert!(pre.verify(slot as u8).is_ok(), "{at}: slot {slot}");
                    }
                }
                next(pre, keep, &at);
            }
        }
        n
    }

    #[test]
    fn crash_points() {
        let mut n = 0;
        n += cuts("stage B", &installed_disk(), Some(0), &|d| {
            let _ = stage(d, 1, B);
        });
        // #340: a restage rewrites an occupied slot; without the flush after the zero header
        // a cut can leave B's old header over a changed body.
        n += cuts("restage B", &staged(), Some(0), &|d| {
            let (m, k, i) = system(9);
            let slot = Slot::new(&m, &[], &k, &i, B + 1).unwrap();
            let _ = write_slot(SLOTS[1], &slot, |r| d.io(r));
        });
        n += cuts("activate B", &staged(), Some(0), &|d| {
            let w = d.winner().unwrap();
            d.record(&activate(&w, 1, B));
        });
        n += cuts("selector: trial", &activated(2), Some(0), &|d| {
            d.select(Mode::Write);
        });
        let mut running = activated(1);
        n += cuts("confirm B", &running, Some(0), &|d| {
            let w = d.winner().unwrap();
            d.record(&confirm(&w));
        });
        n += cuts("selector: tries used up", &activated(0), Some(0), &|d| {
            d.select(Mode::Write);
        });
        flip(&mut running, SLOTS[1] + KERNEL_AT);
        n += cuts("selector: trial does not verify", &running, Some(0), &|d| {
            d.select(Mode::Write);
        });
        let mut blank = installed_disk();
        blank.apply(crate::install::STATE_START, &[0; BLK]);
        n += cuts("selector: no record", &blank, None, &|d| {
            d.select(Mode::Write);
        });
        let mut b_active = activated(1);
        let w = b_active.winner().unwrap();
        assert!(b_active.record(&confirm(&w)));
        flip(&mut b_active, SLOTS[1] + IMAGE_AT);
        n += cuts("selector: back to A", &b_active, Some(0), &|d| {
            d.select(Mode::Write);
        });
        assert!(n > 100, "{n}");
    }

    /// Staging in pieces of odd sizes, across the kernel's end, gives the slot `write_slot`
    /// gives; every refusal writes nothing.
    #[test]
    fn staging_pieces_and_refusals() {
        use crate::sys::{E_INVAL, E_LIMIT};
        let (m, k, i) = system(3);
        let mut d = staged();
        let st = Stage::new(SLOTS[1], &m, &[7; 72]).unwrap();
        st.begin(&mut |r| d.io(r)).unwrap();
        assert_eq!(d.verify(1), Err("the slot has no valid header"));
        let mut st = st;
        let all = [&k[..], &i[..]].concat();
        let mut at = 0;
        for n in [1, 511, 513, 300, 2000].into_iter().cycle() {
            let n = n.min(all.len() - at);
            st.data(&all[at..at + n], &mut |r| d.io(r)).unwrap();
            at += n;
            if at == all.len() {
                break;
            }
        }
        let before = d.clone();
        let mut no_io = |_: Io| -> Result<(), ()> { panic!("a refusal wrote") };
        assert_eq!(
            st.data(&[0; DATA_MAX + 1], &mut no_io).unwrap_err().0,
            E_LIMIT
        );
        assert_eq!(st.data(&[0], &mut no_io).unwrap_err().0, E_INVAL);
        st.body(&mut |r| d.io(r)).unwrap();
        let h = st.seal(B + 5, &mut |r| d.io(r)).unwrap();
        assert_eq!(d.verify(1), Ok(h));
        assert_eq!(
            d.peek(SLOTS[1] + SIG_AT)[..73],
            [[7; 72].as_slice(), &[0]].concat()
        );
        assert_eq!((h.kernel_sha, h.image_sha), (sha256(&k), sha256(&i)));
        assert!(before.verify(1).is_err());
        // A short count, then one byte changed: `END` refuses and no header is written.
        for bad in [
            &all[..all.len() - 1],
            &[&all[..5], &[all[5] ^ 1], &all[6..]].concat()[..],
        ] {
            let mut d = staged();
            let mut st = Stage::new(SLOTS[1], &m, &[]).unwrap();
            st.begin(&mut |r| d.io(r)).unwrap();
            for c in bad.chunks(DATA_MAX) {
                st.data(c, &mut |r| d.io(r)).unwrap();
            }
            assert_eq!(st.body(&mut |r| d.io(r)).unwrap_err().0, E_INVAL);
            assert_eq!(d.verify(1), Err("the slot has no valid header"));
        }
        let text = String::from_utf8(m.clone()).unwrap();
        for (from, to, code) in [
            ("abi 1", "abi 2", E_INVAL),
            ("templeos-update 1", "templeos-update 2", E_INVAL),
            ("image 1700", "image 117440513", E_LIMIT),
        ] {
            let bad = text.replace(from, to);
            assert_eq!(
                Stage::new(SLOTS[1], bad.as_bytes(), &[]).err().map(|e| e.0),
                Some(code),
                "{to}"
            );
        }
        assert_eq!(
            Stage::new(SLOTS[1], &m, &[0; 73]).err().map(|e| e.0),
            Some(E_LIMIT)
        );
        assert_eq!(
            Stage::new(SLOTS[1], &[b'x'; 4097], &[]).err().map(|e| e.0),
            Some(E_LIMIT)
        );
        // `STATUS` of the staged disk.
        let s = [0, 1].map(|s| slot_status(SLOTS[s], &mut |r| d.io(r)).unwrap());
        assert_eq!((s[0].stamp, s[1].stamp), (Some(A), Some(B + 5)));
        assert_eq!(&s[1].version[..s[1].version_len], b"installed");
        let w = d.winner().unwrap();
        let b = status(Some(&w), 0, false, &s);
        assert_eq!(Record::decode(b[..BLK].try_into().unwrap()), Some(w));
        assert_eq!((b[512], b[513], b[600], b[601]), (0, 0, 1, 9));
        assert_eq!(u64at(&b, 608), B + 5);
        assert_eq!(&b[616..625], b"installed");
        assert!(status(None, 1, true, &s)[..BLK].iter().all(|&x| x == 0));
    }

    #[test]
    fn slot_lines() {
        let slot = |stamp: Option<u64>, v: &[u8]| {
            let mut s = SlotStatus {
                stamp,
                version: [0; 64],
                version_len: v.len(),
            };
            s.version[..v.len()].copy_from_slice(v);
            s
        };
        let line = |w: &Record, booted, s, x: &SlotStatus| {
            String::from_utf8(slot_line(w, booted, s, x)).unwrap()
        };
        let (none, b) = (slot(None, b""), slot(Some(7), b"v 2"));
        let w = Record::installed(5);
        assert_eq!(
            line(&w, 0, 0, &slot(Some(5), b"installed")),
            "slot.a=running installed\n"
        );
        assert_eq!(line(&w, 0, 1, &none), "slot.b=empty\n");
        assert_eq!(line(&w, 0, 1, &b), "slot.b=staged v 2\n");
        let t = activate(&w, 1, 7);
        assert_eq!(line(&t, 0, 1, &b), "slot.b=pending v 2\n");
        // Out of tries, rewritten or without a header, the trial will not start again.
        let spent = Record { tries: 0, ..t };
        assert_eq!(line(&spent, 0, 1, &b), "slot.b=failed v 2\n");
        assert_eq!(line(&t, 0, 1, &slot(Some(8), b"")), "slot.b=failed\n");
        assert_eq!(line(&t, 0, 1, &none), "slot.b=failed\n");
        assert_eq!(line(&spent, 1, 1, &b), "slot.b=trial v 2\n");
        assert_eq!(line(&t, 1, 1, &b), "slot.b=trial v 2\n");
        assert_eq!(line(&t, 1, 0, &slot(Some(5), b"")), "slot.a=confirmed\n");
        // Confirmed during this boot.
        assert_eq!(line(&confirm(&t), 1, 1, &b), "slot.b=running v 2\n");
        // Both failures of the decision table; another write of the slot ends the state.
        for tries in [0, 2] {
            let stamp = |s: u8| (s == 0).then_some(5);
            let Act::Write(f, None) = decide(Some(&Record { tries, ..t }), Mode::Write, stamp)
            else {
                panic!("no rollback")
            };
            assert_eq!(line(&f, 0, 1, &b), "slot.b=failed v 2\n");
            assert_eq!(line(&f, 0, 1, &none), "slot.b=failed\n");
            let other = slot(Some(8), b"");
            assert_eq!(line(&f, 0, 1, &other), "slot.b=staged\n");
            // The same slot tried again and confirmed is no longer failed, and a slot
            // rewritten behind the record is not confirmed.
            let c = confirm(&activate(&f, 1, 7)).make_active(0);
            assert_eq!(line(&c, 0, 1, &b), "slot.b=confirmed v 2\n");
            assert_eq!(line(&c, 0, 1, &other), "slot.b=staged\n");
        }
    }

    #[test]
    fn decision_table() {
        // Install, stage B, activate: two trial boots, then back to A for good.
        let mut d = activated(2);
        assert_eq!(d.select(Mode::Write), TRIAL_B);
        assert_eq!(d.winner().unwrap().tries, 1);
        assert_eq!(d.select(Mode::Write), TRIAL_B);
        assert_eq!(d.select(Mode::Write), BOOT_A);
        let w = d.winner().unwrap();
        assert_eq!(
            (w.trial, w.failed, w.reason, w.failed_stamp),
            (NONE, 1, 2, B)
        );
        assert_eq!((w.active, w.confirmed, w.seq), (0, 1, 5));
        assert_eq!(d.select(Mode::Write), BOOT_A);
        assert_eq!(d.winner().unwrap().seq, 5, "a plain boot writes nothing");
        // A trial that confirms: B active, A still confirmed.
        let mut d = activated(2);
        assert_eq!(d.select(Mode::Write), TRIAL_B);
        let w = d.winner().unwrap();
        assert!(d.record(&confirm(&w)));
        let b = Act::Boot(Boot {
            slot: 1,
            trial: false,
        });
        assert_eq!(d.select(Mode::Write), b);
        let w = d.winner().unwrap();
        assert_eq!(
            (w.active, w.confirmed, w.trial, w.stamps),
            (1, 3, NONE, [A, B])
        );
        // A trial that does not verify is dropped with reason 1 and costs no try.
        let mut d = activated(2);
        flip(&mut d, SLOTS[1] + IMAGE_AT);
        assert_eq!(d.select(Mode::Write), BOOT_A);
        let w = d.winner().unwrap();
        assert_eq!((w.trial, w.failed, w.reason, w.confirmed), (NONE, 1, 1, 1));
        // A slot rewritten behind the record's back is not vouched, though it verifies.
        let mut d = activated(2);
        stage(&mut d, 1, B + 1).unwrap();
        assert_eq!(d.select(Mode::Write), BOOT_A);
        assert_eq!(d.winner().unwrap().reason, 1);
        // No record: A, else B, else the menu; the record written names the slot booted.
        let mut d = staged();
        d.apply(crate::install::STATE_START, &[0; BLK]);
        flip(&mut d, SLOTS[0]);
        let b = Act::Boot(Boot {
            slot: 1,
            trial: false,
        });
        assert_eq!(d.select(Mode::Write), b);
        let w = d.winner().unwrap();
        assert_eq!((w.seq, w.active, w.confirmed, w.stamps), (1, 1, 2, [0, B]));
        flip(&mut d, SLOTS[1] + MANIFEST_AT);
        assert_eq!(d.select(Mode::Write), Act::Menu("no slot can be booted"));
        let mut d = Disk::default();
        assert_eq!(
            d.select(Mode::Write),
            Act::Menu("there is no boot-state record and no slot verifies")
        );
        // The active slot damaged: the other confirmed slot becomes active.
        let mut d = activated(1);
        let w = d.winner().unwrap();
        assert!(d.record(&confirm(&w)));
        flip(&mut d, SLOTS[1] + IMAGE_AT);
        assert_eq!(d.select(Mode::Write), BOOT_A);
        assert_eq!(d.winner().unwrap().active, 0);
        // A record that cannot be read opens the menu.
        let mut d = activated(2);
        d.fail_at = Some(0);
        assert_eq!(
            d.select(Mode::Write),
            Act::Menu("the boot-state record cannot be read")
        );
        // Only the rows that need a slot verify it.
        let mut d = installed_disk();
        let s = d.select_full(Mode::Write);
        assert_eq!(
            (s.act, s.slots[0].is_some(), s.slots[1].is_none()),
            (BOOT_A, true, true)
        );
    }

    #[test]
    fn failed_write_never_starts_a_trial() {
        let d = activated(2);
        let mut whole = d.clone();
        assert_eq!(whole.select(Mode::Write), TRIAL_B);
        for r in 0..whole.reqs {
            let mut e = d.clone();
            e.fail_at = Some(r);
            let act = e.select(Mode::Write);
            assert!(act == BOOT_A || matches!(act, Act::Menu(_)), "{r}: {act:?}");
        }
        // The record write itself failing boots A by the rows without a trial.
        for r in [0, 1] {
            let mut e = d.clone();
            let wrote = core::cell::Cell::new(0);
            let act = select(Mode::Write, |q| {
                if !matches!(q, Io::Read(..)) {
                    wrote.set(wrote.get() + 1);
                    if wrote.get() > r {
                        return Err(());
                    }
                }
                e.io(q)
            });
            assert_eq!(act.act, BOOT_A, "{r}");
        }
    }

    #[test]
    fn no_write_without_permission() {
        let no_write = |d: &mut Disk, mode| {
            select(mode, |q| match q {
                Io::Read(..) => d.io(q),
                _ => panic!("a write in {mode:?}"),
            })
            .act
        };
        let mut blank = installed_disk();
        blank.apply(crate::install::STATE_START, &[0; BLK]);
        let menu = Act::Menu("there is no boot-state record");
        assert_eq!(no_write(&mut blank, Mode::ReadOnly), menu);
        assert_eq!(no_write(&mut blank, Mode::Failed), BOOT_A);
        for tries in [0, 1, 2] {
            assert_eq!(no_write(&mut activated(tries), Mode::ReadOnly), BOOT_A);
        }
        let mut d = activated(1);
        let w = d.winner().unwrap();
        assert!(d.record(&confirm(&w)));
        flip(&mut d, SLOTS[1] + IMAGE_AT);
        let menu = Act::Menu("the active slot cannot be booted");
        assert_eq!(no_write(&mut d, Mode::ReadOnly), menu);
        // A record at the last sequence number is terminal: read only.
        let mut d = activated(2);
        let w = d.winner().unwrap();
        d.apply(
            crate::install::STATE_START + COPY_AT[1],
            &Record { seq: u64::MAX, ..w }.encode(),
        );
        assert_eq!(no_write(&mut d, Mode::Write), BOOT_A);
        assert!(!d.record(&w));
    }

    #[test]
    fn layout_check() {
        use crate::install::{Gpt as Written, Layout};
        let blocks = 1 << 20;
        let g = Written::new(
            &Layout::new(blocks).unwrap(),
            core::array::from_fn(|i| [i as u8 + 1; 16]),
        );
        let mut d = Disk::default();
        d.apply(0, &g.mbr);
        d.apply(1, &g.primary);
        d.apply(2, &g.array);
        d.apply(
            Written::backup_array_lba(&Layout::new(blocks).unwrap()),
            &g.array,
        );
        d.apply(blocks - 1, &g.backup);
        let read = |d: &Disk| {
            crate::gpt::parse(BLK, blocks - 1, |l, b| {
                for (k, c) in b.chunks_mut(BLK).enumerate() {
                    c.copy_from_slice(&d.peek(l + k as u64));
                }
                true
            })
            .unwrap()
        };
        assert_eq!(layout_ok(&read(&d), blocks - 1), Ok(()));
        // The table of a disk of another size puts the data partition's end elsewhere.
        let mut p = read(&d);
        assert_eq!(
            layout_ok(&p, blocks),
            Err("a partition differs from the layout")
        );
        p.parts[3].type_guid = crate::install::DATA_TYPE;
        assert_eq!(
            layout_ok(&p, blocks - 1),
            Err("a partition differs from the layout")
        );
        p.parts.pop();
        assert_eq!(
            layout_ok(&p, blocks - 1),
            Err("the disk does not have six partitions")
        );
        let mut p = read(&d);
        p.degraded = true;
        assert_eq!(layout_ok(&p, blocks - 1), Err("the GPT is degraded"));
        assert_eq!(
            layout_ok(&read(&d), 1000),
            Err("the disk does not fit the layout")
        );
    }

    #[test]
    fn manifest_parse() {
        let (kernel, image) = fixed();
        let m = installed(&kernel, &image);
        let p = parse(&m).unwrap();
        assert_eq!(p.version, b"installed");
        assert_eq!((p.kernel_len, p.image_len), (70_001, 1_000_000));
        assert_eq!(p.kernel_sha, sha256(&kernel));
        assert_eq!(p.encode().as_deref(), Some(&m[..]));
        let long = [b'x'; 65];
        for version in [&b""[..], b"a\nb", b"tab\there", &long] {
            assert_eq!(Manifest { version, ..p }.encode(), None);
        }
        assert!(
            Manifest {
                version: &long[..64],
                ..p
            }
            .encode()
            .is_some()
        );
        assert_eq!(
            Manifest {
                kernel_len: KERNEL_MAX + 1,
                ..p
            }
            .encode(),
            None
        );
        let text = String::from_utf8(m).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let with = |i: usize, l: &str| {
            let mut v = lines.clone();
            v[i] = l;
            v.join("\n") + "\n"
        };
        let ksha = hex(&sha256(&kernel));
        let refused = [
            (with(0, "templeos-update 2"), "the manifest format is not 1"),
            (with(1, "version "), "the version is malformed"),
            (
                with(1, &format!("version {}", "x".repeat(65))),
                "the version is malformed",
            ),
            (with(1, "version a\tb"), "the version is malformed"),
            (with(2, "abi 2"), "the manifest is for another call table"),
            (with(2, "abi 01"), "the manifest is for another call table"),
            (
                with(3, &format!("kernel 0 {ksha}")),
                "a size is out of its region",
            ),
            (
                with(3, &format!("kernel {} {ksha}", KERNEL_MAX + 1)),
                "a size is out of its region",
            ),
            (
                with(4, &format!("image {} {ksha}", IMAGE_MAX + 1)),
                "a size is out of its region",
            ),
            (
                with(3, &format!("kernel 070001 {ksha}")),
                "a size is malformed",
            ),
            (
                with(3, &format!("kernel 70001 {}", ksha.to_uppercase())),
                "a digest is malformed",
            ),
            (
                with(3, &format!("kernel 70001 {}", &ksha[..63])),
                "a digest is malformed",
            ),
            (with(3, "kernel 70001"), "a part line is malformed"),
            (
                with(5, &format!("source {}", "A".repeat(40))),
                "the source revision is malformed",
            ),
            (
                with(5, &format!("source {}", "0".repeat(39))),
                "the source revision is malformed",
            ),
            (with(5, "build 1"), "a line is unknown or out of order"),
            (with(1, "abi 1"), "a line is unknown or out of order"),
            (
                with(4, &format!("kernel 70001 {ksha}")),
                "a line is unknown or out of order",
            ),
            (lines.join("\n"), "the manifest does not end in LF"),
            (
                lines.join("\n") + "\n\n",
                "the manifest has the wrong number of lines",
            ),
            (
                lines.join("\n") + "\nx\n",
                "the manifest has the wrong number of lines",
            ),
            (
                lines[..5].join("\n") + "\n",
                "the manifest has the wrong number of lines",
            ),
            (lines.join("\r\n") + "\n", "the manifest format is not 1"),
            ("x".repeat(4097), "the manifest is over 4096 bytes"),
        ];
        for (m, why) in refused {
            assert_eq!(parse(m.as_bytes()).err(), Some(why), "{m:?}");
        }
        // A repeated line is one too many, or one in the wrong place.
        let rep = lines[..5].join("\n") + "\n" + lines[4] + "\n";
        assert!(parse(rep.as_bytes()).is_err());
        assert!(parse(&with(4, &format!("image {IMAGE_MAX} {ksha}")).into_bytes()).is_ok());
    }

    #[test]
    fn handover_round_trip_and_refusals() {
        let mut profile = [0; PROFILE_MAX];
        profile[..7].copy_from_slice(b"modern\n");
        let h = Handover {
            install: false,
            trial: true,
            forced: false,
            image: 0x1000_0000,
            image_len: 57 << 20,
            slot: 1,
            stamp: 0xABCD,
            seq: 7,
            profile,
            profile_len: 7,
            disk: [9; 16],
        };
        let b = h.encode();
        assert_eq!(Handover::decode(&b), Ok(h));
        let mut live = Handover {
            slot: NONE,
            trial: false,
            stamp: 0,
            seq: 0,
            disk: [0; 16],
            profile: [0; PROFILE_MAX],
            profile_len: 6,
            ..h
        };
        live.profile[..6].copy_from_slice(b"modern");
        assert_eq!(Handover::decode(&live.encode()), Ok(live));
        live.install = true;
        assert_eq!(Handover::decode(&live.encode()), Ok(live));
        live.profile[..6].copy_from_slice(b"Modern");
        assert!(Handover::decode(&live.encode()).is_err());
        live.profile[..13].copy_from_slice(b"compatibility");
        live.profile_len = 13;
        assert_eq!(Handover::decode(&live.encode()), Ok(live));
        for at in [12, 32, 40, 48, 64, 128] {
            let mut invalid = live.encode();
            invalid[at] ^= 1;
            assert!(Handover::decode(&invalid).is_err());
        }
        assert_eq!(&b[..8], b"TOSHAND1");
        assert_eq!((b[12], b[32], b[56], b[64]), (1, 1, 7, b'm'));
        let full = Handover {
            profile: [b'x'; PROFILE_MAX],
            profile_len: PROFILE_MAX,
            image_len: IMAGE_MAX,
            ..h
        };
        assert_eq!(Handover::decode(&full.encode()), Ok(full));
        let bad = |at: usize, v: u8| {
            let mut c = b;
            c[at] = v;
            Handover::decode(&c).err()
        };
        assert_eq!(bad(0, b'X'), Some("the magic or the version is wrong"));
        assert_eq!(bad(8, 2), Some("the magic or the version is wrong"));
        for (at, v) in [(12, 4), (32, 2), (35, 1), (61, 1)] {
            assert_eq!(
                bad(at, v),
                Some("a flag, the slot or padding is out of range")
            );
        }
        assert_eq!(bad(56, 65), Some("the profile text is over 64 bytes"));
        assert_eq!(bad(80, 1), Some("the profile text is over 64 bytes"));
        for (image, len) in [(0, 1), (1, 0), (1, IMAGE_MAX + 1), (u64::MAX, 1)] {
            let c = Handover {
                image,
                image_len: len,
                ..h
            };
            assert_eq!(
                Handover::decode(&c.encode()).err(),
                Some("the image's address or length is out of range")
            );
        }
        let c = Handover { stamp: 0, ..h };
        assert_eq!(
            Handover::decode(&c.encode()).err(),
            Some("the slot's stamp is zero")
        );
    }

    #[test]
    fn confirmation() {
        let w = Record {
            seq: 4,
            trial: 1,
            tries: 1,
            stamps: [5, 6],
            ..Record::installed(5)
        };
        let r = super::confirm(&w, 1, 6).unwrap();
        assert_eq!(
            (r.active, r.trial, r.tries, r.confirmed, r.stamps),
            (1, NONE, 0, 3, [5, 6])
        );
        assert_eq!(Record::decode(&r.encode()), Some(r));
        // Not the trial, another stamp, or no trial at all: nothing to confirm.
        assert_eq!(super::confirm(&w, 0, 5), None);
        assert_eq!(super::confirm(&w, 1, 7), None);
        assert_eq!(super::confirm(&Record::installed(5), 0, 5), None);
        assert_eq!(super::confirm(&w, NONE, 6), None);
        // A trial whose tries are used up is still confirmed while the record names it.
        let spent = Record { tries: 0, ..w };
        assert_eq!(Record::decode(&spent.encode()), Some(spent));
        assert!(super::confirm(&spent, 1, 6).is_some());
    }

    #[test]
    fn write_fence() {
        let s = crate::install::STATE_START;
        assert!(within(s, BLK, s, STATE_BLKS));
        assert!(within(s + 8, BLK, s, STATE_BLKS));
        assert!(within(s, STATE_BLKS as usize * BLK, s, STATE_BLKS));
        assert!(!within(s - 1, BLK, s, STATE_BLKS));
        assert!(!within(s + STATE_BLKS - 1, 2 * BLK, s, STATE_BLKS));
        assert!(!within(SLOTS[0], BLK, s, STATE_BLKS));
        assert!(!within(s, BLK - 1, s, STATE_BLKS));
        assert!(!within(s, BLK + 1, s, STATE_BLKS));
        assert!(!within(u64::MAX, BLK, s, STATE_BLKS));
        // The exact end: the last block is inside, the one after it is not.
        assert!(within(s + STATE_BLKS - 1, BLK, s, STATE_BLKS));
        assert!(!within(s + STATE_BLKS, BLK, s, STATE_BLKS));
        // An empty write passes where its block is in the range or at its end, nowhere else;
        // no caller issues one (`Stage::body` skips an empty part).
        assert!(within(s, 0, s, STATE_BLKS));
        assert!(within(s + STATE_BLKS, 0, s, STATE_BLKS));
        assert!(!within(s - 1, 0, s, STATE_BLKS));
        assert!(!within(s + STATE_BLKS + 1, 0, s, STATE_BLKS));
    }

    #[test]
    fn may_stage() {
        let w = Record::installed(7);
        assert!(super::may_stage(&w, 0, 7));
        assert!(!super::may_stage(&w, 0, 8), "another stamp");
        assert!(!super::may_stage(&w, 1, 7), "not the active slot");
        assert!(
            !super::may_stage(&Record { trial: 1, ..w }, 0, 7),
            "a trial"
        );
        // The confirmed bit clear: `decode` refuses such a record, `may_stage` too.
        let unconfirmed = Record { confirmed: 0, ..w };
        assert_eq!(Record::decode(&unconfirmed.encode()), None);
        assert!(!super::may_stage(&unconfirmed, 0, 7));
        assert!(!super::may_stage(&Record { confirmed: 2, ..w }, 0, 7));
        assert!(!super::may_stage(&w, 2, 7), "no slot C");
        assert!(
            !super::may_stage(&Record { active: 8, ..w }, 8, 7),
            "no shift past 7"
        );
    }

    #[test]
    fn clear_of() {
        let own = [(0x1000, 0x1000), (0, 0), (0x8000, 0x10)];
        assert!(super::clear_of(&own, 0x2000, 0x6000), "between the spans");
        assert!(super::clear_of(&own, 0, 0x1000), "an empty span is skipped");
        assert!(super::clear_of(&own, 0x8010, 0x1000), "just after a span");
        assert!(!super::clear_of(&own, 0x1fff, 1), "the last byte of a span");
        assert!(
            !super::clear_of(&own, 0, 0x1001),
            "the first byte of a span"
        );
        assert!(
            !super::clear_of(&own, 0x7000, 0x2000),
            "a span inside the image"
        );
        assert!(
            !super::clear_of(&own, 0x1800, 0x10),
            "the image inside a span"
        );
    }

    /// The menu's `a` over a pending trial, a start that fails, then the write-back: one
    /// device error anywhere, the flush of the menu's write included, still leaves `w` the
    /// durable winner (#421).
    #[test]
    fn restore_after_failed_start() {
        let same =
            |r: Option<Record>, w: &Record| r.map(|r| Record { seq: w.seq, ..r }) == Some(*w);
        for f in 0..12 {
            let mut d = activated(2);
            let w = d.winner().unwrap();
            d.fail_at = Some(f);
            let wrote = d.record(&w.make_active(0));
            let back = restore(&w, &mut |q| d.io(q));
            let want = match f {
                0 => Some(false),
                _ => Some(true),
            };
            // Request 5 is the write-back's flush: the write landed, so the retry finds `w`
            // winning under the next sequence number and only flushes it (#432).
            if f == 5 {
                assert_eq!(d.reqs, 9, "two reads and a flush after the failed flush");
            }
            assert_eq!(back, want, "error at request {f}");
            assert_eq!(wrote, f > 1, "error at request {f}");
            assert!(d.volatile.is_empty(), "error at request {f}: unflushed");
            assert!(same(d.winner(), &w), "error at request {f}");
        }
        let mut d = activated(2);
        let w = d.winner().unwrap();
        assert!(d.record(&w.make_active(0)));
        d.crash_after = Some(d.reqs + 2);
        assert_eq!(restore(&w, &mut |q| d.io(q)), None, "a dead device");
    }
}
