//! The build record of AD18 (#63, docs/AD18-Packages.md, I116): what a local build (`build`,
//! AD17 T7) states about the image it made, and what `app_install` checks before it installs
//! the image and keeps the record beside it. `build` writes it with [`text`]; the kernel reads
//! it with [`record`], which refuses anything else, since the project's files come from the disk
//! and any process that may write the project. Pure: the callers read the files.
use crate::app;
use crate::sys::E_INVAL;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The record's name in a project and in an installed application's directory.
pub const NAME: &[u8] = b"Build.REC";
/// Bytes of a record at most.
pub const MAX: usize = 8192;
/// Sources a record lists at most: a checkpoint copies at most 32 files (AD8).
pub const SOURCES_MAX: usize = 32;
/// Files of the SDK's sysroot a record lists at most, and bytes of a path.
pub const DEPS_MAX: usize = 16;
pub const DEP_PATH_MAX: usize = 128;
/// Bytes of the `flags` line's text at most.
pub const FLAGS_MAX: usize = 1024;
/// The only target and ABI note version a record names (D15, AD8's `abi=1`).
pub const TARGET: &str = "x86_64-unknown-none";

/// A source file of a build: its name in the project, its size and its CRC-32.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Source<'a> {
    pub name: &'a [u8],
    pub size: u32,
    pub crc: u32,
}

/// Whether the project's file `name` may be a source: not a file a build or an install writes
/// (`App.ELF`, `App.TXT`, the records, the linker's output, an exported package), and under AD8's
/// name rule, since a record line holds no space. `build` records the files the compiler read
/// (its dep-info), which must all be such names.
pub fn is_source(name: &[u8]) -> bool {
    const MADE: [&[u8]; 7] = [
        b"App.ELF",
        b"App.TXT",
        NAME,
        b"Build.MAN",
        b"Build.SIG",
        b"Link.TMP",
        b"Deps.TMP",
    ];
    !MADE.contains(&name) && !name.ends_with(b".XFILE") && app::name(name).is_ok()
}

/// A build record, checked.
#[derive(Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub app: &'a [u8],
    pub version: u32,
    pub sources: Vec<Source<'a>>,
    pub image_size: u32,
    pub image_crc: u32,
}

/// The toolchain lines of a record from the SDK's `Manifest.TXT` (docs/AD17-SDK.md): `rustc`
/// and `wild` with the SHA-256 and size of `rustc.wasm` and `wild.wasm`, then a `dep` line for
/// each file of the sysroot (`core`, `alloc` and `compiler_builtins`) in the manifest's order.
/// The manifest's own checks are `klib::sdk`'s; this only copies its entries. `E_INVAL` when
/// it lacks the compiler, the linker or a sysroot file.
pub fn toolchain(sdk: &[u8]) -> Result<String, i64> {
    let text = core::str::from_utf8(sdk).map_err(|_| E_INVAL)?;
    let (mut tools, mut deps) = ([None, None], String::new());
    for l in text.lines().skip(1).filter(|l| !l.starts_with('#')) {
        let mut w = l.split(' ');
        let (Some(sha), Some(size), Some(path), None) = (w.next(), w.next(), w.next(), w.next())
        else {
            return Err(E_INVAL);
        };
        match path {
            "rustc.wasm" => tools[0] = Some(format!("rustc {sha} {size}\n")),
            "wild.wasm" => tools[1] = Some(format!("wild {sha} {size}\n")),
            p if p.starts_with("sysroot/") => deps += &format!("dep {p} {sha} {size}\n"),
            _ => {}
        }
    }
    match tools {
        [Some(r), Some(w)] if !deps.is_empty() => Ok(r + &w + &deps),
        _ => Err(E_INVAL),
    }
}

/// The record of a build of `app` at `version` by the command `flags`, with the toolchain lines
/// of [`toolchain`], the sources in ascending name order and the image's size and CRC-32. The
/// caller passes what it read; [`record`] checks the result.
pub fn text(
    app: &str,
    version: &str,
    flags: &str,
    tools: &str,
    sources: &[Source<'_>],
    image: (u32, u32),
) -> Vec<u8> {
    let mut t =
        format!("build 1\napp {app} {version}\ntarget {TARGET}\nabi 1\nflags {flags}\n{tools}");
    for s in sources {
        let name = core::str::from_utf8(s.name).unwrap_or("?");
        t += &format!("src {name} {} {:08x}\n", s.size, s.crc);
    }
    t += &format!("image {} {:08x}\n", image.0, image.1);
    t.into_bytes()
}

/// A decimal `u32` without sign or leading zero, as AD8's manifest writes them.
fn number(v: &str) -> Result<u32, i64> {
    let ok =
        !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) && (v == "0" || !v.starts_with('0'));
    v.parse().ok().filter(|_| ok).ok_or(E_INVAL)
}

/// `n` lowercase hex digits.
fn hex(v: &str, n: usize) -> bool {
    v.len() == n
        && v.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// An 8-digit lowercase CRC-32.
fn crc(v: &str) -> Result<u32, i64> {
    if !hex(v, 8) {
        return Err(E_INVAL);
    }
    u32::from_str_radix(v, 16).map_err(|_| E_INVAL)
}

/// A digest line's `<sha256> <size>`.
fn digest(w: &[&str]) -> Result<(), i64> {
    match w {
        [sha, size] if hex(sha, 64) => number(size).map(|_| ()),
        _ => Err(E_INVAL),
    }
}

/// A sysroot path of the SDK: `sysroot/` and names of the name rule separated by `/`.
fn dep_path(p: &str) -> bool {
    p.len() <= DEP_PATH_MAX
        && p.starts_with("sysroot/")
        && p.split('/').all(|n| app::name(n.as_bytes()).is_ok())
}

/// Reads a build record, version 1: exactly these lines, in this order, each ending in a line
/// feed, at most [`MAX`] bytes.
///
/// ```text
/// build 1
/// app <name> <version>
/// target x86_64-unknown-none
/// abi 1
/// flags <1 to 1024 bytes of printable ASCII>
/// rustc <sha256> <size>
/// wild <sha256> <size>
/// dep <sysroot path> <sha256> <size>     1 to 16 lines, paths in ascending byte order
/// src <name> <size> <crc32>              1 to 32 lines, names in ascending byte order: the
///                                         project's files the compiler read
/// image <size> <crc32>
/// ```
///
/// The name and version follow AD8's manifest rules; a source's name follows [`is_source`],
/// and `main.rs`, the crate root, is one of them. Sizes
/// are decimal `u32` without a leading zero, digests lowercase hex (64 digits for SHA-256, 8 for
/// CRC-32). Anything else is `E_INVAL`.
pub fn record(text: &[u8]) -> Result<Record<'_>, i64> {
    if text.len() > MAX || !text.ends_with(b"\n") {
        return Err(E_INVAL);
    }
    let text = core::str::from_utf8(text).map_err(|_| E_INVAL)?;
    if text
        .bytes()
        .any(|c| c != b'\n' && !(0x20..=0x7E).contains(&c))
    {
        return Err(E_INVAL);
    }
    let mut lines = text[..text.len() - 1].split('\n').peekable();
    if lines.next() != Some("build 1") {
        return Err(E_INVAL);
    }
    let (app, version) = match field(&mut lines, "app")?[..] {
        [a, v] => (a, number(v)?),
        _ => return Err(E_INVAL),
    };
    app::name(app.as_bytes())?;
    if version == 0
        || field(&mut lines, "target")? != [TARGET]
        || field(&mut lines, "abi")? != ["1"]
    {
        return Err(E_INVAL);
    }
    let flags = field(&mut lines, "flags")?.join(" ");
    if flags.is_empty() || flags.len() > FLAGS_MAX {
        return Err(E_INVAL);
    }
    digest(&field(&mut lines, "rustc")?)?;
    digest(&field(&mut lines, "wild")?)?;
    // The repeated lines: each kind in ascending order of its name, then the next kind.
    let mut deps: Vec<&str> = Vec::new();
    while lines.peek().is_some_and(|l| l.starts_with("dep ")) {
        let w = field(&mut lines, "dep")?;
        let [p, ref d @ ..] = w[..] else {
            return Err(E_INVAL);
        };
        if !dep_path(p) || deps.last().is_some_and(|&q| q >= p) || deps.len() == DEPS_MAX {
            return Err(E_INVAL);
        }
        digest(d)?;
        deps.push(p);
    }
    let mut sources: Vec<Source<'_>> = Vec::new();
    while lines.peek().is_some_and(|l| l.starts_with("src ")) {
        let [n, size, c] = field(&mut lines, "src")?[..] else {
            return Err(E_INVAL);
        };
        let n = n.as_bytes();
        let ordered = sources.last().is_none_or(|s| s.name < n);
        if !is_source(n) || !ordered || sources.len() == SOURCES_MAX {
            return Err(E_INVAL);
        }
        sources.push(Source {
            name: n,
            size: number(size)?,
            crc: crc(c)?,
        });
    }
    let image = match field(&mut lines, "image")?[..] {
        [size, c] => (number(size)?, crc(c)?),
        _ => return Err(E_INVAL),
    };
    let main = sources.iter().any(|s| s.name == b"main.rs");
    if lines.next().is_some() || deps.is_empty() || !main {
        return Err(E_INVAL);
    }
    Ok(Record {
        app: app.as_bytes(),
        version,
        sources,
        image_size: image.0,
        image_crc: image.1,
    })
}

/// The words after `key` and one space of the next line, which must start so.
fn field<'a>(lines: &mut impl Iterator<Item = &'a str>, key: &str) -> Result<Vec<&'a str>, i64> {
    let l = lines.next().ok_or(E_INVAL)?;
    let rest = l
        .strip_prefix(key)
        .and_then(|r| r.strip_prefix(' '))
        .ok_or(E_INVAL)?;
    Ok(rest.split(' ').collect())
}

impl Record<'_> {
    /// Whether the record names the manifest's application and version and the image's size
    /// and CRC-32. A record describes a native build ([`TARGET`]), so it binds no module.
    pub fn binds(&self, m: &app::Manifest<'_>, image: &[u8]) -> bool {
        m.runtime.is_none()
            && self.app == m.name
            && self.version == m.version
            && self.image_size as usize == image.len()
            && self.image_crc == crate::gpt::crc32(&[image])
    }

    /// Checks the record against what `app_install` installs: [`Record::binds`], and every source
    /// of the record is one of `files`, byte count and CRC-32 equal. Other files of the project
    /// (notes, a saved build log) are not part of the build. `E_INVAL` otherwise, so an image
    /// built from other sources than the project now holds is not installed under this record.
    pub fn check(
        &self,
        m: &app::Manifest<'_>,
        image: &[u8],
        files: &[(&[u8], &[u8])],
    ) -> Result<(), i64> {
        let found = |s: &Source<'_>| {
            files.iter().any(|&(n, d)| {
                n == s.name && d.len() == s.size as usize && crate::gpt::crc32(&[d]) == s.crc
            })
        };
        if self.binds(m, image) && self.sources.iter().all(found) {
            Ok(())
        } else {
            Err(E_INVAL)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::E_INVAL;

    const SDK: &str = "TempleOS SDK 1\n# rust-base abc\n\
        1111111111111111111111111111111111111111111111111111111111111111 4587 doc/Calls.TXT\n\
        2222222222222222222222222222222222222222222222222222222222222222 147095863 rustc.wasm\n\
        3333333333333333333333333333333333333333333333333333333333333333 443338 sysroot/lib/liballoc.rlib\n\
        4444444444444444444444444444444444444444444444444444444444444444 1535666 sysroot/lib/libcore.rlib\n\
        5555555555555555555555555555555555555555555555555555555555555555 23580 tos.rs\n\
        6666666666666666666666666666666666666666666666666666666666666666 9551125 wild.wasm\n";

    fn good(main: &[u8], tos: &[u8], image: &[u8]) -> Vec<u8> {
        let tools = toolchain(SDK.as_bytes()).unwrap();
        let src = |n: &'static [u8], d: &[u8]| Source {
            name: n,
            size: d.len() as u32,
            crc: crate::gpt::crc32(&[d]),
        };
        let image = (image.len() as u32, crate::gpt::crc32(&[image]));
        text(
            "Tally",
            "2",
            "rustc --edition 2024 -o App.a",
            &tools,
            &[src(b"main.rs", main), src(b"tos.rs", tos)],
            image,
        )
    }

    #[test]
    fn sources() {
        for good in [&b"main.rs"[..], b"greet.txt", b"Data.BIN", b"App.ELF.rs"] {
            assert!(is_source(good), "{good:?}");
        }
        for bad in [
            &b"App.ELF"[..],
            b"App.TXT",
            b"Deps.TMP",
            b"Build.REC",
            b"Build.MAN",
            b"Build.SIG",
            b"Link.TMP",
            b"Tally.XFILE",
            b"a b.rs",
            b".x",
        ] {
            assert!(!is_source(bad), "{bad:?}");
        }
    }

    #[test]
    fn toolchains() {
        let t = toolchain(SDK.as_bytes()).unwrap();
        assert_eq!(
            t,
            format!(
                "rustc {} 147095863\nwild {} 9551125\ndep sysroot/lib/liballoc.rlib {} 443338\n\
                     dep sysroot/lib/libcore.rlib {} 1535666\n",
                "2".repeat(64),
                "6".repeat(64),
                "3".repeat(64),
                "4".repeat(64)
            )
        );
        for drop in ["rustc.wasm", "wild.wasm", "sysroot/"] {
            let sdk: String = SDK
                .lines()
                .filter(|l| !l.contains(drop))
                .map(|l| format!("{l}\n"))
                .collect();
            assert_eq!(toolchain(sdk.as_bytes()), Err(E_INVAL), "{drop}");
        }
        assert_eq!(toolchain(b"TempleOS SDK 1\nab cd\n"), Err(E_INVAL));
    }

    #[test]
    fn records() {
        let r = good(b"fn main", b"tos", b"\x7fELF image");
        let rec = record(&r).unwrap();
        assert_eq!(
            (rec.app, rec.version, rec.image_size),
            (&b"Tally"[..], 2, 10)
        );
        assert_eq!(
            rec.sources.iter().map(|s| s.name).collect::<Vec<_>>(),
            [&b"main.rs"[..], b"tos.rs"]
        );
        // Every cut is refused.
        for n in 0..r.len() {
            assert_eq!(record(&r[..n]), Err(E_INVAL), "{n}");
        }
        let s = String::from_utf8(r.clone()).unwrap();
        let swap = |a: &str, b: &str| {
            assert!(s.contains(a), "{a}");
            s.replacen(a, b, 1)
        };
        for bad in [
            swap("build 1\n", "build 2\n"),
            swap("app Tally 2", "app Tally 0"),
            swap("app Tally 2", "app Tally 02"),
            swap("app Tally 2", "app ../x 2"),
            swap("app Tally 2", "app Tally 2 3"),
            swap("x86_64-unknown-none", "x86_64-unknown-linux-gnu"),
            swap("abi 1", "abi 2"),
            swap("flags rustc --edition 2024 -o App.a", "flags "),
            swap("flags rustc", &format!("flags {}", "x".repeat(FLAGS_MAX))),
            swap(
                &format!("rustc {}", "2".repeat(64)),
                &format!("rustc {}", "2".repeat(63)),
            ),
            swap(
                &format!("wild {}", "6".repeat(64)),
                &format!("wild {}", "A".repeat(64)),
            ),
            swap(
                "dep sysroot/lib/liballoc.rlib",
                "dep sysroot/../liballoc.rlib",
            ),
            swap("dep sysroot/lib/liballoc.rlib", "dep lib/liballoc.rlib"),
            swap("dep sysroot/lib/liballoc.rlib", "dep sysroot/lib/libz.rlib"), // order
            swap("src main.rs", "src a b.rs"),
            swap("src tos.rs", "src App.ELF"),
            swap("src tos.rs", "src x.XFILE"),
            swap("src main.rs", "src zz.rs"), // order, and no main.rs
            swap("src tos.rs", "src a.rs"),   // order
            swap("src main.rs 7", "src main.rs 07"),
            swap("image 10", "image 10 1"),
            swap("\nimage ", "\nimage 1 x\nimage "),
            swap("\nsrc main.rs", "\nextra 1\nsrc main.rs"),
            swap("abi 1\n", "abi 1\r\n"),
            swap("app Tally", "app\tTally"),
            s.clone() + "src x.rs 1 00000000\n",
            s.clone() + "\n",
        ] {
            assert_eq!(record(bad.as_bytes()), Err(E_INVAL), "{bad}");
        }
        // No dep line.
        let nodep: String = s
            .lines()
            .filter(|l| !l.starts_with("dep "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(record(nodep.as_bytes()), Err(E_INVAL));
        // Bounds: 32 sources and the record's size.
        let mut many = String::new();
        for i in 0..=SOURCES_MAX {
            many += &format!("src a{i:02}.rs 1 00000000\n");
        }
        let with = |srcs: &str| s.replace("src main.rs", &format!("{srcs}src main.rs"));
        let n = |k: usize| {
            many.lines()
                .take(k)
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        };
        assert!(record(with(&n(SOURCES_MAX - 2)).as_bytes()).is_ok());
        assert_eq!(record(with(&n(SOURCES_MAX - 1)).as_bytes()), Err(E_INVAL));
        assert_eq!(record(&[&r[..], &[b'#'; MAX]].concat()), Err(E_INVAL));
    }

    #[test]
    fn checks() {
        let (main, tos, image) = (&b"fn main"[..], &b"tos"[..], &b"\x7fELF image"[..]);
        let r = good(main, tos, image);
        let rec = record(&r).unwrap();
        let text = alloc::format!(
            "name=Tally\nabi=1\nversion=2\nsize=10\ncrc={:08x}\n",
            crate::gpt::crc32(&[image])
        );
        let m = app::manifest(text.as_bytes()).unwrap();
        let files: [(&[u8], &[u8]); 4] = [
            (b"tos.rs", tos),
            (b"App.TXT", b"x"),
            (b"main.rs", main),
            (b"a b.rs", b"not a source"),
        ];
        assert_eq!(rec.check(&m, image, &files), Ok(()));
        // Another image, a changed or missing source, another version; a file the build did not
        // read is no part of it.
        assert_eq!(rec.check(&m, b"\x7fELF imagf", &files), Err(E_INVAL));
        let changed: [(&[u8], &[u8]); 2] = [(b"tos.rs", tos), (b"main.rs", b"fn mainx")];
        assert_eq!(rec.check(&m, image, &changed), Err(E_INVAL));
        assert_eq!(rec.check(&m, image, &files[..2]), Err(E_INVAL));
        let extra: [(&[u8], &[u8]); 3] = [(b"tos.rs", tos), (b"main.rs", main), (b"util.rs", b"")];
        assert_eq!(rec.check(&m, image, &extra), Ok(()));
        let t3 = text.replace("version=2", "version=3");
        let v3 = app::manifest(t3.as_bytes()).unwrap();
        assert_eq!(rec.check(&v3, image, &files), Err(E_INVAL));
        let tm = text.replace("abi=1", "abi=wasi 2");
        let module = app::manifest(tm.as_bytes()).unwrap();
        assert_eq!(module.runtime, Some(2));
        assert!(rec.binds(&m, image) && !rec.binds(&module, image));
        let to = text.replace("Tally", "Other");
        let other = app::manifest(to.as_bytes()).unwrap();
        assert_eq!(rec.check(&other, image, &files), Err(E_INVAL));
    }
}
