//! GUI29 (#380, docs/AD12-Settings.md). Rules of the Settings application: the
//! time zone a person types, its label, the stored line of calls 56 and 57 and
//! what a write result means. Applications include this file by `#[path]`: it
//! needs only `alloc`, so the errors are literals (asserted against `sys`).
use alloc::{format, string::String};

/// Minutes east of UTC that `klib::settings::parse` accepts.
pub const MIN: i16 = -720;
pub const MAX: i16 = 840;
const KEY: &[u8] = b"utc_offset_minutes=";

const E_FAULT: i64 = -2;
const E_NOENT: i64 = -9;
const E_RIGHTS: i64 = -4;
const E_LIMIT: i64 = -5;
const E_INVAL: i64 = -8;
const E_IO: i64 = -10;
const E_RECOVERY: i64 = -12;

/// `UTC+05:30`, `UTC-12:00`, `UTC+00:00`.
pub fn zone(offset: i16) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let m = offset.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", m / 60, m % 60)
}

/// An external writer can match a draft and then change the offset again.
/// Only a successful local Apply ends the edit.
pub fn refresh_field(dirty: bool, saved: Option<i16>, current: Option<i16>) -> bool {
    !dirty && current != saved
}

/// A typed offset: optional `UTC` (any case), an optional sign, one or two hour
/// digits and optional `:MM` or `MM` minutes below 60. Surrounding spaces are
/// ignored. A value outside `MIN..=MAX` is `Err("range")`, anything else that
/// does not parse `Err("format")`.
pub fn parse_zone(text: &[u8]) -> Result<i16, &'static str> {
    let mut t = text.trim_ascii();
    if t.len() >= 3 && t[..3].eq_ignore_ascii_case(b"UTC") {
        t = &t[3..];
    }
    let (neg, t) = match t.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, t),
    };
    let digits = |s: &[u8]| -> Option<i16> {
        (!s.is_empty() && s.len() <= 2 && s.iter().all(u8::is_ascii_digit))
            .then(|| s.iter().fold(0, |n, &b| n * 10 + i16::from(b - b'0')))
    };
    let (h, m) = match t.iter().position(|&b| b == b':') {
        Some(i) if t.len() == i + 3 => (&t[..i], &t[i + 1..]),
        Some(_) => return Err("format"),
        None if t.len() > 2 => t.split_at(t.len() - 2),
        None => (t, &b"00"[..]),
    };
    let (h, m) = digits(h).zip(digits(m)).ok_or("format")?;
    if m >= 60 {
        return Err("format");
    }
    let v = h * 60 + m;
    let v = if neg { -v } else { v };
    if (MIN..=MAX).contains(&v) {
        Ok(v)
    } else {
        Err("range")
    }
}

/// The line call 57 takes.
pub fn line(offset: i16) -> String {
    format!("utc_offset_minutes={offset}\n")
}

/// Read exactly one offset from call 56, even if other settings precede it.
pub fn read(reply: &[u8]) -> Option<i16> {
    let mut offsets = reply
        .split_inclusive(|&b| b == b'\n')
        .filter_map(|line| line.strip_prefix(KEY));
    let v = offsets.next()?.strip_suffix(b"\n")?;
    if offsets.next().is_some() {
        return None;
    }
    core::str::from_utf8(v)
        .ok()?
        .parse::<i16>()
        .ok()
        .filter(|v| (MIN..=MAX).contains(v))
}

/// `HH:MM` of the local time at Unix seconds `unix`.
pub fn clock(unix: u64, offset: i16) -> String {
    let local = unix as i64 + i64::from(offset) * 60;
    let day = local.rem_euclid(86_400);
    format!("{:02}:{:02}", day / 3600, day / 60 % 60)
}

/// What a person reads after call 57 returned `r`.
pub fn write_status(r: i64) -> &'static str {
    match r {
        0 => "Saved. It stays after a restart.",
        E_RIGHTS => "Not allowed. Open Settings from the launcher.",
        E_INVAL | E_LIMIT | E_FAULT => "Refused. The saved time zone is unchanged.",
        E_IO => "Drive C cannot save settings. Nothing changed.",
        E_RECOVERY => "Saving was interrupted. Restart and check the time zone.",
        _ => "Not saved. The saved time zone is unchanged.",
    }
}

/// Room for call 56's `slot.a` or `slot.b` line: the key, a state and a 64-byte version.
pub const SLOT_MAX: usize = 96;

/// What the Updates page says of a slot, and its version, from call 56's line for `key`
/// (`klib::update::slot_line`).
pub fn slot<'a>(key: &str, reply: &'a [u8]) -> Option<(&'static str, &'a str)> {
    let line = core::str::from_utf8(reply).ok()?.strip_suffix('\n')?;
    let value = line.strip_prefix(key)?.strip_prefix('=')?;
    let (state, version) = value.split_once(' ').unwrap_or((value, ""));
    let label = match state {
        "running" => "Running now",
        "trial" => "Running on trial",
        "pending" => "Starts at the next restart",
        "confirmed" => "Kept, worked before",
        "failed" => "Update failed, not used",
        "staged" => "Written, not started",
        "empty" => "Empty",
        _ => return None,
    };
    Some((label, version))
}

/// Why the Updates page has no slots, after call 56 returned `r`.
pub fn slot_error(r: i64) -> &'static str {
    match r {
        E_RIGHTS => "Not allowed. Open Settings from the launcher.",
        E_NOENT => "This system was not started from a slot.",
        _ => "The system slots cannot be read.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;

    #[test]
    fn settings_event_keeps_drafts() {
        for (old, new) in [(0, 0), (0, 330), (330, -180)] {
            assert!(!refresh_field(true, Some(old), Some(new)));
            assert_eq!(refresh_field(false, Some(old), Some(new)), old != new);
        }
        assert!(refresh_field(false, None, Some(0)));
    }

    #[test]
    fn errors_match_sys() {
        assert_eq!(
            [
                E_FAULT, E_NOENT, E_RIGHTS, E_LIMIT, E_INVAL, E_IO, E_RECOVERY
            ],
            [
                sys::E_FAULT,
                sys::E_NOENT,
                sys::E_RIGHTS,
                sys::E_LIMIT,
                sys::E_INVAL,
                sys::E_IO,
                sys::E_RECOVERY
            ]
        );
    }

    #[test]
    fn zone_labels() {
        assert_eq!(zone(0), "UTC+00:00");
        assert_eq!(zone(330), "UTC+05:30");
        assert_eq!(zone(-210), "UTC-03:30");
        assert_eq!(zone(MIN), "UTC-12:00");
        assert_eq!(zone(MAX), "UTC+14:00");
    }

    #[test]
    fn typed_offsets() {
        for (text, v) in [
            (&b"+5:30"[..], 330),
            (b"utc+05:30", 330),
            (b" UTC-3 ", -180),
            (b"0545", 345),
            (b"-12:00", MIN),
            (b"+14", MAX),
            (b"14:00", MAX),
            (b"-0", 0),
        ] {
            assert_eq!(parse_zone(text), Ok(v), "{text:?}");
        }
        for text in [&b"+14:01"[..], b"-12:15", b"15", b"-13", b"99:00"] {
            assert_eq!(parse_zone(text), Err("range"), "{text:?}");
        }
        for text in [
            &b""[..],
            b"UTC",
            b"+",
            b"5:3",
            b"5:60",
            b"+5:30:00",
            b"123:00",
            b"12345",
            b"five",
            b"+-5",
            b"5 30",
            b"\xff",
        ] {
            assert_eq!(parse_zone(text), Err("format"), "{text:?}");
        }
    }

    #[test]
    fn stored_line() {
        assert_eq!(read(b"utc_offset_minutes=-720\n"), Some(-720));
        assert_eq!(read(b"theme=dark\nutc_offset_minutes=330\n"), Some(330));
        for bad in [
            &b"utc_offset_minutes=60"[..],
            b"utc_offset_minutes=0\nutc_offset_minutes=1\n",
            b"theme=dark\nutc_offset_minutes=60",
            b"utc_offset_minutes=841\n",
            b"utc_offset_minutes=\n",
            b"x=1\n",
            b"",
        ] {
            assert_eq!(read(bad), None);
        }
    }

    #[test]
    fn local_clock() {
        assert_eq!(clock(0, 0), "00:00");
        assert_eq!(clock(0, MIN), "12:00");
        assert_eq!(clock(86_399, 1), "00:00");
        assert_eq!(clock(1_767_225_600 + 3_600 * 13, 330), "18:30");
    }

    #[test]
    fn slot_replies() {
        assert_eq!(
            slot("slot.a", b"slot.a=running installed\n"),
            Some(("Running now", "installed"))
        );
        assert_eq!(
            slot("slot.b", b"slot.b=failed v 2\n"),
            Some(("Update failed, not used", "v 2"))
        );
        assert_eq!(slot("slot.b", b"slot.b=empty\n"), Some(("Empty", "")));
        for bad in [
            &b""[..],
            b"slot.b=empty",
            b"slot.a=empty\n",
            b"slot.b\n",
            b"slot.b=\n",
            b"slot.b=other v\n",
            b"slot.b=\xff\n",
        ] {
            assert_eq!(slot("slot.b", bad), None, "{bad:?}");
        }
        // Every line the kernel makes is understood and fits.
        use crate::update::{Record, SlotStatus, activate, slot_line};
        let s = SlotStatus {
            stamp: Some(5),
            version: [b'x'; 64],
            version_len: 64,
        };
        let w = Record::installed(5);
        let failed = Record {
            failed: 1,
            reason: 2,
            failed_stamp: 5,
            ..w
        };
        for (w, booted, n) in [
            (w, 0, 0),
            (activate(&w, 1, 5), 1, 1),
            (w, 1, 0),
            (w, 0, 1),
            (activate(&w, 1, 5), 0, 1),
            (failed, 0, 1),
        ] {
            let line = slot_line(&w, booted, n, &s);
            assert!(line.len() <= SLOT_MAX);
            let got = slot(["slot.a", "slot.b"][usize::from(n)], &line);
            assert_eq!(got.map(|g| g.1.len()), Some(64));
        }
    }

    #[test]
    fn slot_errors() {
        assert!(slot_error(sys::E_RIGHTS).starts_with("Not allowed"));
        assert!(slot_error(sys::E_NOENT).contains("not started from a slot"));
        assert!(slot_error(sys::E_IO).contains("cannot be read"));
    }

    #[test]
    fn write_results() {
        assert!(write_status(0).starts_with("Saved"));
        for r in [sys::E_INVAL, sys::E_LIMIT, sys::E_FAULT, -99] {
            assert!(write_status(r).ends_with("unchanged."));
        }
        assert!(write_status(sys::E_RIGHTS).starts_with("Not allowed"));
        assert!(write_status(sys::E_IO).contains("Nothing changed"));
        assert!(write_status(sys::E_RECOVERY).starts_with("Saving was interrupted"));
    }
}
