//! GUI28. Accept the original GUI16 file at boot. New files have a header
//! and require a final LF so no proper prefix can become another valid offset.
use crate::sys::{E_INVAL, E_LIMIT, SETTINGS_MAX};
use alloc::format;

pub const PATH: &[u8] = b"C:/Modern/Settings.TXT";
const HEADER: &[u8] = b"settings=1\n";
pub const FILE_MAX: usize = 4096;
const BLOCK: usize = crate::hc::BLK_SIZE as usize;

/// Bitmap blocks touched when RedSea frees an old contiguous file. Its first
/// block can be the last bit in a bitmap block, leaving all but one to cover.
fn bitmap_blocks(blocks: usize) -> usize {
    match blocks {
        0 => 0,
        blocks => 1 + (blocks - 1).div_ceil(BLOCK * 8),
    }
}

/// One directory can move. Inserting Modern can grow the root. Otherwise
/// inserting Settings.TXT can grow Modern. Cover both runs' bitmap spans.
pub fn journal_blocks(blocks: usize, old_bytes: usize) -> usize {
    let growth = blocks + 1 + bitmap_blocks(blocks) + bitmap_blocks(blocks + 1);
    // Four more blocks cover either case: a new Modern, its bitmap, a
    // reused root slot and the boot pointer, or deletion and slot reuse
    // in Modern and up to two parent entries when it moves.
    let metadata = 4;
    // The new settings and their allocation bit each take one block.
    growth + metadata + 2 + bitmap_blocks(old_bytes.div_ceil(BLOCK))
}

pub fn load(file: &[u8]) -> i16 {
    if file.len() > FILE_MAX {
        return 0;
    }
    if let Some(line) = file.strip_prefix(HEADER) {
        return if line.ends_with(b"\n") {
            parse(line).unwrap_or_default()
        } else {
            0
        };
    }
    // Legacy GUI16 files may contain unrelated keys. A version marker
    // must never fall through to this more permissive lookup.
    let mut offset = None;
    for raw in file.split_inclusive(|&b| b == b'\n') {
        let line = raw.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let Some(eq) = line.iter().position(|&b| b == b'=') else {
            return 0;
        };
        match &line[..eq] {
            b"" | b"settings" => return 0,
            b"utc_offset_minutes" => {
                if offset.is_some() || raw.len() > SETTINGS_MAX {
                    return 0;
                }
                offset = Some(crate::date::utc_offset(line));
            }
            _ => {}
        }
    }
    offset.unwrap_or_default()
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
    fn root_growth_admission() {
        let required = journal_blocks(24, 0);
        assert_eq!(required, crate::journal::capacity(37));
        assert!(required > crate::journal::capacity(36));
        assert_eq!(journal_blocks(1, 48 << 20), 36);
    }

    #[test]
    fn gui16_multiline() {
        let file = b"other=x\nutc_offset_minutes=+345\r\n";
        assert_eq!(crate::date::utc_offset(file), 345);
        assert_eq!(load(file), 345);
        assert_eq!(parse(file), Err(E_LIMIT));
        assert_eq!(load(b"a=1\nutc_offset_minutes=60\nb=2"), 60);
        assert_eq!(load(b"other=x\r\n utc_offset_minutes=-720\t"), -720);
        assert_eq!(load(b"other=x\nutc_offset_minutes=841\n"), 0);
        assert_eq!(
            load(b"utc_offset_minutes=60\nx=1\nutc_offset_minutes=30"),
            0
        );
        assert_eq!(load(b"settings=1\na=1\nutc_offset_minutes=60\n"), 0);
        assert_eq!(parse(b"a=1\nutc_offset_minutes=60"), Err(E_INVAL));
        let mut full = b"utc_offset_minutes=60\nother=".to_vec();
        full.resize(FILE_MAX, b'x');
        assert_eq!(load(&full), 60);
        full.push(b'x');
        assert_eq!(load(&full), 0);
    }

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
            assert_eq!(bitmap_blocks((size as usize).div_ceil(BLOCK)), expected);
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
        let extra = b"utc_offset_minutes=2\nunknown=3";
        assert_eq!(parse(extra), Err(E_INVAL));
        assert_eq!(load(extra), 2);
        for v in ["-721", "841", "", "9x", "32768", "1\0"] {
            let line = format!("utc_offset_minutes={v}");
            assert_eq!(parse(line.as_bytes()), Err(E_INVAL));
            assert_eq!(load(line.as_bytes()), 0);
        }
        assert_eq!(parse(&[0; SETTINGS_MAX + 1]), Err(E_LIMIT));
        assert_eq!(parse(b"utc_offset_minutes=+60\r\n"), Ok(60));
    }
}
