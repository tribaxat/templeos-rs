//! The rule of GUI28's settings store (#379, decision I126, docs/AD12-Shell.md#settings-store-gui28):
//! one text file of `key=value` lines on drive C outside every workspace. The kernel reads it
//! at start-up, and the store's writer rewrites it whole through `set`. Reading never fails:
//! a missing, oversized or malformed file, a malformed line, or a value its key's rule refuses
//! gives the key's default. Writing refuses a key the store does not know and a value its rule
//! refuses, and leaves the file as it was.
use alloc::vec::Vec;

/// The file, outside every workspace.
pub const PATH: &[u8] = b"C:/Modern/Settings.TXT";
/// Bytes of the file at most. A longer file is read as empty.
pub const FILE_MAX: usize = 4096;
/// Bytes of a key at most: `a` to `z`, `0` to `9` and `_`.
pub const KEY_MAX: usize = 32;
/// Bytes of a value at most: printable ASCII, space included.
pub const VALUE_MAX: usize = 128;

/// GUI16's fixed offset of local time, in minutes east of UTC.
pub const UTC_OFFSET: &[u8] = b"utc_offset_minutes";

/// Why `set` refused a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The store does not know the key.
    Key,
    /// The key's rule refuses the value.
    Value,
    /// The new file would exceed `FILE_MAX`.
    Limit,
}

/// A key the store knows and the rule its value meets. A later row adds its settings here.
struct Known {
    key: &'static [u8],
    /// What a read returns when the file has no valid value; its own rule accepts it.
    default: &'static [u8],
    valid: fn(&[u8]) -> bool,
}

const KNOWN: &[Known] = &[Known {
    key: UTC_OFFSET,
    default: b"0",
    valid: |v| int(v, -720, 840).is_some(),
}];

fn known(key: &[u8]) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.key == key)
}

/// A decimal integer from `min` through `max`, with an optional sign.
pub fn int(value: &[u8], min: i64, max: i64) -> Option<i64> {
    core::str::from_utf8(value)
        .ok()?
        .parse::<i64>()
        .ok()
        .filter(|v| (min..=max).contains(v))
}

fn key_ok(key: &[u8]) -> bool {
    (1..=KEY_MAX).contains(&key.len())
        && key
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A value that `get` returns unchanged: printable, bounded and without spaces at either end,
/// which reading trims from the line.
fn value_ok(value: &[u8]) -> bool {
    value.len() <= VALUE_MAX
        && value.iter().all(|&b| (b' '..=b'~').contains(&b))
        && value.trim_ascii() == value
}

/// The well-formed lines of `file` as key and value, in order. An oversized file has none.
fn entries(file: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let file = if file.len() > FILE_MAX { &[][..] } else { file };
    file.split(|&b| b == b'\n').filter_map(|line| {
        let line = line.trim_ascii();
        let eq = line.iter().position(|&b| b == b'=')?;
        let (key, value) = (&line[..eq], &line[eq + 1..]);
        (key_ok(key) && value_ok(value)).then_some((key, value))
    })
}

/// The value of `key`'s first well-formed line, or `None` when there is none or its key's rule
/// refuses it, so the caller uses the default. A later line for the same key is never read.
pub fn get<'a>(file: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let value = entries(file).find(|(k, _)| *k == key)?.1;
    match known(key) {
        Some(k) if !(k.valid)(value) => None,
        _ => Some(value),
    }
}

/// What an application reads for `key` (`settings_read`): its value, or its default.
/// `Error::Key` for a key the store does not know.
pub fn read<'a>(file: &'a [u8], key: &[u8]) -> Result<&'a [u8], Error> {
    let k = known(key).ok_or(Error::Key)?;
    Ok(get(file, key).unwrap_or(k.default))
}

/// The file with `key` set to `value`. The first line of `key` takes the new value and its
/// later lines go; a key that had none is appended. Other well-formed lines keep their order,
/// including keys a later version knows; malformed lines go. An oversized file counts as empty.
pub fn set(file: &[u8], key: &[u8], value: &[u8]) -> Result<Vec<u8>, Error> {
    let rule = known(key).ok_or(Error::Key)?;
    if !value_ok(value) || !(rule.valid)(value) {
        return Err(Error::Value);
    }
    let mut out = Vec::new();
    let mut done = false;
    for (k, v) in entries(file) {
        if k == key {
            if done {
                continue;
            }
            done = true;
            line(&mut out, k, value);
        } else {
            line(&mut out, k, v);
        }
    }
    if !done {
        line(&mut out, key, value);
    }
    if out.len() > FILE_MAX {
        return Err(Error::Limit);
    }
    Ok(out)
}

fn line(out: &mut Vec<u8>, key: &[u8], value: &[u8]) {
    out.extend_from_slice(key);
    out.push(b'=');
    out.extend_from_slice(value);
    out.push(b'\n');
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::format;
    use std::vec;

    #[test]
    fn get_reads_the_first_line_of_a_key() {
        let file = b"other=x\r\n  utc_offset_minutes=330 \r\nutc_offset_minutes=60\n";
        assert_eq!(get(file, UTC_OFFSET), Some(&b"330"[..]));
        assert_eq!(get(file, b"other"), Some(&b"x"[..]));
        assert_eq!(get(file, b"missing"), None);
        assert_eq!(get(b"", UTC_OFFSET), None);
    }

    #[test]
    fn a_refused_first_value_gives_the_default() {
        // The first line wins even when its rule refuses it: a later line is never read.
        assert_eq!(
            get(b"utc_offset_minutes=900\nutc_offset_minutes=60", UTC_OFFSET),
            None
        );
        for v in [
            "",
            "abc",
            "-721",
            "841",
            "1.5",
            "0x10",
            "99999999999999999999",
        ] {
            let file = format!("utc_offset_minutes={v}");
            assert_eq!(get(file.as_bytes(), UTC_OFFSET), None, "{v}");
        }
        assert_eq!(
            get(b"utc_offset_minutes=+345", UTC_OFFSET),
            Some(&b"+345"[..])
        );
    }

    #[test]
    fn malformed_lines_and_files_are_skipped() {
        let file = b"# comment\nNoUpper=1\n=1\nno_equals\nbad\x01=1\nutc_offset_minutes=\x7f\nutc_offset_minutes=-60\n";
        assert_eq!(get(file, UTC_OFFSET), Some(&b"-60"[..]));
        let long_key = format!("{}=1", "k".repeat(KEY_MAX + 1));
        assert_eq!(get(long_key.as_bytes(), &[b'k'; KEY_MAX + 1]), None);
        let long_value = format!("k={}", "v".repeat(VALUE_MAX + 1));
        assert_eq!(get(long_value.as_bytes(), b"k"), None);
        let mut oversized = b"utc_offset_minutes=60\n".to_vec();
        oversized.resize(FILE_MAX + 1, b' ');
        assert_eq!(get(&oversized, UTC_OFFSET), None);
        assert_eq!(get(&oversized[..FILE_MAX], UTC_OFFSET), Some(&b"60"[..]));
        assert_eq!(get(&[0xff, b'\n', 0x80], UTC_OFFSET), None);
    }

    #[test]
    fn set_replaces_appends_and_keeps_other_keys() {
        assert_eq!(
            set(b"", UTC_OFFSET, b"60").unwrap(),
            b"utc_offset_minutes=60\n"
        );
        let file = b"later_key=keep me\r\nutc_offset_minutes=1\n# gone\nutc_offset_minutes=2\nz=9";
        let out = set(file, UTC_OFFSET, b"-120").unwrap();
        assert_eq!(out, b"later_key=keep me\nutc_offset_minutes=-120\nz=9\n");
        assert_eq!(get(&out, UTC_OFFSET), Some(&b"-120"[..]));
        assert_eq!(set(&out, UTC_OFFSET, b"-120").unwrap(), out);
        // A refused first line is replaced too, so the new value is the one read.
        let out = set(b"utc_offset_minutes=bad\n", UTC_OFFSET, b"0").unwrap();
        assert_eq!(get(&out, UTC_OFFSET), Some(&b"0"[..]));
    }

    #[test]
    fn set_refuses_unknown_keys_and_bad_values() {
        let file = b"utc_offset_minutes=60\n";
        assert_eq!(set(file, b"later_key", b"1"), Err(Error::Key));
        assert_eq!(set(file, b"Utc_offset_minutes", b"1"), Err(Error::Key));
        for v in [&b"841"[..], b"x", b"", b" 60", b"60 ", b"6\n0", b"6=0\nz"] {
            assert_eq!(set(file, UTC_OFFSET, v), Err(Error::Value), "{v:?}");
        }
    }

    #[test]
    fn set_starts_over_on_an_oversized_file_and_refuses_one_too_long() {
        let mut oversized = b"keep=1\n".to_vec();
        oversized.resize(FILE_MAX + 1, b'x');
        assert_eq!(
            set(&oversized, UTC_OFFSET, b"5").unwrap(),
            b"utc_offset_minutes=5\n"
        );
        // Unknown keys fill the file to its last byte; the new line no longer fits.
        let mut full = vec![];
        let mut n = 0;
        while full.len() + 12 <= FILE_MAX {
            full.extend_from_slice(format!("k{n:05}=12345\n").as_bytes());
            n += 1;
        }
        assert!(get(&full, b"k00000").is_some());
        assert_eq!(set(&full, UTC_OFFSET, b"5"), Err(Error::Limit));
    }

    #[test]
    fn read_gives_the_value_or_the_default_and_refuses_unknown_keys() {
        assert_eq!(read(b"utc_offset_minutes=60", UTC_OFFSET), Ok(&b"60"[..]));
        assert_eq!(read(b"utc_offset_minutes=9999", UTC_OFFSET), Ok(&b"0"[..]));
        assert_eq!(read(b"", UTC_OFFSET), Ok(&b"0"[..]));
        assert_eq!(read(b"theme=dark", b"theme"), Err(Error::Key));
        for k in KNOWN {
            assert!((k.valid)(k.default) && value_ok(k.default) && key_ok(k.key));
        }
    }

    #[test]
    fn every_written_file_reads_back() {
        let mut file = b"a=1\nutc_offset_minutes=3\nb=2\n".to_vec();
        for v in -720..=840 {
            if v % 97 != 0 {
                continue;
            }
            let s = format!("{v}");
            file = set(&file, UTC_OFFSET, s.as_bytes()).unwrap();
            assert!(file.len() <= FILE_MAX);
            assert_eq!(get(&file, UTC_OFFSET), Some(s.as_bytes()));
            assert_eq!(get(&file, b"a"), Some(&b"1"[..]));
            assert_eq!(get(&file, b"b"), Some(&b"2"[..]));
        }
    }
}
