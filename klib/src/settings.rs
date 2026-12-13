//! GUI28. Accept the original GUI16 line at boot. New files have a header
//! and require a final LF so no proper prefix can become another valid offset.
use crate::sys::{E_INVAL, E_LIMIT, SETTINGS_MAX};
use alloc::format;

pub const PATH: &[u8] = b"C:/Modern/Settings.TXT";
const HEADER: &[u8] = b"settings=1\n";
pub const FILE_MAX: usize = HEADER.len() + SETTINGS_MAX;

/// Bitmap blocks touched when RedSea frees an old contiguous file. Its first
/// block can be the last bit in a bitmap block, leaving all but one to cover.
pub fn release_bitmap_blocks(size: usize) -> usize {
    const BLOCK: usize = crate::hc::BLK_SIZE as usize;
    match size.div_ceil(BLOCK) {
        0 => 0,
        blocks => 1 + (blocks - 1).div_ceil(BLOCK * 8),
    }
}

pub fn load(file: &[u8]) -> i16 {
    let line = match file.strip_prefix(HEADER) {
        Some(line) if line.ends_with(b"\n") => line,
        Some(_) => return 0,
        // GUI16 trimmed ASCII whitespace. Bound the original line first.
        None if file.len() <= SETTINGS_MAX => file.trim_ascii(),
        None => return 0,
    };
    parse(line).unwrap_or_default()
}

pub fn parse(line: &[u8]) -> Result<i16, i64> {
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

pub fn encode(offset: i16) -> alloc::vec::Vec<u8> {
    [HEADER, text(offset).as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_includes_unaligned_first_block() {
        for (size, expected) in [
            (0, 0),
            (1, 1),
            (512, 1),
            (513, 2),
            (4097 * 512, 2),
            (4097 * 512 + 1, 3),
            (48 << 20, 25),
        ] {
            assert_eq!(release_bitmap_blocks(size), expected);
        }
    }

    #[test]
    fn gui16_control() {
        assert_eq!(super::load(b"utc_offset_minutes=780"), 780);
    }

    #[test]
    fn legacy_whitespace() {
        assert_eq!(load(b" \tutc_offset_minutes=+345 \r\n"), 345);
        assert_eq!(load(b"\tutc_offset_minutes=-720\t"), -720);
        assert_eq!(load(b"  utc_offset_minutes=60             "), 0);
        assert_eq!(load(b" utc_offset_minutes=60\n x"), 0);
        assert_eq!(load(b"settings=1\n utc_offset_minutes=60\n"), 0);
        assert_eq!(parse(b" utc_offset_minutes=60 "), Err(E_INVAL));
    }

    #[test]
    fn reject_duplicate() {
        assert_eq!(
            super::load(b"utc_offset_minutes=780\nutc_offset_minutes=1"),
            0
        );
    }

    #[test]
    fn bounds_and_round_trip() {
        let longest = b"utc_offset_minutes=000000000840\n";
        assert_eq!(longest.len(), SETTINGS_MAX);
        assert_eq!(parse(longest), Ok(840));
        assert_eq!(load(b""), 0);
        assert_eq!(load(b"settings=2\nutc_offset_minutes=60\n"), 0);
        assert_eq!(load(b"utc_offset_minutes=60\nx"), 0);
        for v in [-720, 840, 345, 0] {
            let file = encode(v);
            assert_eq!(load(&file), v);
            for n in 0..file.len() {
                assert_eq!(load(&file[..n]), 0);
            }
        }
        for v in ["-721", "841", "", "9x", "2\nunknown=3", "32768", "1\0"] {
            let line = format!("utc_offset_minutes={v}");
            assert_eq!(parse(line.as_bytes()), Err(E_INVAL));
            assert_eq!(load(line.as_bytes()), 0);
        }
        assert_eq!(parse(&[0; SETTINGS_MAX + 1]), Err(E_LIMIT));
        assert_eq!(parse(b"utc_offset_minutes=+60\r\n"), Ok(60));
    }
}
