//! The system log of AD25 (#445, docs/AD6-Process-Contract.md, decision I113), which GUI36's
//! viewer (#387) reuses: the kernel keeps its recent process records (start, exit, fault, end
//! by cancellation, an application's diagnostic) in a ring, and `log_read` (call 48) copies
//! those the caller may see. Version 1; every record carries its lengths, so a reader skips what
//! it does not know. Applications include this file by `#[path]`: it needs only `alloc`.
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// The version the header carries.
pub const VERSION: u32 = 1;
/// Bytes of the header: version, records written, the sequence number the next record gets.
pub const HEAD: usize = 16;
/// Bytes of a record's fixed part: sequence, pid, name length, kind, text length.
pub const REC: usize = 16;
/// Bytes of a record's name at most: an application name (`app::NAME_MAX`, 37) fits.
pub const NAME: usize = 40;
/// Bytes of a record's text at most; a longer line is cut. A diagnostic's line (`app::diag`,
/// up to 128 bytes of path and 256 of text) fits.
pub const TEXT: usize = 448;
/// Records the ring keeps; the oldest goes first.
pub const KEEP: usize = 256;
/// Bytes a whole read takes at most.
pub const READ_MAX: usize = HEAD + KEEP * (REC + NAME + TEXT);

/// A record's kind.
pub const START: u8 = 1;
pub const EXIT: u8 = 2;
pub const FAULT: u8 = 3;
pub const CANCEL: u8 = 4;
pub const DIAG: u8 = 5;

/// `sys::E_LIMIT` as a literal, since applications include this file without `sys` (asserted
/// in the tests).
const E_LIMIT: i64 = -5;

/// One record of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub seq: u64,
    pub pid: u32,
    pub kind: u8,
    /// The process's application name, cut to `NAME`.
    pub name: Vec<u8>,
    /// The kernel's log line, cut to `TEXT`.
    pub text: Vec<u8>,
}

/// The ring.
#[derive(Default)]
pub struct Log {
    lines: VecDeque<Line>,
    next: u64,
}

impl Log {
    pub const fn new() -> Log {
        Log {
            lines: VecDeque::new(),
            next: 0,
        }
    }

    /// Appends a record, dropping the oldest past `KEEP`.
    pub fn push(&mut self, pid: u32, kind: u8, name: &[u8], text: &[u8]) {
        if self.lines.len() == KEEP {
            self.lines.pop_front();
        }
        self.lines.push_back(Line {
            seq: self.next,
            pid,
            kind,
            name: name[..name.len().min(NAME)].to_vec(),
            text: text[..text.len().min(TEXT)].to_vec(),
        });
        self.next += 1;
    }

    /// What `log_read` writes into a buffer of `cap` bytes for `viewer`: the header and, from
    /// sequence `from` on, as many of the records it sees (`visible`) as fit, oldest first.
    /// The header's next sequence is the one to read from next: after the last record written
    /// when the buffer cut the read, else the ring's. `E_LIMIT` when not even the header fits.
    pub fn read(&self, viewer: u32, confined: bool, from: u64, cap: u64) -> Result<Vec<u8>, i64> {
        let cap = cap.min(READ_MAX as u64) as usize;
        if cap < HEAD {
            return Err(E_LIMIT);
        }
        let mut out = alloc::vec![0; HEAD];
        let (mut n, mut next) = (0u32, self.next);
        for l in self
            .lines
            .iter()
            .filter(|l| l.seq >= from && visible(viewer, confined, l.pid))
        {
            if out.len() + REC + l.name.len() + l.text.len() > cap {
                next = l.seq;
                break;
            }
            out.extend_from_slice(&l.seq.to_le_bytes());
            out.extend_from_slice(&l.pid.to_le_bytes());
            out.extend_from_slice(&[l.name.len() as u8, l.kind]);
            out.extend_from_slice(&(l.text.len() as u16).to_le_bytes());
            out.extend_from_slice(&l.name);
            out.extend_from_slice(&l.text);
            n += 1;
        }
        out[..4].copy_from_slice(&VERSION.to_le_bytes());
        out[4..8].copy_from_slice(&n.to_le_bytes());
        out[8..16].copy_from_slice(&next.to_le_bytes());
        Ok(out)
    }
}

/// Whether `viewer` sees the records of process `pid`: a confined process sees only its own
/// (AD16, I113), as `procs::visible` lets it see only itself in the list.
pub fn visible(viewer: u32, confined: bool, pid: u32) -> bool {
    !confined || viewer == pid
}

/// The records of a read and the next sequence number; None for a malformed read or a version
/// before 1.
pub fn parse(b: &[u8]) -> Option<(Vec<Line>, u64)> {
    let le = |at: usize, n: usize| {
        b.get(at..at + n)
            .map(|s| s.iter().rev().fold(0u64, |a, &c| a << 8 | c as u64))
    };
    if le(0, 4)? < VERSION as u64 {
        return None;
    }
    let (n, next) = (le(4, 4)?, le(8, 8)?);
    let mut at = HEAD;
    let mut lines = Vec::new();
    for _ in 0..n.min(KEEP as u64) {
        let (nl, tl) = (*b.get(at + 12)? as usize, le(at + 14, 2)? as usize);
        let body = b.get(at + REC..at + REC + nl + tl)?;
        lines.push(Line {
            seq: le(at, 8)?,
            pid: le(at + 8, 4)? as u32,
            kind: b[at + 13],
            name: body[..nl].to_vec(),
            text: body[nl..].to_vec(),
        });
        at += REC + nl + tl;
    }
    (lines.len() as u64 == n).then_some((lines, next))
}

/// A kind's word, as the agent and the viewer show it.
pub fn kind_name(k: u8) -> &'static str {
    match k {
        START => "start",
        EXIT => "exit",
        FAULT => "fault",
        CANCEL => "cancel",
        DIAG => "diagnostic",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn errors_match_sys() {
        assert_eq!(E_LIMIT, crate::sys::E_LIMIT);
    }

    #[test]
    fn ring_and_reads() {
        let mut log = Log::new();
        log.push(1, START, b"Session", b"proc 1 start: image 0");
        log.push(5, START, b"App", b"proc 5 start: App");
        log.push(
            5,
            FAULT,
            b"App",
            b"proc 5 fault 14 err 0x4 rip 0x1000 cr2 0x0",
        );
        let (all, next) = parse(&log.read(1, false, 0, READ_MAX as u64).unwrap()).unwrap();
        assert_eq!((all.len(), next), (3, 3));
        assert_eq!((all[2].seq, all[2].pid, all[2].kind), (2, 5, FAULT));
        assert_eq!(
            (&all[2].name[..], kind_name(all[2].kind)),
            (&b"App"[..], "fault")
        );
        // From a sequence on, and confined: only its own records.
        assert_eq!(
            parse(&log.read(1, false, 2, 4096).unwrap())
                .unwrap()
                .0
                .len(),
            1
        );
        let own = parse(&log.read(5, true, 0, 4096).unwrap()).unwrap().0;
        assert!(own.len() == 2 && own.iter().all(|l| l.pid == 5));
        assert!(
            parse(&log.read(9, true, 0, 4096).unwrap())
                .unwrap()
                .0
                .is_empty()
        );
        // The buffer bounds: the header alone, one record exactly, one byte short of it.
        assert_eq!(log.read(1, false, 0, HEAD as u64 - 1), Err(E_LIMIT));
        assert_eq!(
            parse(&log.read(1, false, 0, HEAD as u64).unwrap())
                .unwrap()
                .0
                .len(),
            0
        );
        let one = (HEAD + REC + 7 + 21) as u64;
        assert_eq!(
            parse(&log.read(1, false, 0, one).unwrap()).unwrap().0.len(),
            1
        );
        assert_eq!(
            parse(&log.read(1, false, 0, one - 1).unwrap()).unwrap(),
            (vec![], 0)
        );
        // A cut read continues where it stopped.
        assert_eq!(parse(&log.read(1, false, 0, one).unwrap()).unwrap().1, 1);
    }

    #[test]
    fn bounds() {
        let mut log = Log::new();
        for i in 0..KEEP as u32 + 3 {
            log.push(i, DIAG, &[b'n'; NAME + 1], &[b't'; TEXT + 1]);
        }
        let b = log.read(0, false, 0, u64::MAX).unwrap();
        assert_eq!(b.len(), READ_MAX);
        let (lines, next) = parse(&b).unwrap();
        assert_eq!(
            (lines.len(), next, lines[0].seq),
            (KEEP, KEEP as u64 + 3, 3)
        );
        assert!(
            lines
                .iter()
                .all(|l| l.name.len() == NAME && l.text.len() == TEXT)
        );
        // Every cut of a read is refused, never read past.
        let mut small = Log::new();
        small.push(2, EXIT, b"App", b"proc 2 exit 0");
        small.push(3, CANCEL, b"", b"proc 3 cancelled");
        let s = small.read(0, false, 0, 4096).unwrap();
        assert!(parse(&s).is_some());
        for cut in 0..s.len() {
            assert!(parse(&s[..cut]).is_none(), "cut {cut}");
        }
        let mut old = b.clone();
        old[0] = 0;
        assert!(parse(&old).is_none());
    }
}
