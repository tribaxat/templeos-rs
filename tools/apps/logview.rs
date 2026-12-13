//! GUI36. Browse one caller-visible snapshot at a time, newest first.
#![cfg_attr(not(test), no_std, no_main)]
#![allow(dead_code)]
extern crate alloc;

#[cfg(test)]
use klib::syslog;
#[cfg(not(test))]
#[path = "../../klib/src/procs.rs"]
mod procs;
#[cfg(not(test))]
#[path = "../../klib/src/syslog.rs"]
mod syslog;

use alloc::{format, vec::Vec};
use syslog::{Line, kind_name};

type Snapshot = Result<Vec<Line>, &'static str>;

fn decode(count: i64, buf: &[u8]) -> Snapshot {
    if count < 0 {
        return Err("Log unavailable");
    }
    // Call 48 returns a record count, not a byte count.
    let (mut lines, _, _) = syslog::parse(buf).ok_or("Malformed log")?;
    if lines.len() as i64 != count {
        return Err("Malformed log");
    }
    lines.reverse();
    Ok(lines)
}

fn matches(line: &Line, query: &[u8]) -> bool {
    query.is_empty()
        || [kind_name(line.kind).as_bytes(), &line.name, &line.text]
            .iter()
            .any(|s| {
                s.windows(query.len())
                    .any(|w| w.eq_ignore_ascii_case(query))
            })
}

fn page(total: usize, rows: usize, requested: usize) -> core::ops::Range<usize> {
    let last = total.saturating_sub(1) / rows;
    let start = requested.min(last) * rows;
    start..(start + rows).min(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use syslog::*;

    #[test]
    fn wrapped_snapshot_and_confinement() {
        let mut log = Log::new();
        log.push(7, FAULT, b"Lost", b"expired");
        for _ in 1..KEEP {
            log.push(2, DIAG, b"Probe", b"sample");
        }
        log.push(7, FAULT, b"Demo", b"vector 14");
        let read = |pid, confined, n| {
            decode(n, &log.read(pid, confined, 0, READ_MAX as u64).unwrap()).unwrap()
        };
        let all = read(2, false, KEEP as i64);
        assert_eq!((all[0].seq, all[KEEP - 1].seq), (KEEP as u64, 1));
        for query in [b"FAult".as_slice(), b"demo", b"TOR 14"] {
            assert_eq!(all.iter().filter(|l| matches(l, query)).count(), 1);
        }
        assert!(
            all.iter()
                .all(|l| matches(l, b"") && !matches(l, b"expired"))
        );
        assert_eq!(read(7, true, 1), all[..1]);
        assert!(read(9, true, 0).is_empty());
        assert!(
            read(2, true, KEEP as i64 - 1)
                .iter()
                .all(|l| !matches(l, b"fault"))
        );
    }

    #[test]
    fn page_edges_and_read_failures() {
        assert_eq!(page(0, 4, 9), 0..0);
        assert_eq!(page(8, 4, 2), 4..8);
        assert_eq!(page(9, 4, usize::MAX), 8..9);
        assert_eq!(page(9, 4, 0), 0..4);
        let buf = Log::new().read(1, false, 0, READ_MAX as u64).unwrap();
        assert_eq!(decode(1, &buf), Err("Malformed log"));
        assert_eq!(decode(0, &buf[..HEAD - 1]), Err("Malformed log"));
        assert_eq!(decode(klib::sys::E_RIGHTS, &buf), Err("Log unavailable"));
        assert_eq!(decode(0, &buf), Ok(vec![]));
    }
}
