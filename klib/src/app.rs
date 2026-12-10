//! The rules of the AD7 application services (#41) that need no hardware: which names the file
//! service admits, and the diagnostic record `diagnose` takes. docs/AD7-Services.md is the
//! specification; the call numbers and errors are in `sys`.
use crate::sys::E_INVAL;
use alloc::format;
use alloc::string::String;

/// Bytes of a file name: RedSea's 38-byte name field less its NUL (`CDIR_FILENAME_LEN`).
pub const NAME_MAX: usize = 37;

/// Whether `c` may appear in a file name or a diagnostic's source path.
fn plain(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
}

/// Checks a name the file service is given: 1 to 37 bytes of `A-Z a-z 0-9 _ . -`, not starting
/// with a dot and not ending in `.Z` in either case. One name, no directory: no separator,
/// drive, `..`, wildcard or `~` can reach a file outside the service's directory, and no name
/// selects the `.Z` compression of `klib::dsk`. `E_INVAL` otherwise.
pub fn name(n: &[u8]) -> Result<(), i64> {
    let ok = (1..=NAME_MAX).contains(&n.len())
        && n[0] != b'.'
        && n.iter().all(|&c| plain(c))
        && !(n.len() >= 2 && n[n.len() - 2..].eq_ignore_ascii_case(b".z"));
    if ok { Ok(()) } else { Err(E_INVAL) }
}

/// The version of the diagnostic record.
pub const DIAG_VERSION: u32 = 1;
/// Bytes before the source path: version, level, line and column as `u32`, then the path's and
/// the text's lengths as `u16`.
pub const DIAG_HEADER: usize = 20;
/// Bytes of the source path at most.
pub const DIAG_FILE_MAX: usize = 128;
/// Bytes of the text at most.
pub const DIAG_TEXT_MAX: usize = 256;

/// A diagnostic record an application gives `diagnose`, checked.
#[derive(Debug, PartialEq, Eq)]
pub struct Diag<'a> {
    /// `info`, `warning` or `error`, the AD2 levels.
    pub level: &'static str,
    /// 1-based; 0 when unknown.
    pub line: u32,
    /// 1-based; 0 when unknown.
    pub column: u32,
    pub file: &'a [u8],
    pub text: &'a [u8],
}

/// Reads a diagnostic record, version 1, all little-endian: `version: u32` (1), `level: u32`
/// (0 info, 1 warning, 2 error), `line: u32`, `column: u32`, `file_len: u16`, `text_len: u16`,
/// then the source path and the text, exactly filling `rec`. The path is 1 to 128 bytes of
/// `A-Z a-z 0-9 _ . - /`; the text is 1 to 256 printable ASCII bytes (0x20 to 0x7E). Anything
/// else is `E_INVAL`. The path is data: nothing opens it.
pub fn diag(rec: &[u8]) -> Result<Diag<'_>, i64> {
    let (head, rest) = rec.split_at_checked(DIAG_HEADER).ok_or(E_INVAL)?;
    let u32_at = |o: usize| u32::from_le_bytes([head[o], head[o + 1], head[o + 2], head[o + 3]]);
    let u16_at = |o: usize| u16::from_le_bytes([head[o], head[o + 1]]) as usize;
    let level = match (u32_at(0), u32_at(4)) {
        (DIAG_VERSION, 0) => "info",
        (DIAG_VERSION, 1) => "warning",
        (DIAG_VERSION, 2) => "error",
        _ => return Err(E_INVAL),
    };
    let (flen, tlen) = (u16_at(16), u16_at(18));
    if rest.len() != flen + tlen {
        return Err(E_INVAL);
    }
    let (file, text) = rest.split_at(flen);
    let file_ok =
        (1..=DIAG_FILE_MAX).contains(&flen) && file.iter().all(|&c| plain(c) || c == b'/');
    let text_ok =
        (1..=DIAG_TEXT_MAX).contains(&tlen) && text.iter().all(|c| (0x20..=0x7E).contains(c));
    if !file_ok || !text_ok {
        return Err(E_INVAL);
    }
    Ok(Diag {
        level,
        line: u32_at(8),
        column: u32_at(12),
        file,
        text,
    })
}

impl Diag<'_> {
    /// The AD2 message of process `pid`'s diagnostic: `proc <pid> <file>:<line>:<column>: <text>`,
    /// at most 432 bytes, within the event's 512. Every byte is printable ASCII, as `diag` checked.
    pub fn message(&self, pid: u32) -> String {
        let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        format!(
            "proc {pid} {}:{}:{}: {}",
            s(self.file),
            self.line,
            self.column,
            s(self.text)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn names() {
        for good in [
            &b"a"[..],
            b"Notes.TXT",
            b"x-1_2.bin",
            &[b'a'; NAME_MAX],
            b"Z",
            b"a.Zz",
            b"A.z.TXT",
        ] {
            assert_eq!(name(good), Ok(()), "{good:?}");
        }
        for bad in [
            &b""[..],
            &[b'a'; NAME_MAX + 1],
            b".",
            b"..",
            b".hidden",
            b"a/b",
            b"../a",
            b"C:a",
            b"/a",
            b"a b",
            b"a*",
            b"a?",
            b"~",
            b"a\0",
            b"x.Z",
            b"x.z",
            b"A.z",
            b"TXT.DD.Z",
            b"\xC3\xA9",
        ] {
            assert_eq!(name(bad), Err(E_INVAL), "{bad:?}");
        }
    }

    fn rec(version: u32, level: u32, file: &[u8], text: &[u8]) -> Vec<u8> {
        let mut r = Vec::new();
        for v in [version, level, 12, 5] {
            r.extend_from_slice(&v.to_le_bytes());
        }
        r.extend_from_slice(&(file.len() as u16).to_le_bytes());
        r.extend_from_slice(&(text.len() as u16).to_le_bytes());
        r.extend_from_slice(file);
        r.extend_from_slice(text);
        r
    }

    #[test]
    fn diagnostics() {
        let r = rec(1, 2, b"src/main.rs", b"index out of bounds");
        let d = diag(&r).unwrap();
        assert_eq!((d.level, d.line, d.column), ("error", 12, 5));
        assert_eq!(d.message(7), "proc 7 src/main.rs:12:5: index out of bounds");
        assert_eq!(diag(&rec(1, 0, b"a", b"b")).unwrap().level, "info");
        assert_eq!(diag(&rec(1, 1, b"a", b"b")).unwrap().level, "warning");
        assert_eq!(diag(&rec(1, 1, b"a", b" ~")).unwrap().text, b" ~"); // 0x20 and 0x7E
        let longest = rec(1, 2, &[b'f'; DIAG_FILE_MAX], &[b'~'; DIAG_TEXT_MAX]);
        assert!(diag(&longest).unwrap().message(u32::MAX).len() <= 432);
        for bad in [
            rec(2, 0, b"a", b"b"),
            rec(1, 3, b"a", b"b"),
            rec(1, 0, b"", b"b"),
            rec(1, 0, b"a", b""),
            rec(1, 0, &[b'f'; DIAG_FILE_MAX + 1], b"b"),
            rec(1, 0, b"a", &[b'x'; DIAG_TEXT_MAX + 1]),
            rec(1, 0, b"a b", b"c"),
            rec(1, 0, b"a:1", b"c"),
            rec(1, 0, b"a", b"tab\there"),
            rec(1, 0, b"a", b"line\n"),
            rec(1, 0, b"a", b"\xC3\xA9"),
            rec(1, 0, b"a", b"\x1F"),
            rec(1, 0, b"a", b"\x7F"),
        ] {
            assert_eq!(diag(&bad), Err(E_INVAL));
        }
        // The lengths must fill the record exactly; every cut is refused.
        let r = rec(1, 0, b"ab", b"cd");
        for n in 0..r.len() {
            assert_eq!(diag(&r[..n]), Err(E_INVAL), "{n}");
        }
        let mut long = r.clone();
        long.push(b'e');
        assert_eq!(diag(&long), Err(E_INVAL));
    }
}
