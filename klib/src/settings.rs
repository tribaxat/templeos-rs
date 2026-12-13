//! GUI28. Accept the original GUI16 line at boot. New files have a header
//! and require a final LF so no proper prefix can become another valid offset.
use crate::sys::{E_INVAL, E_LIMIT, SETTINGS_MAX};
use alloc::format;

pub const PATH: &[u8] = b"C:/Modern/Settings.TXT";
const HEADER: &[u8] = b"settings=1\n";
pub const FILE_MAX: usize = HEADER.len() + SETTINGS_MAX;

pub fn load(file: &[u8]) -> i16 {
    let line = match file.strip_prefix(HEADER) {
        Some(line) if line.ends_with(b"\n") => line,
        Some(_) => return 0,
        None => file,
    };
    parse(line).unwrap_or_default()
}

fn parse(line: &[u8]) -> Result<i16, i64> {
    if line.len() > SETTINGS_MAX {
        return Err(E_LIMIT);
    }
    let line = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    let value = line.strip_prefix(b"utc_offset_minutes=").ok_or(E_INVAL)?;
    core::str::from_utf8(value)
        .ok()
        .and_then(|v| v.parse::<i16>().ok())
        .filter(|v| (-720..=840).contains(v))
        .ok_or(E_INVAL)
}

pub fn text(offset: i16) -> alloc::string::String {
    format!("utc_offset_minutes={offset}\n")
}

/// A caller can publish only after persistence succeeds.
pub fn change(
    old: i16,
    line: &[u8],
    save: impl FnOnce(&[u8]) -> Result<(), i64>,
) -> Result<Option<i16>, i64> {
    let new = parse(line)?;
    if new == old {
        return Ok(None);
    }
    save(&[HEADER, text(new).as_bytes()].concat())?;
    Ok(Some(new))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gui16_control() {
        assert_eq!(super::load(b"utc_offset_minutes=780"), 780);
    }

    #[test]
    fn reject_duplicate() {
        assert_eq!(
            super::load(b"utc_offset_minutes=780\nutc_offset_minutes=1"),
            0
        );
    }

    #[test]
    fn bounds_and_commit() {
        let longest = b"utc_offset_minutes=000000000840\n";
        assert_eq!(longest.len(), SETTINGS_MAX);
        assert_eq!(parse(longest), Ok(840));
        assert_eq!(load(b""), 0);
        assert_eq!(load(b"settings=2\nutc_offset_minutes=60\n"), 0);
        assert_eq!(load(b"utc_offset_minutes=60\nx"), 0);
        for v in [-720, 840, 345] {
            assert_eq!(
                change(0, text(v).as_bytes(), |file| {
                    assert_eq!(load(file), v);
                    for n in 0..file.len() {
                        assert_eq!(load(&file[..n]), 0);
                    }
                    Ok(())
                }),
                Ok(Some(v))
            );
        }
        for v in ["-721", "841", "", "9x", "2\nunknown=3", "32768", "1\0"] {
            let line = format!("utc_offset_minutes={v}");
            assert_eq!(change(60, line.as_bytes(), |_| panic!()), Err(E_INVAL));
            assert_eq!(load(line.as_bytes()), 0);
        }
        assert_eq!(parse(&[0; SETTINGS_MAX + 1]), Err(E_LIMIT));
        assert_eq!(
            change(60, b"utc_offset_minutes=+60\r\n", |_| panic!()),
            Ok(None)
        );
        assert_eq!(
            change(60, text(0).as_bytes(), |_| Err(crate::sys::E_IO)),
            Err(crate::sys::E_IO)
        );
        assert_eq!(change(60, text(0).as_bytes(), |_| Ok(())), Ok(Some(0)));
    }
}
