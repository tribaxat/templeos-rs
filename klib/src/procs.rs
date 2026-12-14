//! The process and resource records of GUI26 (#377, docs/AD6-Process-Contract.md, decision
//! I111): the layout `process_list` (call 43) and `system_totals` (call 45) write, and the rules
//! of who sees and who ends which process. Version 1; every record carries its version and
//! size, and a reader skips the bytes of a longer record it does not know, so a later version
//! can append fields. Applications include this file by `#[path]`: it needs only `alloc`.
use alloc::vec::Vec;

/// The version the list header and the totals record carry.
pub const VERSION: u32 = 1;
/// Bytes of the list header: version, record size, records written, processes visible.
pub const HEAD: usize = 16;
/// Bytes of one process record in version 1.
pub const RECORD: usize = 80;
/// Bytes of a record's name: an application name (`app::NAME_MAX`, 37) fits, NUL padded.
pub const NAME: usize = 40;
/// Bytes of the totals record in version 1.
pub const TOTALS: usize = 80;
/// Records a list holds at most: the kernel's process slots (asserted there).
pub const LIST_MAX: usize = 32;
/// Bytes a whole list takes at most.
pub const LIST_BYTES: usize = HEAD + LIST_MAX * RECORD;

/// A record's `state`.
pub const RUNNABLE: u32 = 0;
pub const BLOCKED: u32 = 1;
pub const ENDED: u32 = 2;
/// A record's `flags`: confined to a workspace (AD16), and allowed to end others, set only
/// when not confined (the supervisor, or a process it granted `GRANT_END`).
pub const CONFINED: u32 = 1;
pub const MAY_END: u32 = 2;
/// A record's `flags`: a window it owns is marked not responding (GUI4); the task manager
/// shows `(not responding)` for it (GUI27). A version 1 reader that predates it ignores it.
pub const HUNG: u32 = 4;
/// The totals' `flags`: drive C serves the file service, and a network device runs.
pub const DRIVE_C: u32 = 1;
pub const NET: u32 = 2;
/// `process_grant`'s right: the process may end others with `process_end`.
pub const GRANT_END: u64 = 1;
/// `sys`'s errors as literals, since applications include this file without `sys` (asserted
/// in the tests).
const E_RIGHTS: i64 = -4;
const E_LIMIT: i64 = -5;
const E_INVAL: i64 = -8;

/// One process as `process_list` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    /// The pid of the process that started it; 0 for the supervisor.
    pub parent: u32,
    pub state: u32,
    pub flags: u32,
    /// One millisecond per tick delivered in ring 3 or while running a system call on the CPU.
    /// Time off the CPU is excluded, even during a blocked or yielding call.
    pub cpu_ms: u64,
    /// Frames its address space holds, page tables included; 0 once freed.
    pub frames: u64,
    pub handles: u32,
    pub windows: u32,
    /// Its application's name, NUL padded; a longer name is cut.
    pub name: [u8; NAME],
}

/// The system's totals as `system_totals` reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Milliseconds since the modern profile started.
    pub uptime_ms: u64,
    /// Total 1 ms ticks delivered across processes in ring 3 or during on-CPU system calls.
    /// Processes contribute nothing while off the CPU. Divide the change in this counter
    /// by the change in uptime to get processor use over an interval.
    pub busy_ms: u64,
    pub free_frames: u64,
    /// Bytes free and in all on drive C; 0 without `DRIVE_C`.
    pub drive_free: u64,
    pub drive_size: u64,
    /// Frames the network device received and sent; 0 without `NET`.
    pub net_rx: u64,
    pub net_tx: u64,
    pub procs: u32,
    pub flags: u32,
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn le64(b: &[u8], at: usize) -> u64 {
    le32(b, at) as u64 | (le32(b, at + 4) as u64) << 32
}

impl Default for Entry {
    fn default() -> Entry {
        Entry {
            pid: 0,
            parent: 0,
            state: 0,
            flags: 0,
            cpu_ms: 0,
            frames: 0,
            handles: 0,
            windows: 0,
            name: [0; NAME],
        }
    }
}

impl Entry {
    /// `name` cut to `NAME` bytes.
    pub fn named(mut self, name: &[u8]) -> Entry {
        let n = name.len().min(NAME);
        self.name = [0; NAME];
        self.name[..n].copy_from_slice(&name[..n]);
        self
    }

    /// The name without its padding.
    pub fn name(&self) -> &[u8] {
        let n = self.name.iter().position(|&c| c == 0).unwrap_or(NAME);
        &self.name[..n]
    }

    pub fn bytes(&self) -> [u8; RECORD] {
        let mut b = [0; RECORD];
        for (i, v) in [self.pid, self.parent, self.state, self.flags]
            .iter()
            .enumerate()
        {
            b[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[16..24].copy_from_slice(&self.cpu_ms.to_le_bytes());
        b[24..32].copy_from_slice(&self.frames.to_le_bytes());
        b[32..36].copy_from_slice(&self.handles.to_le_bytes());
        b[36..40].copy_from_slice(&self.windows.to_le_bytes());
        b[40..].copy_from_slice(&self.name);
        b
    }

    /// The version 1 fields of a record of at least `RECORD` bytes; allocates nothing.
    pub fn parse(b: &[u8]) -> Entry {
        let mut name = [0; NAME];
        name.copy_from_slice(&b[40..RECORD]);
        Entry {
            pid: le32(b, 0),
            parent: le32(b, 4),
            state: le32(b, 8),
            flags: le32(b, 12),
            cpu_ms: le64(b, 16),
            frames: le64(b, 24),
            handles: le32(b, 32),
            windows: le32(b, 36),
            name,
        }
    }
}

impl Totals {
    pub fn bytes(&self) -> [u8; TOTALS] {
        let mut b = [0; TOTALS];
        b[..4].copy_from_slice(&VERSION.to_le_bytes());
        b[4..8].copy_from_slice(&(TOTALS as u32).to_le_bytes());
        let words = [
            self.uptime_ms,
            self.busy_ms,
            self.free_frames,
            self.drive_free,
            self.drive_size,
            self.net_rx,
            self.net_tx,
        ];
        for (i, v) in words.iter().enumerate() {
            b[8 + 8 * i..16 + 8 * i].copy_from_slice(&v.to_le_bytes());
        }
        b[64..68].copy_from_slice(&self.procs.to_le_bytes());
        b[68..72].copy_from_slice(&self.flags.to_le_bytes());
        b
    }

    /// A totals record of version 1 or later, or None.
    pub fn parse(b: &[u8]) -> Option<Totals> {
        if b.len() < TOTALS || le32(b, 0) < VERSION || (le32(b, 4) as usize) < TOTALS {
            return None;
        }
        Some(Totals {
            uptime_ms: le64(b, 8),
            busy_ms: le64(b, 16),
            free_frames: le64(b, 24),
            drive_free: le64(b, 32),
            drive_size: le64(b, 40),
            net_rx: le64(b, 48),
            net_tx: le64(b, 56),
            procs: le32(b, 64),
            flags: le32(b, 68),
        })
    }
}

/// What `process_list` writes into a buffer of `cap` bytes: the header and as many of
/// `entries` as fit; `E_LIMIT` when not even the header does.
pub fn list(entries: &[Entry], cap: u64) -> Result<Vec<u8>, i64> {
    let room = cap.checked_sub(HEAD as u64).ok_or(E_LIMIT)?;
    let n = entries.len().min((room / RECORD as u64) as usize);
    let mut out = Vec::with_capacity(HEAD + n * RECORD);
    for v in [VERSION, RECORD as u32, n as u32, entries.len() as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for e in &entries[..n] {
        out.extend_from_slice(&e.bytes());
    }
    Ok(out)
}

/// The records of a list `process_list` wrote and the number of processes visible, which is
/// larger when the buffer was too small; None for a malformed list or a version before 1.
pub fn parse_list(b: &[u8]) -> Option<(Vec<Entry>, u32)> {
    if b.len() < HEAD || le32(b, 0) < VERSION {
        return None;
    }
    let (size, n) = (le32(b, 4) as usize, le32(b, 8) as usize);
    if size < RECORD || n > LIST_MAX || b.len() < HEAD + n * size {
        return None;
    }
    let entries = (0..n)
        .map(|i| Entry::parse(&b[HEAD + i * size..]))
        .collect();
    Some((entries, le32(b, 12)))
}

/// A record's `flags`. A confined process never uses a granted right, so its record does not
/// show one.
pub fn flags(confined: bool, may_end: bool, hung: bool) -> u32 {
    ((confined as u32) * CONFINED)
        | (((may_end && !confined) as u32) * MAY_END)
        | ((hung as u32) * HUNG)
}

/// Whether the process `viewer` sees `target` in the list: a confined process sees only
/// itself (AD16); any other sees every process.
pub fn visible(viewer: u32, confined: bool, target: u32) -> bool {
    !confined || viewer == target
}

/// Whether `caller` may end `target` with `process_end`, before the kernel looks the target
/// up: only with `right`, which the supervisor holds and grants (`GRANT_END`), never while
/// confined (`E_RIGHTS`); not itself (`E_INVAL`, it exits instead) and never the supervisor,
/// whose pid is `sup` (`E_RIGHTS`; a restarted session supervisor has a new pid, GUI24).
pub fn may_end(caller: u32, right: bool, confined: bool, target: u32, sup: u32) -> Result<(), i64> {
    if !right || confined {
        Err(E_RIGHTS)
    } else if target == caller {
        Err(E_INVAL)
    } else if target == sup {
        Err(E_RIGHTS)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32) -> Entry {
        Entry {
            pid,
            parent: 1,
            state: BLOCKED,
            flags: CONFINED | MAY_END,
            cpu_ms: 0x1_0000_0002,
            frames: 300,
            handles: 5,
            windows: 2,
            ..Entry::default()
        }
        .named(b"Notes")
    }

    #[test]
    fn records() {
        let e = entry(7);
        let b = e.bytes();
        assert_eq!(&b[..16], &[7, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(&b[16..24], &0x1_0000_0002u64.to_le_bytes());
        assert_eq!(&b[40..46], b"Notes\0");
        assert_eq!(Entry::parse(&b), e);
        assert_eq!(e.name(), b"Notes");
        let long = Entry::default().named(&[b'x'; NAME + 5]);
        assert_eq!(long.name(), &[b'x'; NAME][..]);
        let t = Totals {
            uptime_ms: 9,
            busy_ms: 4,
            free_frames: 1000,
            drive_free: 1 << 33,
            drive_size: 1 << 34,
            net_rx: 3,
            net_tx: 2,
            procs: 4,
            flags: DRIVE_C,
        };
        let b = t.bytes();
        assert_eq!(&b[..8], &[1, 0, 0, 0, 80, 0, 0, 0]);
        assert_eq!(Totals::parse(&b), Some(t));
        assert_eq!(Totals::parse(&b[..TOTALS - 1]), None);
        let mut old = b;
        old[0] = 0;
        assert_eq!(Totals::parse(&old), None);
    }

    #[test]
    fn lists() {
        let all: Vec<Entry> = (1..=4).map(entry).collect();
        let whole = list(&all, LIST_BYTES as u64).unwrap();
        assert_eq!(whole.len(), HEAD + 4 * RECORD);
        assert_eq!(parse_list(&whole), Some((all.clone(), 4)));
        // A buffer for two and a half records gets two; the header says four are visible.
        let part = list(&all, (HEAD + 2 * RECORD + 40) as u64).unwrap();
        assert_eq!(parse_list(&part), Some((all[..2].to_vec(), 4)));
        assert_eq!(list(&all, HEAD as u64).unwrap().len(), HEAD);
        assert_eq!(list(&all, HEAD as u64 - 1), Err(E_LIMIT));
        assert_eq!(list(&all, 0), Err(E_LIMIT));
        assert!(list(&all, u64::MAX).is_ok());
        // A later version's longer records keep their first fields readable.
        let mut v2 = [
            &2u32.to_le_bytes()[..],
            &96u32.to_le_bytes(),
            &1u32.to_le_bytes(),
        ]
        .concat();
        v2.extend_from_slice(&1u32.to_le_bytes());
        v2.extend_from_slice(&all[0].bytes());
        v2.extend_from_slice(&[0xAA; 16]);
        assert_eq!(parse_list(&v2), Some((all[..1].to_vec(), 1)));
        // Malformed: short, version 0, records shorter than version 1's, too many, truncated.
        let bad = |at: usize, v: u32| {
            let mut b = whole.clone();
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            b
        };
        for b in [
            whole[..HEAD - 1].to_vec(),
            bad(0, 0),
            bad(4, RECORD as u32 - 1),
            bad(8, LIST_MAX as u32 + 1),
            bad(8, 5),
        ] {
            assert_eq!(parse_list(&b), None);
        }
        assert_eq!(LIST_BYTES, 2576);
    }

    #[test]
    fn rules() {
        assert_eq!(flags(false, false, false), 0);
        assert_eq!(flags(true, true, false), CONFINED);
        assert_eq!(flags(false, true, false), MAY_END);
        assert_eq!(flags(false, false, true), HUNG);
        assert_eq!(flags(true, true, true), CONFINED | HUNG);
        assert!(visible(5, false, 9));
        assert!(visible(5, true, 5));
        assert!(!visible(5, true, 9));
        assert!(!visible(5, true, 1));
        assert_eq!(may_end(1, true, false, 4, 1), Ok(()));
        assert_eq!(may_end(1, false, false, 4, 1), Err(E_RIGHTS));
        assert_eq!(may_end(5, true, false, 4, 1), Ok(()));
        assert_eq!(may_end(5, false, false, 4, 1), Err(E_RIGHTS));
        assert_eq!(may_end(5, true, true, 4, 1), Err(E_RIGHTS));
        assert_eq!(may_end(5, false, true, 5, 1), Err(E_RIGHTS));
        assert_eq!(may_end(5, true, false, 5, 1), Err(E_INVAL));
        assert_eq!(may_end(5, true, false, 1, 1), Err(E_RIGHTS));
        assert_eq!(may_end(1, true, false, 1, 1), Err(E_INVAL));
        // A restarted supervisor (pid 9): pid 1 is no longer protected, 9 is.
        assert_eq!(may_end(5, true, false, 1, 9), Ok(()));
        assert_eq!(may_end(5, true, false, 9, 9), Err(E_RIGHTS));
        use crate::sys;
        assert_eq!(
            (E_RIGHTS, E_LIMIT, E_INVAL),
            (sys::E_RIGHTS, sys::E_LIMIT, sys::E_INVAL)
        );
    }
}
