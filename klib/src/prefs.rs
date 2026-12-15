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

/// Event 7 can signal an unrelated change. Replace only the previous saved
/// label, never a draft (even an invalid one or another spelling of the offset).
pub fn refresh_field(text: &[u8], saved: Option<i16>, current: Option<i16>) -> bool {
    current != saved && text == saved.map(zone).unwrap_or_default().as_bytes()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;

    #[test]
    fn settings_event_keeps_drafts() {
        for text in [b"+5:30".as_slice(), b"+15:00", b"+0", b""] {
            assert!(!refresh_field(text, Some(0), Some(0)));
            assert!(!refresh_field(text, Some(0), Some(60)));
        }
        assert!(!refresh_field(b"UTC+00:00", Some(0), Some(0)));
        assert!(refresh_field(b"UTC+00:00", Some(0), Some(60)));
        assert!(refresh_field(b"", None, Some(0)));
    }

    #[test]
    fn errors_match_sys() {
        assert_eq!(
            [E_FAULT, E_RIGHTS, E_LIMIT, E_INVAL, E_IO, E_RECOVERY],
            [
                sys::E_FAULT,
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
    fn every_accepted_offset_round_trips() {
        let mut store = crate::settings::Settings::default();
        for v in MIN..=MAX {
            let label = zone(v);
            assert_eq!(parse_zone(label.as_bytes()), Ok(v));
            let l = line(v);
            assert_eq!(read(l.as_bytes()), Some(v));
            // The kernel's rule accepts exactly what the application sends.
            assert_eq!(crate::settings::parse(l.as_bytes()), Ok(v));
            assert_eq!(crate::settings::text(v), l);
            store.offset = v;
            assert_eq!(store.read(b"").ok().as_deref().and_then(read), Some(v));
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
