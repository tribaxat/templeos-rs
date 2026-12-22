//! The `.XFILE` package of AD18 (#63, D27, docs/AD18-Packages.md, I116): one file that carries an
//! installed application with what reproduces it, made by `app_export` (call 52) and installed by
//! `app_install` with `INSTALL_PACKAGE`. Its bytes come from any writer of a project, so
//! [`unpack`] refuses anything but the exact format. Pure: the callers read and write the files.
//!
//! ```text
//! XFILE 1
//! member App.TXT <size>        then exactly <size> bytes
//! member App.ELF <size>        ... (`App.WASM` when the manifest declares a module, AD26.3)
//! member Icon.RAW 5120         optional 16 and 32 pixel RGBA rasters
//! member Build.REC <size>      optional, with the sources that follow it
//! member src/<name> <size>     the record's sources, in ascending name order
//! sha256 <64 lowercase hex digits over every byte before this line>
//! ```
use crate::sys::{E_INVAL, E_LIMIT, FILE_MAX};
use crate::{app, pkg};
use alloc::format;
use alloc::vec::Vec;

/// Bytes of a package at most: a file of the file service (X1).
pub const MAX: usize = FILE_MAX;
const MAGIC: &[u8] = b"XFILE 1\n";
/// Sources a package carries at most: its install's checkpoint holds them and the three other
/// members, within the 32 files a checkpoint copies and restores (AD8).
pub const SOURCES_MAX: usize = 29;
/// `sha256 `, 64 hex digits and a line feed.
const DIGEST_LINE: usize = 72;

/// A package's members, checked against its digest and its format; the manifest and the image
/// are AD8's to check, the record and sources `pkg::Record::check`'s.
#[derive(Debug, PartialEq, Eq)]
pub struct Package<'a> {
    pub manifest: &'a [u8],
    pub image: &'a [u8],
    pub icon: Option<&'a [u8]>,
    pub record: Option<&'a [u8]>,
    /// Each source's name, without `src/`, and its content.
    pub sources: Vec<(&'a [u8], &'a [u8])>,
}

impl<'a> Package<'a> {
    /// A source named Icon.RAW doubles as the artwork. The format forbids
    /// a second dedicated member with the same checkpoint name.
    pub fn artwork(&self) -> Option<&'a [u8]> {
        self.icon
            .or_else(|| {
                self.sources
                    .iter()
                    .find(|(n, _)| *n == app::ICON_FILE)
                    .map(|(_, d)| *d)
            })
            .filter(|data| data.len() == app::ICON_BYTES)
    }

    /// A source-bearing import checkpoints the exact installed artwork alongside
    /// the build inputs. An unreferenced member never becomes a project file.
    pub fn revision_files(&self, referenced: bool) -> Result<Vec<app::File<'a>>, i64> {
        let mut files = alloc::vec![
            (&b"App.TXT"[..], self.manifest),
            (&b"App.ELF"[..], self.image),
            (pkg::NAME, self.record.ok_or(E_INVAL)?)
        ];
        if referenced && let Some(icon) = self.icon {
            files.push((app::ICON_FILE, icon));
        }
        files.extend(self.sources.iter().copied());
        Ok(files)
    }
}

fn hex(d: &[u8]) -> alloc::string::String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// The package of `p`, sources in the order given (the caller sorts them). `E_LIMIT` past
/// [`MAX`] bytes or [`SOURCES_MAX`] sources.
pub fn pack(p: &Package<'_>) -> Result<Vec<u8>, i64> {
    if p.sources.len() + usize::from(p.icon.is_some()) > SOURCES_MAX
        || (p.icon.is_some() && p.sources.iter().any(|(n, _)| *n == app::ICON_FILE))
    {
        return Err(E_LIMIT); // `unpack` would refuse it
    }
    let mut out = MAGIC.to_vec();
    let mut add = |name: &[u8], data: &[u8]| {
        out.extend_from_slice(b"member ");
        out.extend_from_slice(name);
        out.extend_from_slice(format!(" {}\n", data.len()).as_bytes());
        out.extend_from_slice(data);
    };
    add(b"App.TXT", p.manifest);
    add(app::image_member(p.manifest), p.image);
    if let Some(data) = p.icon {
        add(app::ICON_FILE, data);
    }
    if let Some(r) = p.record {
        add(pkg::NAME, r);
        for (n, d) in &p.sources {
            add(&[b"src/", *n].concat(), d);
        }
    }
    let line = format!("sha256 {}\n", hex(&crate::update::sha256(&out)));
    out.extend_from_slice(line.as_bytes());
    if out.len() > MAX {
        Err(E_LIMIT)
    } else {
        Ok(out)
    }
}

/// A member's name, its content and the bytes after it.
type Member<'a> = (&'a [u8], &'a [u8], &'a [u8]);

/// The next member of `rest` named by `want` (or, with `None`, any `src/<name>`): its name and
/// content, and what follows it.
fn member<'a>(rest: &'a [u8], want: Option<&[u8]>) -> Result<Member<'a>, i64> {
    // `member `, a name of at most 41 bytes (`src/` and 37), a space and a size of at most 7 digits.
    let end = rest
        .iter()
        .take(64)
        .position(|&c| c == b'\n')
        .ok_or(E_INVAL)?;
    let head = core::str::from_utf8(&rest[..end]).map_err(|_| E_INVAL)?;
    let mut w = head.strip_prefix("member ").ok_or(E_INVAL)?.split(' ');
    let (Some(name), Some(size), None) = (w.next(), w.next(), w.next()) else {
        return Err(E_INVAL);
    };
    let ok = match want {
        Some(n) => name.as_bytes() == n,
        None => name
            .strip_prefix("src/")
            .is_some_and(|s| pkg::is_source(s.as_bytes())),
    };
    let digits = !size.is_empty()
        && size.bytes().all(|c| c.is_ascii_digit())
        && (size == "0" || !size.starts_with('0'));
    let size: usize = size.parse().ok().filter(|_| ok && digits).ok_or(E_INVAL)?;
    let body = rest
        .get(end + 1..)
        .and_then(|b| b.get(..size))
        .ok_or(E_INVAL)?;
    let name = name.strip_prefix("src/").unwrap_or(name);
    Ok((name.as_bytes(), body, &rest[end + 1 + size..]))
}

/// Reads a package: the magic line, `App.TXT`, the image (`app::image_member`), optionally `Build.REC` followed by its
/// sources in ascending name order (at most [`SOURCES_MAX`]), and the digest line over the rest,
/// at most [`MAX`] bytes. Anything else is `E_INVAL` (`E_LIMIT` past the bound).
pub fn unpack(bytes: &[u8]) -> Result<Package<'_>, i64> {
    if bytes.len() > MAX {
        return Err(E_LIMIT);
    }
    let cut = bytes.len().checked_sub(DIGEST_LINE).ok_or(E_INVAL)?;
    let (body, line) = bytes.split_at(cut);
    let digest = line
        .strip_prefix(b"sha256 ")
        .and_then(|d| d.strip_suffix(b"\n"));
    if digest != Some(hex(&crate::update::sha256(body)).as_bytes()) {
        return Err(E_INVAL);
    }
    let rest = body.strip_prefix(MAGIC).ok_or(E_INVAL)?;
    let (_, manifest, rest) = member(rest, Some(b"App.TXT"))?;
    let (_, image, mut rest) = member(rest, Some(app::image_member(manifest)))?;
    // The framing and digest remain mandatory even for an unusable raster.
    let has_icon = rest.starts_with(b"member Icon.RAW ");
    let icon = if has_icon {
        let (_, data, more) = member(rest, Some(app::ICON_FILE))?;
        rest = more;
        (data.len() == app::ICON_BYTES).then_some(data)
    } else {
        None
    };
    let (mut record, mut sources) = (None, Vec::new());
    if !rest.is_empty() {
        let (_, r, more) = member(rest, Some(pkg::NAME))?;
        (record, rest) = (Some(r), more);
        while !rest.is_empty() {
            let (n, d, more) = member(rest, None)?;
            if sources
                .last()
                .is_some_and(|&(m, _): &(&[u8], &[u8])| m >= n)
                || sources.len() + usize::from(has_icon) == SOURCES_MAX
                || (has_icon && n == app::ICON_FILE)
            {
                return Err(E_INVAL);
            }
            sources.push((n, d));
            rest = more;
        }
    }
    if manifest.len() > app::MANIFEST_MAX || record.is_some_and(|r| r.len() > pkg::MAX) {
        return Err(E_INVAL);
    }
    Ok(Package {
        manifest,
        image,
        icon,
        record,
        sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let p = Package {
            manifest: b"name=Tally\n",
            icon: None,
            image: b"\x7fELF\nmember x 1\n",
            record: Some(b"build 1\n"),
            sources: alloc::vec![(&b"main.rs"[..], &b"fn main"[..]), (b"tos.rs", b"")],
        };
        pack(&p).unwrap()
    }

    fn reseal(body: &[u8]) -> Vec<u8> {
        [
            body,
            format!("sha256 {}\n", hex(&crate::update::sha256(body))).as_bytes(),
        ]
        .concat()
    }

    #[test]
    fn gui34_revision_bound() {
        let names: Vec<_> = (0..SOURCES_MAX)
            .map(|i| format!("s{i:02}").into_bytes())
            .collect();
        let bytes = alloc::vec![7; app::ICON_BYTES];
        let mut p = Package {
            manifest: b"icon=Icon.RAW\n",
            image: b"elf",
            record: Some(b"record"),
            icon: Some(&bytes),
            sources: names.iter().map(|n| (n.as_slice(), &b"x"[..])).collect(),
        };
        assert_eq!(pack(&p), Err(E_LIMIT));
        p.sources.pop();
        let file = pack(&p).unwrap();
        let imported = unpack(&file).unwrap();
        let files = imported.revision_files(true).unwrap();
        assert_eq!(files.len(), 32);
        assert_eq!(files[3], (app::ICON_FILE, bytes.as_slice()));
        assert_eq!(imported.revision_files(false).unwrap().len(), 31);
    }

    #[test]
    fn gui34_icon_members() {
        for len in [0, app::ICON_BYTES - 1, app::ICON_BYTES, app::ICON_BYTES + 1] {
            let data = alloc::vec![123;len];
            let bytes = pack(&Package {
                manifest: b"icon=Icon.RAW\n",
                image: b"elf",
                icon: Some(&data),
                record: None,
                sources: Vec::new(),
            })
            .unwrap();
            let p = unpack(&bytes).unwrap();
            assert_eq!(p.icon, (len == app::ICON_BYTES).then_some(data.as_slice()));
            assert_eq!(p.image, b"elf");
            assert!(unpack(&bytes[..bytes.len() - 1]).is_err());
        }
    }

    #[test]
    fn round_trip() {
        let b = sample();
        assert!(b.starts_with(b"XFILE 1\nmember App.TXT 11\nname=Tally\nmember App.ELF 16\n"));
        let p = unpack(&b).unwrap();
        assert_eq!(
            (p.manifest, p.image, p.record),
            (
                &b"name=Tally\n"[..],
                &b"\x7fELF\nmember x 1\n"[..],
                Some(&b"build 1\n"[..])
            )
        );
        assert_eq!(
            p.sources,
            [
                (&b"main.rs"[..], &b"fn main"[..]),
                (&b"tos.rs"[..], &b""[..])
            ]
        );
        // Without a record there are no sources.
        let bare = pack(&Package {
            manifest: b"m",
            icon: None,
            image: b"i",
            record: None,
            sources: alloc::vec![(&b"x.rs"[..], &b""[..])],
        })
        .unwrap();
        let p = unpack(&bare).unwrap();
        assert_eq!((p.record, p.sources.len()), (None, 0));
        // Every cut and every changed byte is refused.
        for n in 0..b.len() {
            assert_eq!(unpack(&b[..n]), Err(E_INVAL), "cut {n}");
            let mut c = b.clone();
            c[n] ^= 1;
            assert!(unpack(&c).is_err(), "byte {n}");
        }
    }

    #[test]
    fn modules() {
        let file = |abi: &str| {
            pack(&Package {
                manifest: format!("name=lua\nabi={abi}\n").as_bytes(),
                image: b"\0asm",
                icon: None,
                record: None,
                sources: Vec::new(),
            })
            .unwrap()
        };
        let b = file("wasi 1");
        assert_eq!(unpack(&b).map(|p| p.image), Ok(&b"\0asm"[..]));
        // The member's name and the manifest must agree, both ways.
        for (b, from, to) in [
            (&b, "App.WASM", "App.ELF"),
            (&file("1"), "App.ELF", "App.WASM"),
        ] {
            let text = alloc::string::String::from_utf8_lossy(&b[..b.len() - DIGEST_LINE]);
            assert!(text.contains(from));
            assert_eq!(
                unpack(&reseal(text.replace(from, to).as_bytes())),
                Err(E_INVAL)
            );
        }
    }

    #[test]
    fn refusals() {
        let b = sample();
        let body = &b[..b.len() - DIGEST_LINE];
        let s = |a: &str, r: &str| {
            let t = alloc::string::String::from_utf8_lossy(body).replacen(a, r, 1);
            reseal(t.as_bytes())
        };
        for bad in [
            s("XFILE 1", "XFILE 2"),
            s("member App.TXT 11", "member App.ELF 11"),
            s("member App.TXT 11", "member App.TXT 011"),
            s("member App.TXT 11", "member App.TXT 12"),
            s("member App.TXT 11", "member  App.TXT 11"),
            s("member Build.REC", "member Other.REC"),
            s("member src/main.rs", "member src/../x.rs"),
            s("member src/main.rs", "member src/zz.rs"), // order
            s("member src/main.rs", "member main.rs"),
            reseal(&[body, b"member src/z.rs 0\nextra"].concat()),
        ] {
            assert_eq!(
                unpack(&bad),
                Err(E_INVAL),
                "{}",
                alloc::string::String::from_utf8_lossy(&bad)
            );
        }
        assert_eq!(unpack(&alloc::vec![0; MAX + 1]), Err(E_LIMIT));
        // At most 29 sources, so the install's checkpoint stays within 32 files.
        let names: Vec<Vec<u8>> = (0..=SOURCES_MAX)
            .map(|i| format!("s{i:02}.rs").into_bytes())
            .collect();
        let with = |n: usize| {
            let sources = names[..n].iter().map(|m| (&m[..], &b""[..])).collect();
            unpack(
                &pack(&Package {
                    manifest: b"m",
                    icon: None,
                    image: b"i",
                    record: Some(b"r"),
                    sources,
                })
                .unwrap(),
            )
            .map(|p| p.sources.len())
        };
        assert_eq!(with(SOURCES_MAX), Ok(SOURCES_MAX));
        // A 30th member, sealed by hand: `pack` would refuse it.
        let sources = names[..SOURCES_MAX]
            .iter()
            .map(|m| (&m[..], &b""[..]))
            .collect();
        let full = pack(&Package {
            manifest: b"m",
            icon: None,
            image: b"i",
            record: Some(b"r"),
            sources,
        })
        .unwrap();
        let more = reseal(&[&full[..full.len() - DIGEST_LINE], b"member s29.rs 0\n"].concat());
        assert_eq!(unpack(&more), Err(E_INVAL));
        let sources = names.iter().map(|m| (&m[..], &b""[..])).collect();
        assert_eq!(
            pack(&Package {
                manifest: b"m",
                icon: None,
                image: b"i",
                record: Some(b"r"),
                sources
            }),
            Err(E_LIMIT)
        );
        let big = Package {
            manifest: b"m",
            icon: None,
            image: &alloc::vec![0; MAX],
            record: None,
            sources: Vec::new(),
        };
        assert_eq!(pack(&big), Err(E_LIMIT));
    }
}
