//! The AD17 SDK volume's manifest (docs/AD17-SDK.md, decision I101): the format
//! `tools/scripts/mksdk.py` writes as `Manifest.TXT` at the volume's root, and the check of
//! one file against its entry with `sha2` (D21). Pure: the caller reads the drive.
//!
//! The manifest is LF-separated text: the line [`MAGIC`], then any number of comment lines
//! starting with `#` (the pins), then one line per file, `<sha256 hex> <size> <path>`, in
//! strictly ascending byte order of the path. A path is relative to the volume's root, its
//! components separated by `/`, each a RedSea file name of `A-Z a-z 0-9 _ . -`.
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

/// The manifest's file name at the volume's root; it does not list itself.
pub const MANIFEST: &[u8] = b"Manifest.TXT";
pub const MAGIC: &[u8] = b"TempleOS SDK 1";
pub const MANIFEST_MAX: usize = 64 * 1024;
pub const ENTRIES_MAX: usize = 1024;
/// `CDIR_FILENAME_LEN` less its terminator.
pub const NAME_MAX: usize = 37;
pub const PATH_MAX: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub sha: [u8; 32],
    pub size: u64,
    pub path: &'a [u8],
}

/// Why a manifest was refused: the 1-based line, 0 for the whole text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bad(pub usize);

/// Why a file failed its entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Missing,
    /// The size on the drive.
    Size(u64),
    Digest,
    Io,
}

fn name_ok(n: &[u8]) -> bool {
    (1..=NAME_MAX).contains(&n.len())
        && n != b"."
        && n != b".."
        && n.iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

fn hex32(s: &[u8]) -> Option<[u8; 32]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if s.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (o, p) in out.iter_mut().zip(s.as_chunks::<2>().0) {
        *o = digit(p[0])? << 4 | digit(p[1])?;
    }
    Some(out)
}

fn entry(line: &[u8]) -> Option<Entry<'_>> {
    let mut f = line.splitn(3, |&c| c == b' ');
    let sha = hex32(f.next()?)?;
    let size = f.next()?;
    let path = f.next()?;
    // Decimal without a sign or a leading zero, so one size has one spelling.
    if size.is_empty() || size.len() > 19 || (size[0] == b'0' && size.len() > 1) {
        return None;
    }
    let size = size.iter().try_fold(0u64, |v, &c| {
        c.is_ascii_digit().then(|| v * 10 + u64::from(c - b'0'))
    })?;
    (path_ok(path) && path != MANIFEST).then_some(Entry { sha, size, path })
}

/// Whether `p` spells a path of the volume: at most [`PATH_MAX`] bytes of RedSea names
/// separated by single `/`, none `.` or `..`, so it names nothing above the root and holds no
/// wildcard. The file service's `OPEN_SDK` opens only such a path (T6, docs/AD17-WASI.md).
pub fn path_ok(p: &[u8]) -> bool {
    p.len() <= PATH_MAX && p.split(|&c| c == b'/').all(name_ok)
}

/// The entries of a manifest, refused whole at its first bad line.
pub fn parse(m: &[u8]) -> Result<Vec<Entry<'_>>, Bad> {
    if m.len() > MANIFEST_MAX || !m.ends_with(b"\n") {
        return Err(Bad(0));
    }
    let mut lines = m[..m.len() - 1].split(|&c| c == b'\n');
    if lines.next() != Some(MAGIC) {
        return Err(Bad(1));
    }
    let mut out: Vec<Entry> = Vec::new();
    for (i, line) in lines.enumerate() {
        let no = i + 2;
        if line.first() == Some(&b'#') && out.is_empty() {
            continue;
        }
        let e = entry(line).ok_or(Bad(no))?;
        if out.last().is_some_and(|l| l.path >= e.path) || out.len() == ENTRIES_MAX {
            return Err(Bad(no));
        }
        out.try_reserve(1).map_err(|_| Bad(no))?;
        out.push(e);
    }
    Ok(out)
}

/// Checks one file against its entry: `size` is the file's size on the drive (`None`: no
/// such file), and `read(off, buf)` fills `buf` with the file's bytes at `off`, in pieces of
/// at most `buf.len()` bytes.
pub fn check(
    e: &Entry,
    size: Option<u64>,
    buf: &mut [u8],
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<(), Fault> {
    let size = size.ok_or(Fault::Missing)?;
    if size != e.size {
        return Err(Fault::Size(size));
    }
    if buf.is_empty() {
        return Err(Fault::Io);
    }
    let mut h = Sha256::new();
    let mut off = 0;
    while off < size {
        let n = (size - off).min(buf.len() as u64) as usize;
        if !read(off, &mut buf[..n]) {
            return Err(Fault::Io);
        }
        h.update(&buf[..n]);
        off += n as u64;
    }
    if <[u8; 32]>::from(h.finalize()) == e.sha {
        Ok(())
    } else {
        Err(Fault::Digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn m(lines: &[&str]) -> Vec<u8> {
        let mut s = format!("{}\n", core::str::from_utf8(MAGIC).unwrap());
        for l in lines {
            s += l;
            s += "\n";
        }
        s.into_bytes()
    }

    #[test]
    fn parses_pins_and_entries() {
        let t = m(&[
            "# rustc nightly-2026-10-19",
            &format!("{ABC} 3 a/b.rs"),
            &format!("{ABC} 0 rustc.wasm"),
        ]);
        let es = parse(&t).unwrap();
        assert_eq!(es.len(), 2);
        assert_eq!(es[0].path, b"a/b.rs");
        assert_eq!(es[0].size, 3);
        assert_eq!(es[0].sha[0], 0xba);
        assert_eq!(es[1].size, 0);
    }

    #[test]
    fn refuses_bad_lines() {
        let line = |l: &str| parse(&m(&[l])).map(|v| v.len());
        for l in [
            format!("{} 3 a", &ABC[..63]),
            format!("{} 3 a", ABC.to_uppercase()),
            format!("{ABC} 03 a"),
            format!("{ABC} -3 a"),
            format!("{ABC} 3"),
            format!("{ABC} 3 /a"),
            format!("{ABC} 3 a//b"),
            format!("{ABC} 3 a/../b"),
            format!("{ABC} 3 a b"),
            format!("{ABC} 3 Manifest.TXT"),
            format!("{ABC} 3 {}", "x".repeat(38)),
            format!("{ABC} 99999999999999999999 a"),
            "".into(),
        ] {
            assert_eq!(line(&l), Err(Bad(2)), "{l}");
        }
        // Unsorted, duplicated, a comment after an entry, no magic, no final LF.
        let e = |p: &str| format!("{ABC} 1 {p}");
        assert_eq!(parse(&m(&[&e("b"), &e("a")])), Err(Bad(3)));
        assert_eq!(parse(&m(&[&e("a"), &e("a")])), Err(Bad(3)));
        assert_eq!(parse(&m(&[&e("a"), "# late"])), Err(Bad(3)));
        assert_eq!(parse(b"TempleOS SDK 2\n"), Err(Bad(1)));
        assert_eq!(parse(&m(&[&e("a")])[..80]), Err(Bad(0)));
        assert_eq!(parse(&m(&[])), Ok(Vec::new()));
    }

    #[test]
    fn spells_paths() {
        for p in ["Manifest.TXT", "sysroot/lib/x.rlib", "a"] {
            assert!(path_ok(p.as_bytes()), "{p}");
        }
        let long = "x/".repeat(126) + "xyz";
        assert!(path_ok(long.as_bytes()) && !path_ok((long + "w").as_bytes()));
        for p in [
            "", "/a", "a/", "a//b", "../a", "a/./b", "a*", "a?b", "a b", "C:a", "a\\b",
        ] {
            assert!(!path_ok(p.as_bytes()), "{p}");
        }
    }

    #[test]
    fn checks_size_digest_and_reads() {
        let t = m(&[&format!("{ABC} 3 abc")]);
        let e = parse(&t).unwrap()[0];
        let read = |off: u64, b: &mut [u8]| {
            b.copy_from_slice(&b"abc"[off as usize..off as usize + b.len()]);
            true
        };
        // Pieces of one byte, as a small buffer reads.
        assert_eq!(check(&e, Some(3), &mut [0; 1], read), Ok(()));
        assert_eq!(check(&e, Some(3), &mut [0; 64], read), Ok(()));
        assert_eq!(check(&e, None, &mut [0; 64], read), Err(Fault::Missing));
        assert_eq!(check(&e, Some(4), &mut [0; 64], read), Err(Fault::Size(4)));
        assert_eq!(check(&e, Some(3), &mut [], read), Err(Fault::Io));
        assert_eq!(
            check(&e, Some(3), &mut [0; 2], |_, _| false),
            Err(Fault::Io)
        );
        let other = |_: u64, b: &mut [u8]| {
            b.fill(b'x');
            true
        };
        assert_eq!(check(&e, Some(3), &mut [0; 8], other), Err(Fault::Digest));
    }
}
