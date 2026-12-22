//! The rules of the AD7 application services (#41) that need no hardware: which names the file
//! service admits, and the diagnostic record `diagnose` takes. docs/AD7-Services.md is the
//! specification; the call numbers and errors are in `sys`.
use crate::sys::E_INVAL;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Bytes of a file name: RedSea's 38-byte name field less its NUL (`CDIR_FILENAME_LEN`).
pub const NAME_MAX: usize = 37;

/// Check the clock at publication, after staging. Only guarded operations use this.
pub fn approval_valid(now: Option<u64>, deadline: u64) -> bool {
    now.is_some_and(|t| t < deadline)
}

/// Whether `c` may appear in a file name or a diagnostic's source path.
fn plain(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')
}

/// Checks an application's or a project's name, or a name the file service is given: 1 to 37
/// bytes of `A-Z a-z 0-9 _ . -`, not starting with a dot and not ending in `.Z` in either case.
/// One name, no directory: no separator, drive, `..`, wildcard or `~` can reach a file outside
/// the service's directory, and no name selects the `.Z` compression of `klib::dsk`. `E_INVAL`
/// otherwise.
pub fn name(n: &[u8]) -> Result<(), i64> {
    file(n)?;
    if n.contains(&b' ') {
        Err(E_INVAL)
    } else {
        Ok(())
    }
}

/// The launcher's directory scan bound, before the panel's shorter display limit.
pub const APP_DIRS: usize = 64;

/// Filter and sort the launcher's names in place. Call 55 gets the same names before
/// panel truncation or synthetic entries. Never return a partial catalogue on overflow.
pub fn catalogue(
    names: &mut Vec<Vec<u8>>,
    mut installed: impl FnMut(&[u8]) -> bool,
) -> Result<Vec<u8>, i64> {
    let overflow = names.len() > APP_DIRS;
    names.retain(|n| name(n).is_ok() && installed(n));
    names.sort_unstable();
    names.dedup();
    if overflow {
        return Err(crate::sys::E_LIMIT);
    }
    let mut out = Vec::new();
    for n in names {
        out.extend_from_slice(n);
        out.push(0);
    }
    Ok(out)
}

/// Checks a file's name (AD10): as `name`, and spaces are admitted inside it, not at its start
/// or end, where `DirNameAbs` would strip them. Applications and projects keep `name`.
pub fn file(n: &[u8]) -> Result<(), i64> {
    let ok = (1..=NAME_MAX).contains(&n.len())
        && n[0] != b'.'
        && n[0] != b' '
        && n[n.len() - 1] != b' '
        && n.iter().all(|&c| plain(c) || c == b' ')
        && !(n.len() >= 2 && n[n.len() - 2..].eq_ignore_ascii_case(b".z"));
    if ok { Ok(()) } else { Err(E_INVAL) }
}

/// Keep the AD8 byte budget, including for batch requests.
pub const PATH_MAX: usize = 2 * NAME_MAX + 1;

/// A project and up to seven more components. No normalization at the syscall boundary.
pub fn path(p: &[u8]) -> Result<(), i64> {
    if p.len() > PATH_MAX {
        return Err(E_INVAL);
    }
    for (i, part) in p.split(|&c| c == b'/').enumerate() {
        if i >= 8 {
            return Err(E_INVAL);
        }
        if i == 0 && part.len() != p.len() {
            name(part)?;
        } else {
            file(part)?;
        }
    }
    Ok(())
}

/// A tree may not contain its own destination. Compare whole components.
pub fn transfer(from: &[u8], to: &[u8], folder: bool) -> Result<(), i64> {
    path(from)?;
    if folder {
        directory(to)?;
    } else {
        path(to)?;
    }
    if from == to
        || to
            .strip_prefix(from)
            .is_some_and(|tail| tail.starts_with(b"/"))
    {
        return Err(E_INVAL);
    }
    Ok(())
}

/// Only top-level directories are projects.
pub fn directory(p: &[u8]) -> Result<(), i64> {
    if p.contains(&b'/') { path(p) } else { name(p) }
}

/// One kind's records of a `dir_list` reply (call 23), appended to `out`: a kind byte, the name
/// and a NUL for each of `names` the service admits under `dir` (empty, or ending in `/`).
/// `names` are raw disk names, of which at most `limit` are read. `E_LIMIT` past `limit` names
/// or once the admitted records pass `cap` bytes.
pub fn list_entries(
    out: &mut Vec<u8>,
    dir: &[u8],
    names: &[Vec<u8>],
    dirs: bool,
    limit: usize,
    cap: u64,
) -> Result<(), i64> {
    // Not `cap / 3`: a name that is not listed takes no room in the reply.
    if names.len() > limit {
        return Err(crate::sys::E_LIMIT);
    }
    for n in names {
        // A disk entry must be one name and reachable by its full service path.
        if n.contains(&b'/') {
            continue;
        }
        let child = [dir, n].concat();
        let valid = if dirs {
            directory(&child)
        } else {
            path(&child)
        };
        if valid.is_ok() {
            out.push(if dirs { b'd' } else { b'f' });
            out.extend_from_slice(n);
            out.push(0);
        }
        if out.len() as u64 > cap {
            return Err(crate::sys::E_LIMIT); // nothing more is kept than `cap` allows
        }
    }
    Ok(())
}

/// Files one `files_write` call (40, I93) writes at most.
pub const FILES_MAX: usize = 8;
/// Bytes of their contents together, at most; with the paths and lengths the request is at
/// most `FILES_REQUEST_MAX`.
pub const FILES_BYTES: usize = 1 << 20;
pub const FILES_REQUEST_MAX: usize = FILES_BYTES + FILES_MAX * (6 + PATH_MAX);

/// A file of a `files_write` request: its path and its content.
pub type File<'a> = (&'a [u8], &'a [u8]);

/// A `files_write` request: per file its path's length (2 bytes) and its content's (4 bytes),
/// little-endian, then the path and the content.
pub fn files_request(files: &[(&[u8], &[u8])]) -> alloc::vec::Vec<u8> {
    let mut r = alloc::vec::Vec::new();
    for (p, d) in files {
        r.extend_from_slice(&(p.len() as u16).to_le_bytes());
        r.extend_from_slice(&(d.len() as u32).to_le_bytes());
        r.extend_from_slice(p);
        r.extend_from_slice(d);
    }
    r
}

/// The files of a `files_write` request, each path checked (`path`) and named once in any
/// case: 1 to `FILES_MAX` files of `FILES_BYTES` together. `E_INVAL` for a malformed request,
/// `E_LIMIT` past a bound.
pub fn files(mut req: &[u8]) -> Result<alloc::vec::Vec<File<'_>>, i64> {
    let mut v: alloc::vec::Vec<File<'_>> = alloc::vec::Vec::new();
    let mut total = 0usize;
    while !req.is_empty() {
        if v.len() == FILES_MAX {
            return Err(crate::sys::E_LIMIT);
        }
        let (Some(pl), Some(dl)) = (req.get(..2), req.get(2..6)) else {
            return Err(E_INVAL);
        };
        let pl = u16::from_le_bytes([pl[0], pl[1]]) as usize;
        let dl = u32::from_le_bytes([dl[0], dl[1], dl[2], dl[3]]) as usize;
        total = total.saturating_add(dl);
        if total > FILES_BYTES {
            return Err(crate::sys::E_LIMIT);
        }
        let p = req.get(6..6 + pl).ok_or(E_INVAL)?;
        let d = req.get(6 + pl..6 + pl + dl).ok_or(E_INVAL)?;
        path(p)?;
        if v.iter().any(|(q, _)| q.eq_ignore_ascii_case(p)) {
            return Err(E_INVAL);
        }
        v.push((p, d));
        req = &req[6 + pl + dl..];
    }
    if v.is_empty() { Err(E_INVAL) } else { Ok(v) }
}

/// Bytes of an application manifest at most.
pub const MANIFEST_MAX: usize = 256;
/// Bytes of an installed application's source record at most; version 1 takes at most 107.
pub const SOURCE_MAX: usize = 256;

/// The source record `app_install` keeps beside the installed manifest (AD25, I113): the line
/// `source 1`, then `project <name>`, the project the install read its manifest from, then
/// where the image came from: `image project` (the project's own `App.ELF`, `index` 0) or
/// `image boot <index>` (an image of `/Modern/Run.TXT`, not built from the project in the
/// guest). With a build record (AD18, `klib::pkg`) a fourth line follows, `revision <n>`: the
/// project's checkpoint the install made, which holds the sources, the record and the image.
/// An install from an `.XFILE` (`sys::INSTALL_PACKAGE`) names `image package`.
pub fn source_record(project: &[u8], index: u64, revision: Option<u32>) -> alloc::vec::Vec<u8> {
    let image = match index {
        0 => String::from("project"),
        crate::sys::INSTALL_PACKAGE => String::from("package"),
        i => format!("boot {i}"),
    };
    [
        b"source 1\nproject ",
        project,
        b"\nimage ",
        image.as_bytes(),
        b"\n",
        revision
            .map(|n| format!("revision {n}\n"))
            .unwrap_or_default()
            .as_bytes(),
    ]
    .concat()
}

/// The project and the revision a source record names, when it names both and the project
/// follows `name`; `None` otherwise (the record is read from the disk).
pub fn source_revision(rec: &[u8]) -> Option<(&[u8], u32)> {
    let mut lines = rec.split(|&c| c == b'\n');
    let project = lines
        .find_map(|l| l.strip_prefix(b"project "))
        .filter(|p| name(p).is_ok())?;
    let rev = lines.find_map(|l| l.strip_prefix(b"revision "))?;
    Some((project, number(rev).ok().filter(|&n| n > 0)?))
}

/// Two straight RGBA rasters in row order, 16 then 32 pixels square (GUI34).
pub const ICON_BYTES: usize = (16 * 16 + 32 * 32) * 4;
pub const ICON_FILE: &[u8] = b"Icon.RAW";

#[derive(Debug, PartialEq, Eq)]
pub struct Icon(Vec<u8>);

impl Icon {
    pub fn new(data: Vec<u8>) -> Option<Self> {
        (data.len() == ICON_BYTES).then_some(Self(data))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// The installed application that runs module packages (AD26.3), `tools/apps/wasi.rs`.
pub const RUNTIME: &[u8] = b"wasi";
/// The first version of [`RUNTIME`] that runs packages. Version 1 predates them and stays on
/// disks installed before, so a manifest may not name it.
pub const RUNTIME_MIN: u32 = 2;
/// The package member that holds a module, in place of `App.ELF`.
pub const MODULE_FILE: &[u8] = b"App.WASM";

/// An `abi=` value: `1`, a native image (`None`), or `wasi <n>`, a WebAssembly module that
/// needs version `n` or later of [`RUNTIME`], at least [`RUNTIME_MIN`].
fn abi(v: &[u8]) -> Result<Option<u32>, i64> {
    match v.strip_prefix(b"wasi ") {
        None if v == b"1" => Ok(None),
        None => Err(E_INVAL),
        Some(n) => match number(n)? {
            n if n >= RUNTIME_MIN => Ok(Some(n)),
            _ => Err(E_INVAL),
        },
    }
}

/// The package member that holds the image of `manifest`, by its second line alone: the
/// install checks the manifest itself.
pub fn image_member(manifest: &[u8]) -> &'static [u8] {
    match manifest.split(|&c| c == b'\n').nth(1) {
        Some(l) if l.starts_with(b"abi=wasi ") => MODULE_FILE,
        _ => b"App.ELF",
    }
}

/// An application manifest (AD8): what it declares of the application and its image.
#[derive(Debug, PartialEq, Eq)]
pub struct Manifest<'a> {
    pub name: &'a [u8],
    pub version: u32,
    /// For a module, the least version of [`RUNTIME`] it needs; `None` for a native image.
    pub runtime: Option<u32>,
    /// The memory grant in MiB, `GRANT_MIN` when the manifest names none (X2).
    pub memory: u32,
    /// The file endings the application opens, comma-separated; empty when it names none
    /// (GUI32, [`opener`]).
    pub opens: &'a [u8],
    pub icon: bool,
    size: u32,
    crc: &'a [u8],
}

/// The default per-process memory bound in MiB, and the least a grant names (AD6, X2).
pub const GRANT_MIN: u32 = 16;

/// A decimal `u32` without sign or leading zero.
fn number(v: &[u8]) -> Result<u32, i64> {
    let ok = !v.is_empty() && v.iter().all(u8::is_ascii_digit) && (v == b"0" || v[0] != b'0');
    let n = core::str::from_utf8(v).ok().filter(|_| ok);
    n.and_then(|n| n.parse().ok()).ok_or(E_INVAL)
}

/// Reads an application manifest (AD8, docs/AD8-Install.md): exactly the lines
/// `name=<name>`, `abi=1` (or `abi=wasi <n>` for a module, AD26.3), `version=<n>`, `size=<bytes of the image>` and `crc=<CRC-32 of the
/// image, 8 lowercase hex digits>`, in this order, each ending in a line feed, at most 256
/// bytes; that is version 1. Version 2 (X2, shared with K1) may add one more line,
/// `memory=<MiB>`, the grant the process gets at launch, at least 16. Any version may add
/// `opens=<ending>[,<ending>...]` (GUI32): 1 to `OPENS_MAX` distinct file endings, each
/// `ending_ok`. The name follows `name`; the version and the grant are decimal `u32` without a
/// leading zero, the version at least 1. `E_INVAL` otherwise. [`Manifest::check`] binds it to
/// an image. A final optional `icon=` hint never changes launch eligibility (GUI34).
pub fn manifest(text: &[u8]) -> Result<Manifest<'_>, i64> {
    if text.len() > MANIFEST_MAX {
        return Err(E_INVAL);
    }
    let mut lines = text.split_inclusive(|&c| c == b'\n');
    let mut field = |key: &[u8]| {
        let l = lines.next().ok_or(E_INVAL)?;
        let v = l.strip_prefix(key).and_then(|v| v.strip_suffix(b"\n"));
        v.ok_or(E_INVAL)
    };
    let app = field(b"name=")?;
    name(app)?;
    let runtime = abi(field(b"abi=")?)?;
    let version = number(field(b"version=")?)?;
    let size = number(field(b"size=")?)?;
    let crc = field(b"crc=")?;
    let mut next = lines.next();
    let memory = match next.and_then(|l| l.strip_prefix(b"memory=")) {
        None => GRANT_MIN,
        Some(v) => {
            next = lines.next();
            number(v.strip_suffix(b"\n").ok_or(E_INVAL)?)?
        }
    };
    let opens = match next.filter(|l| !l.starts_with(b"icon=")) {
        None => &[][..],
        Some(l) => {
            let v = l
                .strip_prefix(b"opens=")
                .and_then(|v| v.strip_suffix(b"\n"));
            let v = v.ok_or(E_INVAL)?;
            let list: Vec<&[u8]> = v.split(|&c| c == b',').collect();
            let distinct = list.iter().enumerate().all(|(i, e)| !list[..i].contains(e));
            if list.len() > OPENS_MAX || !distinct || !list.iter().all(|e| ending_ok(e)) {
                return Err(E_INVAL);
            }
            next = lines.next();
            v
        }
    };
    let icon = match next {
        Some(b"icon=Icon.RAW\n") => true,
        Some(l) if !l.starts_with(b"icon=") => return Err(E_INVAL),
        _ => false,
    };
    let hex = |c: &u8| c.is_ascii_digit() || (b'a'..=b'f').contains(c);
    if lines.next().is_some() || version == 0 || crc.len() != 8 {
        return Err(E_INVAL);
    }
    if memory < GRANT_MIN {
        return Err(E_INVAL);
    }
    // The runtime itself is native. A module opens no files: `app_spawn` gives it no project.
    if runtime.is_some() && (app == RUNTIME || !opens.is_empty()) {
        return Err(E_INVAL);
    }
    if !crc.iter().all(hex) {
        return Err(E_INVAL);
    }
    Ok(Manifest {
        name: app,
        version,
        runtime,
        memory,
        opens,
        icon,
        size,
        crc,
    })
}

/// File endings one manifest names at most, and bytes of one ending at most (GUI32).
pub const OPENS_MAX: usize = 8;
pub const ENDING_MAX: usize = 8;

/// A canonical ending, as manifests and the settings name it: 1 to `ENDING_MAX` bytes of
/// `a-z 0-9`.
pub fn ending_ok(e: &[u8]) -> bool {
    (1..=ENDING_MAX).contains(&e.len())
        && e.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The ending of the last component of `path`, after its last dot, in the case the path has:
/// 1 to `ENDING_MAX` bytes of `A-Z a-z 0-9`. `None` without a dot, for a name whose only dot
/// starts it, or for an ending no manifest can name.
pub fn ending(path: &[u8]) -> Option<&[u8]> {
    let last = path.rsplit(|&c| c == b'/').next()?;
    let dot = last.iter().rposition(|&c| c == b'.').filter(|&i| i > 0)?;
    let e = &last[dot + 1..];
    let ok = (1..=ENDING_MAX).contains(&e.len()) && e.iter().all(u8::is_ascii_alphanumeric);
    ok.then_some(e)
}

/// The most a launcher entry takes: an application's name, or the name, a NUL and the file
/// service path of the file it opens (GUI32).
pub const ENTRY_MAX: usize = NAME_MAX + 1 + PATH_MAX;

/// A launcher entry, as `shell_take` gives it and `app_spawn` takes it: `name`, or
/// `name`, a NUL and the path of a file to open. The name follows `name`, the path `path`.
/// `E_INVAL` otherwise.
pub fn entry(e: &[u8]) -> Result<(&[u8], Option<&[u8]>), i64> {
    if e.len() > ENTRY_MAX {
        return Err(E_INVAL);
    }
    let (n, file) = match e.iter().position(|&c| c == 0) {
        Some(i) => (&e[..i], Some(&e[i + 1..])),
        None => (e, None),
    };
    name(n)?;
    if let Some(f) = file {
        path(f)?;
    }
    Ok((n, file))
}

/// The application that opens `path` (GUI32). The candidates are those of `apps`, (name,
/// `Manifest::opens`) pairs in launcher order, that name the path's ending in any case. The
/// application `choice` gives for the lowercase ending wins when it is a candidate; otherwise
/// the first candidate does, so a choice of a removed application, or of one that no longer
/// opens the ending, is ignored. `E_NOENT` when no application opens it: nothing is launched.
pub fn opener<'a, 'c>(
    path: &[u8],
    apps: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
    choice: impl FnOnce(&[u8]) -> Option<&'c [u8]>,
) -> Result<&'a [u8], i64> {
    let e = ending(path).ok_or(crate::sys::E_NOENT)?;
    let mut buf = [0u8; ENDING_MAX];
    let lower = &mut buf[..e.len()];
    lower.copy_from_slice(e);
    lower.make_ascii_lowercase();
    let pick = choice(lower);
    let mut first = None;
    for (n, opens) in apps {
        if !opens.split(|&c| c == b',').any(|o| o == &lower[..]) {
            continue;
        }
        if pick == Some(n) {
            return Ok(n);
        }
        first.get_or_insert(n);
    }
    first.ok_or(crate::sys::E_NOENT)
}

impl Manifest<'_> {
    /// Checks that `image` is the one the manifest describes, by its size and CRC-32, and that
    /// it passes `elf::check_app`, whose ABI note version 1 is the manifest's `abi` line. A
    /// module instead starts with the header of a core WebAssembly module, version 1; the
    /// runtime validates the rest when it runs.
    /// Nothing of the image runs. `E_INVAL` otherwise, also when the image cannot be read. The
    /// image is read in pieces, so a file need not be held whole (X1).
    pub fn check(&self, mut image: impl crate::elf::Src) -> Result<(), i64> {
        let size = image.size();
        if u64::from(self.size) != size {
            return Err(E_INVAL);
        }
        let (mut crc, mut buf, mut off) = (0, [0u8; 512], 0);
        while off < size {
            let n = (size - off).min(buf.len() as u64) as usize;
            image.read(off, &mut buf[..n]).map_err(|_| E_INVAL)?;
            crc = crate::gpt::crc32_more(crc, &buf[..n]);
            off += n as u64;
        }
        if self.crc != format!("{crc:08x}").as_bytes() {
            return Err(E_INVAL);
        }
        if self.runtime.is_some() {
            let mut head = [0u8; 8];
            image.read(0, &mut head).map_err(|_| E_INVAL)?;
            return if &head == b"\0asm\x01\0\0\0" {
                Ok(())
            } else {
                Err(E_INVAL)
            };
        }
        crate::elf::check_app(image).map_err(|_| E_INVAL)?;
        Ok(())
    }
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
    fn catalogue_matches_launcher_before_panel_limit() {
        let mut names = [b"z".as_slice(), b"../a", b"A", b"bad", b"z", b"a b"]
            .map(<[u8]>::to_vec)
            .to_vec();
        let result = catalogue(&mut names, |n| {
            assert!(name(n).is_ok());
            n != b"bad"
        });
        assert_eq!(result, Ok(b"A\0z\0".to_vec()));
        assert_eq!(names, [b"A", b"z"]);
        let mut names: Vec<_> = (0..APP_DIRS)
            .map(|i| format!("{i:037}").into_bytes())
            .collect();
        assert_eq!(catalogue(&mut names, |_| true).unwrap().len(), 2432);
        names.push(b"extra".to_vec());
        assert_eq!(catalogue(&mut names, |_| true), Err(crate::sys::E_LIMIT));
        assert_eq!(catalogue(&mut Vec::new(), |_| true), Ok(Vec::new()));
    }

    // The reply of one `dir_list` over `dirs` then `files`, as the kernel builds it.
    fn listing(
        dir: &[u8],
        dirs: &[&[u8]],
        files: &[&[u8]],
        limit: usize,
        cap: u64,
    ) -> Result<Vec<u8>, i64> {
        let own = |v: &[&[u8]]| v.iter().map(|n| n.to_vec()).collect::<Vec<_>>();
        let mut out = Vec::new();
        list_entries(&mut out, dir, &own(dirs), true, limit, cap)?;
        list_entries(&mut out, dir, &own(files), false, limit, cap)?;
        Ok(out)
    }

    #[test]
    fn listing_control() {
        assert_eq!(
            listing(b"P/", &[b"src"], &[b"a.txt", b"b"], 4096, 64),
            Ok(b"dsrc\0fa.txt\0fb\0".to_vec())
        );
        assert_eq!(listing(b"", &[], &[], 4096, 0), Ok(Vec::new()));
    }

    #[test]
    fn listing_exact_fit_beside_hidden_entry() {
        // `ab` takes 4 bytes; `.hid`, `x*y` and `c/d` are never listed and take none.
        let files: &[&[u8]] = &[b".hid", b"ab", b"x*y", b"c/d"];
        assert_eq!(listing(b"P/", &[], files, 4096, 4), Ok(b"fab\0".to_vec()));
        assert_eq!(
            listing(b"P/", &[b".git", b"ab"], &[], 4096, 4),
            Ok(b"dab\0".to_vec())
        );
        // Hidden entries alone fit an empty buffer.
        assert_eq!(
            listing(b"P/", &[b".git"], &[b".hid"], 4096, 0),
            Ok(Vec::new())
        );
    }

    #[test]
    fn listing_one_byte_short() {
        use crate::sys::E_LIMIT;
        let files: &[&[u8]] = &[b".hid", b"ab", b"x*y"];
        assert_eq!(listing(b"P/", &[], files, 4096, 3), Err(E_LIMIT));
        // The directory and the file fit alone, not together.
        assert_eq!(
            listing(b"P/", &[b"ab"], &[b"cd"], 4096, 8),
            Ok(b"dab\0fcd\0".to_vec())
        );
        assert_eq!(listing(b"P/", &[b"ab"], &[b"cd"], 4096, 7), Err(E_LIMIT));
    }

    #[test]
    fn listing_enumeration_bounded() {
        use crate::sys::E_LIMIT;
        // Hidden names still count against the entry bound, whatever the buffer holds.
        let hidden: &[&[u8]] = &[b".a", b".b", b".c"];
        assert_eq!(listing(b"P/", &[], hidden, 3, 1 << 20), Ok(Vec::new()));
        assert_eq!(listing(b"P/", &[], hidden, 2, 1 << 20), Err(E_LIMIT));
        assert_eq!(listing(b"P/", hidden, &[], 2, 1 << 20), Err(E_LIMIT));
    }

    #[test]
    fn listing_omits_entries_past_depth_and_bytes() {
        // GUI30-02: a child past eight components or 75 bytes cannot be reached, so is not listed.
        assert_eq!(
            listing(b"a/b/c/d/e/f/g/h/", &[b"x"], &[b"y"], 4096, 64),
            Ok(Vec::new())
        );
        let dir = [&[b'a'; NAME_MAX][..], b"/", &[b'b'; NAME_MAX - 2], b"/"].concat();
        assert_eq!(
            listing(&dir, &[b"cc"], &[b"c", b"dd"], 4096, 64),
            Ok(b"fc\0".to_vec())
        );
    }

    #[test]
    fn approval_expires_at_publication() {
        assert!(approval_valid(Some(99), 100));
        assert!(!approval_valid(Some(100), 100));
        assert!(!approval_valid(Some(101), 100));
        assert!(!approval_valid(None, 100));
        assert!(!approval_valid(Some(0), 0));
    }

    #[test]
    fn source_records() {
        assert_eq!(
            source_record(b"Fix", 0, None),
            b"source 1\nproject Fix\nimage project\n"
        );
        assert_eq!(
            source_record(b"Fix", 6, None),
            b"source 1\nproject Fix\nimage boot 6\n"
        );
        assert_eq!(
            source_record(b"Fix", 0, Some(3)),
            b"source 1\nproject Fix\nimage project\nrevision 3\n"
        );
        assert!(source_record(&[b'p'; NAME_MAX], u64::MAX, Some(u32::MAX)).len() <= SOURCE_MAX);
        let pkg = source_record(b"Fix", crate::sys::INSTALL_PACKAGE, Some(4));
        assert_eq!(pkg, b"source 1\nproject Fix\nimage package\nrevision 4\n");
        assert_eq!(source_revision(&pkg), Some((&b"Fix"[..], 4)));
        for bad in [
            &b"source 1\nproject Fix\nimage project\n"[..],
            b"project ../x\nrevision 1\n",
            b"project F\nrevision 0\n",
            b"project F\nrevision 01\n",
        ] {
            assert_eq!(source_revision(bad), None, "{bad:?}");
        }
    }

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
            assert_eq!(file(good), Ok(()), "{good:?}");
        }
        // Spaces inside a file's name only: applications and projects keep `name`.
        for spaced in [&b"a b"[..], b"with space.txt"] {
            assert_eq!((file(spaced), name(spaced)), (Ok(()), Err(E_INVAL)));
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
            b" a",
            b"a ",
            b" ",
            b"a\tb",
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
            assert_eq!(file(bad), Err(E_INVAL), "{bad:?}");
        }
    }

    #[test]
    fn paths() {
        for bad in [
            b"a".as_slice(),
            b"a/b",
            b"../x",
            b"/x",
            b"f/../x",
            b"x/y/z/a/b/c/d/e/f",
        ] {
            assert_eq!(transfer(b"a", bad, true), Err(E_INVAL));
        }
        assert_eq!(transfer(b"a", b"ab/x", true), Ok(()));
        assert_eq!(transfer(b"a", &[b'x'; 38], false), Err(E_INVAL));
        let long = [&[b'a'; NAME_MAX][..], b"/", &[b'b'; NAME_MAX]].concat();
        assert_eq!(long.len(), PATH_MAX);
        assert_eq!(path(&[&long[..], b"/c"].concat()), Err(E_INVAL));
        assert_eq!(directory(b"a b"), Err(E_INVAL));
        assert_eq!(directory(b"a/b c/d"), Ok(()));
        assert_eq!(directory(b"a/b//c"), Err(E_INVAL));
        assert_eq!(directory(b"a/.hidden/c"), Err(E_INVAL));
        assert_eq!(directory(b"a/b/c/"), Err(E_INVAL));
        assert_eq!(path(b"a/b\0/c"), Err(E_INVAL));
        assert_eq!(path(b"a/b\\c/d"), Err(E_INVAL));
        assert_eq!(path(b"a/b*/c"), Err(E_INVAL));
        assert_eq!(path(b"a/b/c/d/e/f/g/h"), Ok(()));
        assert_eq!(path(b"a b/c"), Err(E_INVAL));
        for good in [&b"a"[..], b"Proj/Main.rs", &long, b"a b", b"P/a b.txt"] {
            assert_eq!(path(good), Ok(()), "{good:?}");
        }
        for bad in [
            &b"/a"[..],
            b"a/",
            b"a/b/c/d/e/f/g/h/i",
            b"a/b.Z/c",
            b"a/b /c",
            b"a/../c",
            b"a//b",
            b"../a",
            b"a/..",
            b"C:/a",
            b"a/.b",
            b"a/b.Z",
            b"~/a",
        ] {
            assert_eq!(path(bad), Err(E_INVAL), "{bad:?}");
        }
    }

    fn text(name: &str, abi: &str, version: &str, image: &[u8]) -> Vec<u8> {
        let crc = crate::gpt::crc32(&[image]);
        format!(
            "name={name}\nabi={abi}\nversion={version}\nsize={}\ncrc={crc:08x}\n",
            image.len()
        )
        .into_bytes()
    }

    #[test]
    fn manifests() {
        let img = crate::elf::tests::good();
        let m = text("Hello", "1", "7", &img);
        fn check<'a>(t: &'a [u8], image: &[u8]) -> Result<Manifest<'a>, i64> {
            manifest(t).and_then(|m| m.check(image).map(|()| m))
        }
        let m7 = check(&m, &img).unwrap();
        assert_eq!((m7.name, m7.version, m7.memory), (&b"Hello"[..], 7, 16));
        // Version 2's grant line (X2): at least 16 MiB, decimal, last, once.
        let grant = |g: &str| check(&[&m[..], g.as_bytes()].concat(), &img).map(|m| m.memory);
        assert_eq!(grant("memory=1040\n"), Ok(1040));
        assert_eq!(grant("memory=16\n"), Ok(16));
        assert_eq!(grant("memory=4294967295\n"), Ok(u32::MAX));
        for bad in [
            "memory=15\n",
            "memory=0\n",
            "memory=016\n",
            "memory=\n",
            "memory=64",
            "memory=64\nmemory=64\n",
            "memory=4294967296\n",
            "Memory=64\n",
        ] {
            assert_eq!(grant(bad), Err(E_INVAL), "{bad}");
        }
        let max = text("H", "1", "4294967295", &img);
        assert_eq!(check(&max, &img).map(|m| m.version), Ok(u32::MAX));
        let mut other = img.clone();
        other[404] = 0xCC; // the entry byte: same size, another CRC
        let mut broken = img.clone();
        broken[0] = 0; // no ELF, with a manifest that names it exactly
        let swap = |a: &str, b: &str| {
            String::from_utf8(m.clone())
                .unwrap()
                .replacen(a, b, 1)
                .into_bytes()
        };
        for (bad, image) in [
            (text("Hello", "2", "7", &img), &img),
            (text("Hello", "1", "0", &img), &img),
            (text("Hello", "1", "07", &img), &img),
            (text("Hello", "1", "4294967296", &img), &img),
            (text("Hello", "1", "-1", &img), &img),
            (text("Hello", "1", "", &img), &img),
            (text("../Hello", "1", "7", &img), &img),
            (text("Hello.Z", "1", "7", &img), &img),
            (text("", "1", "7", &img), &img),
            (m.clone(), &other),
            (m.clone(), &img[..img.len() - 1].to_vec()),
            (text("Hello", "1", "7", &broken), &broken),
            (swap("crc=", "CRC="), &img),
            (swap("\nabi=1", ""), &img),
            (swap("version=7\n", "version=7\nversion=7\n"), &img),
            (swap("version=7\n", "version=7\nextra=1\n"), &img),
            (swap("name=Hello\nabi=1\n", "abi=1\nname=Hello\n"), &img),
            (swap("version=7", "version= 7"), &img),
            (swap("crc=", "crc=0"), &img),
            ([&m[..], b"\n"].concat(), &img),
            (m[..m.len() - 1].to_vec(), &img),
            (swap("\n", "\r\n"), &img),
            (swap("Hello", &"H".repeat(MANIFEST_MAX)), &img),
        ] {
            assert_eq!(
                check(&bad, image).map(|m| m.version),
                Err(E_INVAL),
                "{}",
                String::from_utf8_lossy(&bad)
            );
        }
        // Every cut of a good manifest is refused.
        for n in 0..m.len() {
            assert_eq!(manifest(&m[..n]), Err(E_INVAL), "{n}");
        }
    }

    #[test]
    fn gui34_icons() {
        let base = b"name=Edit\nabi=1\nversion=1\nsize=3\ncrc=1234abcd\n";
        for (hint, icon) in [
            (&b""[..], false),
            (b"icon=Icon.RAW\n", true),
            (b"memory=32\nopens=txt\nicon=Icon.RAW\n", true),
            (b"icon=Icon.RAW", false),
            (b"icon=Editor:99\n", false),
            (b"icon=\xff\n", false),
        ] {
            assert_eq!(manifest(&[base, hint].concat()).map(|m| m.icon), Ok(icon));
        }
        assert!(manifest(&[&base[..], b"icon=Files\nextra=1\n"].concat()).is_err());
    }

    #[test]
    fn manifest_modules() {
        let text = |abi: &str, name: &str, img: &[u8]| {
            let crc = crate::gpt::crc32(&[img]);
            format!(
                "name={name}\nabi={abi}\nversion=1\nsize={}\ncrc={crc:08x}\nmemory=64\n",
                img.len()
            )
            .into_bytes()
        };
        let elf = crate::elf::tests::good();
        let wasm = b"\0asm\x01\0\0\0rest";
        let check = |abi: &str, img: &[u8]| {
            let t = text(abi, "lua", img);
            manifest(&t).and_then(|m| m.check(img).map(|()| m.runtime))
        };
        assert_eq!(check("1", &elf), Ok(None));
        assert_eq!(check("wasi 2", wasm), Ok(Some(2)));
        // Neither kind passes as the other, nor does a component or a cut header.
        assert_eq!(check("1", wasm), Err(E_INVAL));
        assert_eq!(check("wasi 2", &elf), Err(E_INVAL));
        assert_eq!(check("wasi 2", b"\0asm\x0d\0\x01\0"), Err(E_INVAL));
        assert_eq!(check("wasi 2", b"\0asm\x01\0\0"), Err(E_INVAL));
        for bad in [
            "wasi", "wasi ", "wasi 0", "wasi 1", "wasi 02", "wasi x", "wasi 2 ", "2", "wasip2 2",
        ] {
            assert_eq!(check(bad, wasm), Err(E_INVAL), "{bad}");
        }
        assert_eq!(manifest(&text("wasi 2", "wasi", wasm)), Err(E_INVAL));
        let opens = |abi: &str| [&text(abi, "lua", wasm)[..], b"opens=lua\n"].concat();
        assert_eq!(manifest(&opens("wasi 2")), Err(E_INVAL));
        assert!(manifest(&opens("1")).is_ok());
        assert!(manifest(&text("1", "wasi", &elf)).is_ok());
        assert_eq!(image_member(&text("wasi 2", "lua", wasm)), MODULE_FILE);
        assert_eq!(image_member(&text("1", "lua", &elf)), b"App.ELF");
        assert_eq!(image_member(b""), b"App.ELF");
    }

    #[test]
    fn manifest_opens() {
        let img = crate::elf::tests::good();
        let m = text("Edit", "1", "3", &img);
        let opens = |tail: &str| {
            let t = [&m[..], tail.as_bytes()].concat();
            manifest(&t).map(|m| (m.memory, m.opens.to_vec()))
        };
        assert_eq!(manifest(&m).unwrap().opens, b"");
        assert_eq!(opens("opens=txt\n"), Ok((16, b"txt".to_vec())));
        assert_eq!(
            opens("memory=32\nopens=txt,md,12345678\n"),
            Ok((32, b"txt,md,12345678".to_vec()))
        );
        assert_eq!(opens("opens=a,b,c,d,e,f,g,h\n").map(|o| o.1.len()), Ok(15));
        for bad in [
            "opens=\n",
            "opens=txt\nmemory=32\n",
            "opens=txt,\n",
            "opens=,txt\n",
            "opens=TXT\n",
            "opens=.txt\n",
            "opens=t xt\n",
            "opens=123456789\n",
            "opens=txt,txt\n",
            "opens=a,b,c,d,e,f,g,h,i\n",
            "opens=txt",
            "opens=txt\nopens=md\n",
            "Opens=txt\n",
        ] {
            assert_eq!(opens(bad), Err(E_INVAL), "{bad}");
        }
    }

    #[test]
    fn endings() {
        assert_eq!(ending(b"w/a.txt"), Some(&b"txt"[..]));
        assert_eq!(ending(b"w/a.b.TXT"), Some(&b"TXT"[..]));
        assert_eq!(ending(b"a.12345678"), Some(&b"12345678"[..]));
        for none in [
            &b"w/README"[..],
            b"w.d/README",
            b"a.",
            b".txt",
            b"w/.txt",
            b"a.123456789",
            b"a.t-x",
            b"",
        ] {
            assert_eq!(ending(none), None, "{}", String::from_utf8_lossy(none));
        }
    }

    #[test]
    fn entries() {
        assert_eq!(entry(b"Edit"), Ok((&b"Edit"[..], None)));
        assert_eq!(
            entry(b"Edit\0w/a.txt"),
            Ok((&b"Edit"[..], Some(&b"w/a.txt"[..])))
        );
        let long = [
            &[b'E'; NAME_MAX][..],
            b"\0",
            &[b'p'; NAME_MAX],
            b"/",
            &[b'f'; NAME_MAX],
        ]
        .concat();
        assert_eq!(long.len(), ENTRY_MAX);
        assert!(entry(&long).is_ok());
        for bad in [
            &b""[..],
            b"\0w/a.txt",
            b"Edit\0",
            b"Edit\0../a.txt",
            b"Edit\0w/a.txt\0x",
            b"../Edit\0w/a.txt",
            b"Edit\0/w/a.txt",
        ] {
            assert_eq!(entry(bad), Err(E_INVAL), "{}", String::from_utf8_lossy(bad));
        }
        assert_eq!(entry(&[&long[..], b"x"].concat()), Err(E_INVAL));
    }

    #[test]
    fn openers() {
        use crate::sys::E_NOENT;
        let apps: &[(&[u8], &[u8])] = &[
            (b"Edit", b"txt,md"),
            (b"Gone", b""),
            (b"Pad", b"txt"),
            (b"View", b"ppm"),
        ];
        let open = |p: &[u8], c: Option<&'static [u8]>| {
            opener(p, apps.iter().copied(), |e| {
                assert!(ending_ok(e));
                c
            })
        };
        // The first candidate in launcher order, unless the settings choose another.
        assert_eq!(open(b"w/a.txt", None), Ok(&b"Edit"[..]));
        assert_eq!(open(b"w/a.TXT", Some(b"Pad")), Ok(&b"Pad"[..]));
        assert_eq!(open(b"w/a.md", None), Ok(&b"Edit"[..]));
        assert_eq!(open(b"shot.ppm", None), Ok(&b"View"[..]));
        // A choice that is no candidate (removed, or opening other endings) is ignored.
        assert_eq!(open(b"w/a.txt", Some(b"Removed")), Ok(&b"Edit"[..]));
        assert_eq!(open(b"w/a.txt", Some(b"View")), Ok(&b"Edit"[..]));
        assert_eq!(open(b"w/a.md", Some(b"Pad")), Ok(&b"Edit"[..]));
        // Nothing opens these: no launch.
        for p in [&b"w/a.rs"[..], b"w/README", b"w/a.", b"w/a.tx"] {
            assert_eq!(open(p, Some(b"Edit")), Err(E_NOENT));
        }
        assert_eq!(opener(b"a.txt", [], |_| None), Err(E_NOENT));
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

    #[test]
    fn files_requests() {
        use crate::sys::E_LIMIT;
        let set: [(&[u8], &[u8]); 2] = [(b"P/a.rs", b"one\n"), (b"P/b.rs", b"")];
        let r = files_request(&set);
        assert_eq!(files(&r), Ok(set.to_vec()));
        // Every cut is refused, never read past, but the one between whole files.
        let first = 6 + set[0].0.len() + set[0].1.len();
        for n in 0..r.len() {
            assert_eq!(files(&r[..n]).is_ok(), n == first, "{n}");
        }
        // The number of files a request admits, or its error.
        let count = |set: &[(&[u8], &[u8])]| files(&files_request(set)).map(|v| v.len());
        let one = |p: &[u8], d: &[u8]| count(&[(p, d)]);
        assert_eq!(one(b"P/src/lib/x", b""), Ok(1));
        assert_eq!(
            count(&[(b"P/src/x", b"1"), (b"P/src/../x", b"2")]),
            Err(E_INVAL)
        );
        assert_eq!(one(b"P/../x", b""), Err(E_INVAL));
        assert_eq!(one(b"P/x.Z", b""), Err(E_INVAL));
        assert_eq!(count(&[(b"P/a", b"1"), (b"P/A", b"2")]), Err(E_INVAL));
        // Bounds: FILES_MAX files and FILES_BYTES bytes, one more of either is refused.
        let names: Vec<Vec<u8>> = (0..=FILES_MAX)
            .map(|i| format!("P/f{i}").into_bytes())
            .collect();
        for (n, want) in [(FILES_MAX, true), (FILES_MAX + 1, false)] {
            let set: Vec<(&[u8], &[u8])> = names[..n].iter().map(|p| (&p[..], &b"x"[..])).collect();
            let r = count(&set);
            assert_eq!(r.is_ok(), want, "{n}");
            if !want {
                assert_eq!(r, Err(E_LIMIT));
            }
        }
        let big = alloc::vec![b'x'; FILES_BYTES];
        assert!(one(b"P/a", &big).is_ok());
        let more = count(&[(b"P/a", &big[..]), (b"P/b", b"y")]);
        assert_eq!(more, Err(E_LIMIT));
        let req = files_request(&[(b"P/a", &big[..])]);
        assert!(req.len() <= FILES_REQUEST_MAX);
        // FILE_CHANGE replaces one file of at most FILES_BYTES; sys.rs cannot name this module.
        let absent = u64::from(u32::MAX);
        let change = |n: usize| crate::sys::change_lengths(absent | (n as u64) << 32);
        assert_eq!(change(FILES_BYTES), Ok((None, Some(FILES_BYTES))));
        assert_eq!(change(FILES_BYTES + 1), Err(E_LIMIT));
    }
}
