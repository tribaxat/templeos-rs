//! The AD17 runtime's WASI layer (T6, docs/AD17-WASI.md, decision I105): the
//! `wasi_snapshot_preview1` calls T1 recorded for `rustc.wasm` and `wild.wasm`, run by Wasmi
//! (D25) over a small file system of three kinds of directory:
//!
//! - the read-only SDK volume (drive `L`), whose tree comes from its `Manifest.TXT`;
//! - project directories of the file service, flat, read and written whole;
//! - everything else, held in the runtime's own memory, so temporary files never reach drive C.
//!
//! No thread, no process, no mapping: a call outside the recorded set traps with its name.
//! The operating system is reached only through [`Sys`], which the guest application implements
//! over the SDK's calls and the host tests over a directory.
#![no_std]
extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use wasmi::{Caller, Engine, Error, Extern, ExternType, Linker, Module, Store};

/// The kernel's errors (`klib::sys`), as `Sys` returns them.
pub const E_RIGHTS: i64 = -4;
pub const E_LIMIT: i64 = -5;
pub const E_INVAL: i64 = -8;
pub const E_NOENT: i64 = -9;
pub const E_IO: i64 = -10;
pub const E_EXIST: i64 = -11;
/// Bytes one SDK read returns at most (`klib::sys::READ_MAX`).
pub const READ_MAX: usize = 64 << 10;

/// What the runtime needs of the system. Project paths are `<project>/<name>`, SDK paths are
/// relative to the volume's root; errors are the kernel's.
pub trait Sys {
    /// Receive one stream message. An empty message denotes EOF.
    fn input(&mut self) -> Result<Vec<u8>, i64> {
        Ok(Vec::new())
    }
    /// The whole project file.
    fn read(&mut self, path: &[u8]) -> Result<Vec<u8>, i64>;
    /// Opens the project file to write; nothing changes before [`Sys::commit`].
    fn create(&mut self, path: &[u8]) -> Result<u64, i64>;
    /// Replaces the file `create` opened with `data` and closes the handle.
    fn commit(&mut self, h: u64, data: &[u8]) -> Result<(), i64>;
    fn remove(&mut self, path: &[u8]) -> Result<(), i64>;
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), i64>;
    /// The names of the project's files.
    fn list(&mut self, project: &[u8]) -> Result<Vec<Vec<u8>>, i64>;
    fn sdk_open(&mut self, path: &[u8]) -> Result<u64, i64>;
    /// Up to `buf.len()` bytes at `off`, at most [`READ_MAX`]; 0 at the end.
    fn sdk_read(&mut self, h: u64, off: u64, buf: &mut [u8]) -> Result<usize, i64>;
    fn close(&mut self, h: u64);
    /// Standard output (1) or error (2).
    fn output(&mut self, fd: u32, bytes: &[u8]);
    /// Project programs need the actual count even when the receiver closes.
    fn try_output(&mut self, fd: u32, bytes: &[u8]) -> Result<usize, i64> {
        self.output(fd, bytes);
        Ok(bytes.len())
    }
    /// Nanoseconds: since 1970 for the real-time clock, from any start for the monotonic one.
    fn now(&mut self, realtime: bool) -> u64;
    /// Project programs must never fall back to compiler ticks or seeded bytes.
    fn project_time(&mut self, _realtime: bool) -> Option<u64> {
        None
    }
    fn entropy(&mut self, _bytes: &mut [u8]) -> Option<()> {
        None
    }
    /// A line for the system's log: the runtime's own errors, named.
    fn note(&mut self, text: &[u8]);
}

/// The kernel error's name, for notes.
pub fn error_name(e: i64) -> &'static str {
    match e {
        E_RIGHTS => "E_RIGHTS",
        E_LIMIT => "E_LIMIT",
        E_INVAL => "E_INVAL",
        E_NOENT => "E_NOENT",
        E_IO => "E_IO",
        E_EXIST => "E_EXIST",
        -1 => "E_NOSYS",
        -2 => "E_FAULT",
        -3 => "E_BADHANDLE",
        _ => "error",
    }
}

// WASI errno values (`wasi_snapshot_preview1`).
const EACCES: u16 = 2;
const EBADF: u16 = 8;
const EEXIST: u16 = 20;
const EFAULT: u16 = 21;
const EINVAL: u16 = 28;
const EIO: u16 = 29;
const EISDIR: u16 = 31;
const EMFILE: u16 = 33;
const ENOENT: u16 = 44;
const ENOSPC: u16 = 51;
const ENOTDIR: u16 = 54;
const ENOTEMPTY: u16 = 55;
const ENOTSUP: u16 = 58;
const EPERM: u16 = 63;
const EROFS: u16 = 69;
const ESPIPE: u16 = 70;
const EXDEV: u16 = 75;
const ENOTCAPABLE: u16 = 76;

const CHAR: u8 = 2;
const DIR: u8 = 3;
const FILE: u8 = 4;
const O_CREAT: i32 = 1;
const O_DIRECTORY: i32 = 2;
const O_EXCL: i32 = 4;
const O_TRUNC: i32 = 8;
const FD_APPEND: i32 = 1;
const RIGHT_FD_WRITE: i64 = 1 << 6;
const RIGHTS_ALL: u64 = (1 << 30) - 1;
const FDS_MAX: usize = 256;
/// The preopened directory `/`.
const ROOT_FD: usize = 3;

/// The calls this layer provides: those T1 recorded (docs/AD17-Route-Probe.md, "Imported
/// calls"), 27 of `wasi_snapshot_preview1`. Every other import, `playground::spawn` among
/// them, is a trap that names it.
pub const CALLS: [&str; 27] = [
    "args_get",
    "args_sizes_get",
    "clock_time_get",
    "environ_get",
    "environ_sizes_get",
    "fd_close",
    "fd_fdstat_get",
    "fd_fdstat_set_flags",
    "fd_filestat_get",
    "fd_filestat_set_size",
    "fd_prestat_dir_name",
    "fd_prestat_get",
    "fd_read",
    "fd_readdir",
    "fd_seek",
    "fd_write",
    "path_create_directory",
    "path_filestat_get",
    "path_link",
    "path_open",
    "path_readlink",
    "path_remove_directory",
    "path_rename",
    "path_unlink_file",
    "proc_exit",
    "random_get",
    "sched_yield",
];

/// Where a guest directory comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Src {
    /// The SDK volume below this path (empty: its root).
    Sdk(Vec<u8>),
    /// The project of this name.
    Project(Vec<u8>),
}

type Data = Rc<RefCell<Vec<u8>>>;

enum Node {
    Dir,
    File(Data),
}

enum Obj {
    Stdin(Vec<u8>),
    Out(u32),
    Dir,
    /// A file in memory: one of the memory tree, or a copy of a project file; with a handle, the
    /// project file it replaces at close.
    File(Data, Option<u64>),
    Sdk(u64, u64),
}

struct Fd {
    path: Vec<u8>,
    obj: Obj,
    pos: u64,
    append: bool,
    write: bool,
}

/// Where a guest path lies.
enum At {
    Mem,
    /// Above a mount point, not in memory: a directory.
    Virt,
    Sdk(Vec<u8>),
    ProjDir(Vec<u8>),
    Proj(Vec<u8>),
    /// Below a project file, or deeper than a project holds.
    Nothing,
}

enum Kind {
    Dir,
    File(u64),
}

type R<T> = Result<T, u16>;

fn resize_file(data: &mut Vec<u8>, size: usize, project_only: bool) -> R<()> {
    if project_only && size > 4 << 20 {
        return Err(ENOSPC);
    }
    data.try_reserve(size.saturating_sub(data.len()))
        .map_err(|_| ENOSPC)?;
    data.resize(size, 0);
    Ok(())
}

/// The runtime's state across the modules it runs: the mounts, the memory tree and the SDK's
/// files. Each run gets fresh descriptors.
pub struct Wasi {
    project_only: bool,
    limits: wasmi::StoreLimits,
    sys: Box<dyn Sys>,
    mounts: Vec<(Vec<u8>, Src)>,
    mem: BTreeMap<Vec<u8>, Node>,
    sdk: BTreeMap<Vec<u8>, u64>,
    fds: Vec<Option<Fd>>,
    args: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    rng: u64,
}

/// `/a/b` for the components of `base` and `rel`; `..` never climbs above `/`.
fn join(base: &[u8], rel: &[u8]) -> R<Vec<u8>> {
    if rel.first() == Some(&b'/') || rel.contains(&0) {
        return Err(ENOTCAPABLE);
    }
    let mut parts: Vec<&[u8]> = base
        .split(|&c| c == b'/')
        .filter(|c| !c.is_empty())
        .collect();
    for c in rel.split(|&c| c == b'/') {
        match c {
            b"" | b"." => {}
            b".." => {
                parts.pop().ok_or(ENOTCAPABLE)?;
            }
            c => parts.push(c),
        }
    }
    let mut out = Vec::new();
    for c in parts {
        out.push(b'/');
        out.extend_from_slice(c);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    Ok(out)
}

/// The part of `k` below the directory `dir` (`""` and `/` are roots), if any.
fn under<'a>(k: &'a [u8], dir: &[u8]) -> Option<&'a [u8]> {
    let rest = match dir {
        b"" => k,
        b"/" => k.strip_prefix(b"/")?,
        _ => k.strip_prefix(dir)?.strip_prefix(b"/")?,
    };
    (!rest.is_empty()).then_some(rest)
}

fn parent(p: &[u8]) -> &[u8] {
    match p.iter().rposition(|&c| c == b'/') {
        Some(0) | None => b"/",
        Some(i) => &p[..i],
    }
}

/// The SDK's files and sizes from its manifest (`klib::sdk`'s format): entry lines
/// `<sha256> <size> <path>` after the magic and the comments. Only what the tree needs is
/// checked; the kernel refuses a bad path at open.
pub fn manifest(m: &[u8]) -> Result<BTreeMap<Vec<u8>, u64>, usize> {
    let mut lines = m.split(|&c| c == b'\n');
    if lines.next() != Some(b"TempleOS SDK 1") {
        return Err(1);
    }
    let mut out = BTreeMap::new();
    for (i, l) in lines.enumerate() {
        if l.is_empty() || l[0] == b'#' {
            continue;
        }
        let mut f = l.splitn(3, |&c| c == b' ');
        let (_, size, path) = (f.next(), f.next(), f.next());
        let size = size
            .and_then(|s| core::str::from_utf8(s).ok())
            .and_then(|s| s.parse::<u64>().ok());
        match (size, path) {
            (Some(s), Some(p)) if !p.is_empty() && !p.starts_with(b"/") => {
                out.insert(p.to_vec(), s)
            }
            _ => return Err(i + 2),
        };
    }
    Ok(out)
}

/// Bytes of linear memory, or `EFAULT`.
fn sl(m: &mut [u8], p: u32, n: u32) -> R<&mut [u8]> {
    let p = p as usize;
    m.get_mut(p..p.checked_add(n as usize).ok_or(EFAULT)?)
        .ok_or(EFAULT)
}

fn get32(m: &mut [u8], p: u32) -> R<u32> {
    Ok(u32::from_le_bytes(
        sl(m, p, 4)?.try_into().unwrap_or_default(),
    ))
}

fn put32(m: &mut [u8], p: u32, v: u32) -> R<()> {
    sl(m, p, 4)?.copy_from_slice(&v.to_le_bytes());
    Ok(())
}

fn put64(m: &mut [u8], p: u32, v: u64) -> R<()> {
    sl(m, p, 8)?.copy_from_slice(&v.to_le_bytes());
    Ok(())
}

/// The FNV-1a hash of a path, as its inode number.
fn ino(p: &[u8]) -> u64 {
    p.iter().fold(0xcbf2_9ce4_8422_2325, |h, &c| {
        (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3)
    })
}

fn filestat(m: &mut [u8], out: u32, path: &[u8], k: &Kind) -> R<()> {
    let b = sl(m, out, 64)?;
    b.fill(0);
    let (ty, size) = match k {
        Kind::Dir => (DIR, 0),
        Kind::File(n) => (FILE, *n),
    };
    b[8..16].copy_from_slice(&ino(path).to_le_bytes());
    b[16] = ty;
    b[24..32].copy_from_slice(&1u64.to_le_bytes());
    b[32..40].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

impl Wasi {
    /// A runtime with these mounts (guest directory, source). The SDK's manifest is read when a
    /// mount names the SDK.
    pub fn new(sys: Box<dyn Sys>, mounts: Vec<(Vec<u8>, Src)>) -> Result<Self, String> {
        let mut w = Wasi {
            project_only: false,
            limits: Default::default(),
            sys,
            mounts: Vec::new(),
            mem: BTreeMap::new(),
            sdk: BTreeMap::new(),
            fds: Vec::new(),
            args: Vec::new(),
            env: Vec::new(),
            rng: 0x2545_f491_4f6c_dd1d,
        };
        for (g, s) in mounts {
            let g = join(b"/", g.strip_prefix(b"/").unwrap_or(&g))
                .map_err(|_| String::from("a mount climbs above /"))?;
            if g == b"/" {
                return Err("a mount over / leaves no room for temporary files".into());
            }
            w.mounts.push((g, s));
        }
        w.mem.insert(b"/tmp".to_vec(), Node::Dir);
        if w.mounts.iter().any(|(_, s)| matches!(s, Src::Sdk(_))) {
            let m = w
                .read_sdk(b"Manifest.TXT", 64 << 10)
                .map_err(|e| format!("Manifest.TXT of the SDK: {}", error_name(e)))?;
            w.sdk = manifest(&m).map_err(|l| format!("Manifest.TXT of the SDK: line {l}"))?;
        }
        Ok(w)
    }

    /// AD26 has one preopen, the current project. No SDK or temporary mounts.
    pub fn project(sys: Box<dyn Sys>, project: &[u8]) -> Result<Self, String> {
        if matches!(project, b"" | b"." | b"..") || project.contains(&b'/') || project.contains(&0)
        {
            return Err("run from a project directory".into());
        }
        let mut w = Self::new(sys, Vec::new())?;
        w.mem.clear();
        w.mounts
            .push((b"/".to_vec(), Src::Project(project.to_vec())));
        w.project_only = true;
        w.limits = wasmi::StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(64 << 20)
            .tables(1)
            .table_elements(1 << 18)
            .trap_on_grow_failure(true)
            .build();
        Ok(w)
    }

    /// The whole SDK file `path`, at most `max` bytes. Its manifest size, when known, is
    /// reserved at once, so a 147 MB module is not copied while it grows.
    fn read_sdk(&mut self, path: &[u8], max: usize) -> Result<Vec<u8>, i64> {
        let hint = self.sdk.get(path).map_or(0, |&n| (n as usize).min(max));
        let mut out = Vec::new();
        out.try_reserve_exact(hint).map_err(|_| E_LIMIT)?;
        let h = self.sys.sdk_open(path)?;
        let mut buf = alloc::vec![0u8; READ_MAX];
        let r = loop {
            if out.len() > max {
                break Err(E_LIMIT);
            }
            match self.sys.sdk_read(h, out.len() as u64, &mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) if out.try_reserve(n).is_ok() => out.extend_from_slice(&buf[..n]),
                Ok(_) => break Err(E_LIMIT),
                Err(e) => break Err(e),
            }
        };
        self.sys.close(h);
        r.map(|()| out)
    }

    /// The whole file at the guest path `path`: how a module is loaded.
    pub fn load(&mut self, path: &[u8]) -> Result<Vec<u8>, String> {
        if self.project_only && path.starts_with(b"/") {
            return Err("expected a project-relative module".into());
        }
        let p = join(b"/", path.strip_prefix(b"/").unwrap_or(path))
            .map_err(|_| String::from("bad module path"))?;
        let name = String::from_utf8_lossy(&p).into_owned();
        let r = match self.at(&p) {
            At::Sdk(s) => self.read_sdk(&s, usize::MAX >> 1),
            At::Proj(f) => self.sys.read(&f),
            At::Mem => match self.mem.get(&p) {
                Some(Node::File(d)) => Ok(d.borrow().clone()),
                _ => Err(E_NOENT),
            },
            _ => Err(E_NOENT),
        };
        r.map_err(|e| format!("{name}: {}", error_name(e)))
    }

    /// The mount that holds `p`, the longest that matches.
    fn at(&self, p: &[u8]) -> At {
        let best = self
            .mounts
            .iter()
            .filter(|(m, _)| p == &m[..] || under(p, m).is_some())
            .max_by_key(|(m, _)| m.len());
        if let Some((m, src)) = best {
            let rest = under(p, m).unwrap_or(b"");
            return match src {
                Src::Sdk(sub) => At::Sdk(match (sub.is_empty(), rest.is_empty()) {
                    (_, true) => sub.clone(),
                    (true, false) => rest.to_vec(),
                    (false, false) => [&sub[..], b"/", rest].concat(),
                }),
                Src::Project(pr) if rest.is_empty() => At::ProjDir(pr.clone()),
                Src::Project(pr) if !rest.contains(&b'/') => {
                    At::Proj([&pr[..], b"/", rest].concat())
                }
                Src::Project(_) => At::Nothing,
            };
        }
        if p == b"/" || self.mem.contains_key(p) {
            At::Mem
        } else if self.mounts.iter().any(|(m, _)| under(m, p).is_some()) {
            At::Virt
        } else {
            At::Mem
        }
    }

    /// A kernel error as an errno, noted unless it only says a file is missing.
    fn kerr(&mut self, path: &[u8], e: i64) -> u16 {
        if e != E_NOENT {
            let t = [b"wasirt: ", path, b": ", error_name(e).as_bytes()].concat();
            self.sys.note(&t);
        }
        match e {
            E_NOENT => ENOENT,
            E_RIGHTS => EACCES,
            E_EXIST => EEXIST,
            E_INVAL => EINVAL,
            E_LIMIT => ENOSPC,
            _ => EIO,
        }
    }

    fn stat(&mut self, p: &[u8]) -> R<Kind> {
        match self.at(p) {
            At::Mem => match self.mem.get(p) {
                Some(Node::File(d)) => Ok(Kind::File(d.borrow().len() as u64)),
                Some(Node::Dir) => Ok(Kind::Dir),
                None if p == b"/" => Ok(Kind::Dir),
                None => Err(ENOENT),
            },
            At::Virt | At::ProjDir(_) => Ok(Kind::Dir),
            At::Sdk(s) => match self.sdk.get(&s) {
                Some(&n) => Ok(Kind::File(n)),
                None if s.is_empty() || self.sdk.keys().any(|k| under(k, &s).is_some()) => {
                    Ok(Kind::Dir)
                }
                None => Err(ENOENT),
            },
            At::Proj(f) => match self.sys.read(&f) {
                Ok(d) => Ok(Kind::File(d.len() as u64)),
                Err(e) => Err(self.kerr(&f, e)),
            },
            At::Nothing => Err(ENOENT),
        }
    }

    fn fd(&mut self, fd: i32) -> R<&mut Fd> {
        self.fds
            .get_mut(usize::try_from(fd).map_err(|_| EBADF)?)
            .and_then(Option::as_mut)
            .ok_or(EBADF)
    }

    /// The guest path `rel` from the directory `fd`, as read from memory.
    fn path(&mut self, m: &mut [u8], fd: i32, p: u32, n: u32) -> R<Vec<u8>> {
        if self.project_only && n > 4096 {
            return Err(ENOTCAPABLE);
        }
        let rel = sl(m, p, n)?;
        let d = self.fd(fd)?;
        if !matches!(d.obj, Obj::Dir) {
            return Err(ENOTDIR);
        }
        join(&d.path, rel)
    }

    /// A free descriptor, before anything is opened for it.
    fn slot(&mut self) -> R<usize> {
        match self.fds.iter().position(Option::is_none) {
            Some(i) => Ok(i),
            None if self.fds.len() < FDS_MAX => {
                self.fds.push(None);
                Ok(self.fds.len() - 1)
            }
            None => Err(EMFILE),
        }
    }

    /// Whether `p`'s parent is a directory new entries may go in: in memory or above a mount.
    fn mem_parent(&mut self, p: &[u8]) -> R<()> {
        match self.at(parent(p)) {
            At::Mem | At::Virt => match self.stat(parent(p))? {
                Kind::Dir => Ok(()),
                Kind::File(_) => Err(ENOTDIR),
            },
            At::Sdk(_) => Err(EROFS),
            _ => Err(EPERM),
        }
    }

    fn open(&mut self, p: Vec<u8>, oflags: i32, rights: i64, fdflags: i32) -> R<u32> {
        let write = rights & RIGHT_FD_WRITE != 0 || oflags & (O_CREAT | O_TRUNC) != 0;
        let dir_only = oflags & O_DIRECTORY != 0;
        let slot = self.slot()?;
        let obj = match self.at(&p) {
            At::Mem => match self.mem.get(&p) {
                Some(Node::File(d)) => {
                    if oflags & (O_CREAT | O_EXCL) == O_CREAT | O_EXCL {
                        return Err(EEXIST);
                    }
                    if dir_only {
                        return Err(ENOTDIR);
                    }
                    if oflags & O_TRUNC != 0 {
                        d.borrow_mut().clear();
                    }
                    Obj::File(d.clone(), None)
                }
                Some(Node::Dir) => Obj::Dir,
                None if p == b"/" => Obj::Dir,
                None if oflags & O_CREAT != 0 && !dir_only => {
                    self.mem_parent(&p)?;
                    let d = Data::default();
                    self.mem.insert(p.clone(), Node::File(d.clone()));
                    Obj::File(d, None)
                }
                None => return Err(ENOENT),
            },
            At::Virt | At::ProjDir(_) => Obj::Dir,
            At::Nothing => return Err(ENOENT),
            At::Sdk(s) => match self.stat(&p) {
                Ok(Kind::Dir) => Obj::Dir,
                Ok(Kind::File(_)) if write => return Err(EROFS),
                Ok(Kind::File(_)) if dir_only => return Err(ENOTDIR),
                Ok(Kind::File(n)) => match self.sys.sdk_open(&s) {
                    Ok(h) => Obj::Sdk(h, n),
                    Err(e) => return Err(self.kerr(&s, e)),
                },
                Err(ENOENT) if oflags & O_CREAT != 0 => return Err(EROFS),
                Err(e) => return Err(e),
            },
            At::Proj(f) => {
                if dir_only {
                    return Err(ENOTDIR);
                }
                let old = match self.sys.read(&f) {
                    Ok(d) if oflags & (O_CREAT | O_EXCL) == O_CREAT | O_EXCL => {
                        drop(d);
                        return Err(EEXIST);
                    }
                    Ok(d) => d,
                    Err(E_NOENT) if oflags & O_CREAT != 0 => Vec::new(),
                    Err(e) => return Err(self.kerr(&f, e)),
                };
                let h = if write {
                    Some(self.sys.create(&f).map_err(|e| self.kerr(&f, e))?)
                } else {
                    None
                };
                let data = if oflags & O_TRUNC != 0 {
                    Vec::new()
                } else {
                    old
                };
                Obj::File(Rc::new(RefCell::new(data)), h)
            }
        };
        if matches!(obj, Obj::Dir) && write {
            return Err(EISDIR);
        }
        self.fds[slot] = Some(Fd {
            path: p,
            obj,
            pos: 0,
            append: fdflags & FD_APPEND != 0,
            write,
        });
        Ok(slot as u32)
    }

    fn close(&mut self, fd: i32) -> R<()> {
        self.fd(fd)?;
        let f = self.fds[fd as usize].take().ok_or(EBADF)?;
        match f.obj {
            Obj::File(d, Some(h)) => {
                let data = d.borrow();
                self.sys.commit(h, &data).map_err(|e| self.kerr(&f.path, e))
            }
            Obj::Sdk(h, _) => {
                self.sys.close(h);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Reads up to `n` bytes into `buf` from the descriptor's position.
    fn read(&mut self, fd: i32, buf: &mut [u8], may_receive: bool) -> R<usize> {
        let Wasi { fds, sys, .. } = self;
        let f = fds
            .get_mut(usize::try_from(fd).map_err(|_| EBADF)?)
            .and_then(Option::as_mut)
            .ok_or(EBADF)?;
        let n = match &mut f.obj {
            Obj::Stdin(pending) => {
                // Once any iovec made progress, drain only the current message.
                if pending.is_empty() && self.project_only && may_receive && !buf.is_empty() {
                    *pending = sys.input().map_err(|_| EIO)?;
                }
                let n = pending.len().min(buf.len());
                buf[..n].copy_from_slice(&pending[..n]);
                pending.drain(..n);
                n
            }
            Obj::Out(_) => return Err(EBADF),
            Obj::Dir => return Err(EISDIR),
            Obj::File(d, _) => {
                let d = d.borrow();
                let at = (f.pos as usize).min(d.len());
                let n = buf.len().min(d.len() - at);
                buf[..n].copy_from_slice(&d[at..at + n]);
                n
            }
            &mut Obj::Sdk(h, size) => {
                let want = (size.saturating_sub(f.pos)).min(buf.len() as u64) as usize;
                let mut done = 0;
                while done < want {
                    let end = want.min(done + READ_MAX);
                    match sys.sdk_read(h, f.pos + done as u64, &mut buf[done..end]) {
                        Ok(0) => break,
                        Ok(k) => done += k,
                        Err(_) => return Err(EIO),
                    }
                }
                done
            }
        };
        f.pos += n as u64;
        Ok(n)
    }

    fn write(&mut self, fd: i32, bytes: &[u8]) -> R<usize> {
        let Wasi { fds, sys, .. } = self;
        let f = fds
            .get_mut(usize::try_from(fd).map_err(|_| EBADF)?)
            .and_then(Option::as_mut)
            .ok_or(EBADF)?;
        match &f.obj {
            &Obj::Out(n) if self.project_only => return sys.try_output(n, bytes).map_err(|_| EIO),
            &Obj::Out(n) => {
                sys.output(n, bytes);
                f.pos += bytes.len() as u64;
            }
            Obj::File(d, _) if f.write => {
                if bytes.is_empty() {
                    return Ok(0);
                }
                let mut d = d.borrow_mut();
                let at = if f.append {
                    d.len()
                } else {
                    usize::try_from(f.pos).map_err(|_| EFAULT)?
                };
                let end = at.checked_add(bytes.len()).ok_or(ENOSPC)?;
                if end > d.len() {
                    resize_file(&mut d, end, self.project_only)?;
                }
                d[at..end].copy_from_slice(bytes);
                f.pos = end as u64;
            }
            _ => return Err(EBADF),
        }
        Ok(bytes.len())
    }

    fn readv(&mut self, fd: i32, m: &mut [u8], buffers: Vec<(u32, u32)>) -> R<u32> {
        let mut total = 0;
        for (p, len) in buffers {
            let got = self.read(fd, sl(m, p, len)?, total == 0)?;
            total += got;
            if got < len as usize {
                break;
            }
        }
        Ok(total as u32)
    }

    fn writev(&mut self, fd: i32, m: &mut [u8], buffers: Vec<(u32, u32)>) -> R<u32> {
        let mut total = 0;
        for (p, len) in buffers {
            let sent = match self.write(fd, sl(m, p, len)?) {
                Err(EIO | ENOSPC) if total != 0 => break,
                result => result?,
            };
            total += sent;
            if sent < len as usize {
                break;
            }
        }
        Ok(total as u32)
    }

    fn set_size(&mut self, fd: i32, size: i64) -> R<()> {
        let project_only = self.project_only;
        let f = self.fd(fd)?;
        match &f.obj {
            Obj::File(d, _) if f.write => {
                let size = usize::try_from(size).map_err(|_| EINVAL)?;
                resize_file(&mut d.borrow_mut(), size, project_only)
            }
            _ => Err(EBADF),
        }
    }

    fn size(&mut self, fd: i32) -> R<Kind> {
        match &self.fd(fd)?.obj {
            Obj::Dir => Ok(Kind::Dir),
            Obj::File(d, _) => Ok(Kind::File(d.borrow().len() as u64)),
            &Obj::Sdk(_, n) => Ok(Kind::File(n)),
            _ => Ok(Kind::File(0)),
        }
    }

    /// The entries of the directory `p`, name and file type, in name order.
    fn entries(&mut self, p: &[u8]) -> R<Vec<(Vec<u8>, u8)>> {
        let mut out: BTreeMap<Vec<u8>, u8> = BTreeMap::new();
        let mut add = |rest: &[u8], file: bool| {
            let (name, deeper) = match rest.iter().position(|&c| c == b'/') {
                Some(i) => (&rest[..i], true),
                None => (rest, false),
            };
            out.insert(name.to_vec(), if file && !deeper { FILE } else { DIR });
        };
        match self.at(p) {
            At::Sdk(s) => {
                for k in self.sdk.keys() {
                    if let Some(r) = under(k, &s) {
                        add(r, true);
                    }
                }
            }
            At::ProjDir(pr) => match self.sys.list(&pr) {
                Ok(names) => names.iter().for_each(|n| add(n, true)),
                Err(e) => return Err(self.kerr(&pr, e)),
            },
            At::Proj(_) | At::Nothing => return Err(ENOTDIR),
            At::Mem | At::Virt => {
                for (k, n) in &self.mem {
                    if let Some(r) = under(k, p).filter(|r| !r.contains(&b'/')) {
                        add(r, matches!(n, Node::File(_)));
                    }
                }
                for (m, _) in &self.mounts {
                    if let Some(r) = under(m, p) {
                        add(r, false);
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    fn mkdir(&mut self, p: Vec<u8>) -> R<()> {
        if self.stat(&p).is_ok() {
            return Err(EEXIST);
        }
        match self.at(&p) {
            At::Mem => {
                self.mem_parent(&p)?;
                self.mem.insert(p, Node::Dir);
                Ok(())
            }
            At::Sdk(_) => Err(EROFS),
            _ => Err(EPERM),
        }
    }

    fn rmdir(&mut self, p: Vec<u8>) -> R<()> {
        match (self.at(&p), self.mem.get(&p)) {
            (At::Mem, Some(Node::Dir)) => {
                if self.mem.keys().any(|k| under(k, &p).is_some()) {
                    return Err(ENOTEMPTY);
                }
                self.mem.remove(&p);
                Ok(())
            }
            (At::Mem, Some(Node::File(_))) => Err(ENOTDIR),
            (At::Mem, None) => Err(ENOENT),
            (At::Sdk(_), _) => Err(EROFS),
            _ => Err(EPERM),
        }
    }

    fn unlink(&mut self, p: Vec<u8>) -> R<()> {
        match self.at(&p) {
            At::Mem => match self.mem.get(&p) {
                Some(Node::File(_)) => {
                    self.mem.remove(&p);
                    Ok(())
                }
                Some(Node::Dir) => Err(EISDIR),
                None => Err(ENOENT),
            },
            At::Proj(f) => self.sys.remove(&f).map_err(|e| self.kerr(&f, e)),
            At::Sdk(_) => Err(EROFS),
            At::Nothing => Err(ENOENT),
            _ => Err(EISDIR),
        }
    }

    fn rename(&mut self, a: Vec<u8>, b: Vec<u8>) -> R<()> {
        match (self.at(&a), self.at(&b)) {
            (At::Mem, At::Mem) => {
                let dir = match self.mem.get(&a) {
                    Some(n) => matches!(n, Node::Dir),
                    None => return Err(ENOENT),
                };
                if a == b {
                    return Ok(());
                }
                if under(&b, &a).is_some() || b == b"/" {
                    return Err(EINVAL); // into its own subtree, or over the root
                }
                self.mem_parent(&b)?;
                // POSIX: a file replaces a file, a directory an empty directory.
                match (dir, self.mem.get(&b)) {
                    (_, None) => {}
                    (false, Some(Node::File(_))) => {}
                    (false, Some(Node::Dir)) => return Err(EISDIR),
                    (true, Some(Node::File(_))) => return Err(ENOTDIR),
                    (true, Some(Node::Dir)) => {
                        if self.mem.keys().any(|k| under(k, &b).is_some()) {
                            return Err(ENOTEMPTY);
                        }
                    }
                }
                let moved: Vec<Vec<u8>> = self
                    .mem
                    .keys()
                    .filter(|k| **k == a || under(k, &a).is_some())
                    .cloned()
                    .collect();
                for k in moved {
                    if let Some(n) = self.mem.remove(&k) {
                        self.mem.insert([&b[..], &k[a.len()..]].concat(), n);
                    }
                }
                Ok(())
            }
            (At::Proj(x), At::Proj(y)) => self.sys.rename(&x, &y).map_err(|e| self.kerr(&x, e)),
            (At::Sdk(_), _) | (_, At::Sdk(_)) => Err(EROFS),
            _ => Err(EXDEV),
        }
    }

    fn random(&mut self, bytes: &mut [u8]) -> R<()> {
        if self.project_only {
            return self.sys.entropy(bytes).ok_or(EIO);
        }
        for byte in bytes {
            *byte = self.next_random();
        }
        Ok(())
    }

    fn time(&mut self, id: i32) -> R<u64> {
        match id {
            0 | 1 if self.project_only => self.sys.project_time(id == 0).ok_or(EIO),
            2 | 3 if self.project_only => Err(ENOTSUP),
            0..=3 => Ok(self.sys.now(id == 0)),
            _ => Err(EINVAL),
        }
    }

    fn next_random(&mut self) -> u8 {
        // xorshift64*: names of temporary files and hash seeds, not secrets.
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 56) as u8
    }

    /// Runs the module `wasm` with `args` (the first is its name) and `env`; its exit status,
    /// or why it trapped. Descriptors 0 to 2 are the streams and 3 the directory `/`.
    pub fn run(
        self,
        wasm: Vec<u8>,
        args: Vec<Vec<u8>>,
        env: Vec<Vec<u8>>,
    ) -> (Self, Result<i32, String>) {
        let mut cfg = wasmi::Config::default();
        cfg.compilation_mode(wasmi::CompilationMode::LazyTranslation);
        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, &wasm);
        drop(wasm);
        let mut w = self;
        w.fds.clear();
        let root = |obj, path: &[u8]| {
            Some(Fd {
                path: path.to_vec(),
                obj,
                pos: 0,
                append: false,
                write: true,
            })
        };
        w.fds.push(root(Obj::Stdin(Vec::new()), b"<stdin>"));
        w.fds.push(root(Obj::Out(1), b"<stdout>"));
        w.fds.push(root(Obj::Out(2), b"<stderr>"));
        w.fds.push(root(Obj::Dir, b"/"));
        w.args = args;
        w.env = env;
        let module = match module {
            Ok(m) => m,
            Err(e) => return (w, Err(format!("invalid module: {e}"))),
        };
        let mut store = Store::new(&engine, w);
        if store.data().project_only {
            store.limiter(|w| &mut w.limits);
        }
        let r = instantiate(&engine, &module, &mut store).and_then(|i| {
            i.get_typed_func::<(), ()>(&store, "_start")
                .map_err(|e| format!("no _start: {e}"))
                .map(|f| f.call(&mut store, ()))
        });
        let r = match r {
            Ok(Ok(())) => Ok(0),
            Ok(Err(e)) => match e.i32_exit_status() {
                Some(s) => Ok(s),
                None => Err(format!("trap: {e}")),
            },
            Err(e) => Err(e),
        };
        let mut w = store.into_data();
        // Files a module left open are closed as at its exit: a project file it wrote is kept.
        // After a trap one is not: its write handle stays open, and the kernel drops it unwritten
        // when the process ends, so the file stays as it was (the runtime stops at a trap).
        for i in 0..w.fds.len() {
            match (&r, &w.fds[i]) {
                (
                    Err(_),
                    Some(Fd {
                        obj: Obj::File(_, Some(_)),
                        ..
                    }),
                ) => w.fds[i] = None,
                _ => {
                    let _ = w.close(i as i32);
                }
            }
        }
        (w, r)
    }
}

/// The memory a call works on and the runtime's state.
fn memory<'a>(c: &'a mut Caller<'_, Wasi>) -> Result<(&'a mut [u8], &'a mut Wasi), Error> {
    let m = c
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| Error::new("the module exports no memory"))?;
    Ok(m.data_and_store_mut(c))
}

fn ret(r: R<()>) -> Result<i32, Error> {
    Ok(match r {
        Ok(()) => 0,
        Err(e) => i32::from(e),
    })
}

/// Validate the count destination and all buffers before irreversible stream I/O.
fn iovecs(m: &mut [u8], iovs: u32, n: u32, out: u32) -> R<Vec<(u32, u32)>> {
    if n > 1024 {
        return Err(EINVAL);
    }
    sl(m, out, 4)?;
    (0..n)
        .map(|i| {
            let at = iovs
                .checked_add(i.checked_mul(8).ok_or(EFAULT)?)
                .ok_or(EFAULT)?;
            let p = get32(m, at)?;
            let len = get32(m, at.checked_add(4).ok_or(EFAULT)?)?;
            sl(m, p, len)?;
            Ok((p, len))
        })
        .collect()
}

/// Writes the strings at `ptrs` (their addresses) and `buf` (their bytes, each with a NUL).
fn strings(m: &mut [u8], list: &[Vec<u8>], ptrs: u32, buf: u32) -> R<()> {
    let mut at = buf;
    for (i, s) in list.iter().enumerate() {
        put32(m, ptrs.wrapping_add(4 * i as u32), at)?;
        let n = s.len() as u32 + 1;
        let b = sl(m, at, n)?;
        b[..s.len()].copy_from_slice(s);
        b[s.len()] = 0;
        at = at.checked_add(n).ok_or(EFAULT)?;
    }
    Ok(())
}

fn sizes(m: &mut [u8], list: &[Vec<u8>], count: u32, bytes: u32) -> R<()> {
    put32(m, count, list.len() as u32)?;
    put32(m, bytes, list.iter().map(|s| s.len() as u32 + 1).sum())
}

macro_rules! wasi {
    ($l:expr, $name:literal, |$w:ident, $m:ident $(, $a:ident : $t:ty)*| $body:expr) => {
        $l.func_wrap(
            "wasi_snapshot_preview1",
            $name,
            |mut caller: Caller<'_, Wasi>, $($a: $t),*| -> Result<i32, Error> {
                let ($m, $w) = memory(&mut caller)?;
                // The closure gives the body `?` and `return` for its errno.
                #[allow(clippy::redundant_closure_call)]
                let r = (|| -> R<()> { $body })();
                ret(r)
            },
        )
        .map_err(|e| format!("{e}"))?;
    };
}

fn instantiate(
    engine: &Engine,
    module: &Module,
    store: &mut Store<Wasi>,
) -> Result<wasmi::Instance, String> {
    let mut l = Linker::<Wasi>::new(engine);
    wasi!(l, "args_sizes_get", |w, m, n: i32, b: i32| sizes(
        m, &w.args, n as u32, b as u32
    ));
    wasi!(l, "args_get", |w, m, p: i32, b: i32| strings(
        m, &w.args, p as u32, b as u32
    ));
    wasi!(l, "environ_sizes_get", |w, m, n: i32, b: i32| sizes(
        m, &w.env, n as u32, b as u32
    ));
    wasi!(l, "environ_get", |w, m, p: i32, b: i32| strings(
        m, &w.env, p as u32, b as u32
    ));
    wasi!(l, "clock_time_get", |w, m, id: i32, _p: i64, out: i32| {
        put64(m, out as u32, w.time(id)?)
    });
    wasi!(l, "random_get", |w, m, p: i32, n: i32| {
        w.random(sl(m, p as u32, n as u32)?)
    });
    wasi!(l, "sched_yield", |_w, _m| Ok(()));
    l.func_wrap(
        "wasi_snapshot_preview1",
        "proc_exit",
        |_: Caller<'_, Wasi>, code: i32| -> Result<(), Error> { Err(Error::i32_exit(code)) },
    )
    .map_err(|e| format!("{e}"))?;
    wasi!(l, "fd_close", |w, _m, fd: i32| w.close(fd));
    wasi!(l, "fd_read", |w,
                         m,
                         fd: i32,
                         iovs: i32,
                         n: i32,
                         out: i32| {
        let buffers = iovecs(m, iovs as u32, n as u32, out as u32)?;
        let total = w.readv(fd, m, buffers)?;
        put32(m, out as u32, total)
    });
    wasi!(l, "fd_write", |w,
                          m,
                          fd: i32,
                          iovs: i32,
                          n: i32,
                          out: i32| {
        let buffers = iovecs(m, iovs as u32, n as u32, out as u32)?;
        let total = w.writev(fd, m, buffers)?;
        put32(m, out as u32, total)
    });
    wasi!(l, "fd_seek", |w,
                         m,
                         fd: i32,
                         off: i64,
                         whence: i32,
                         out: i32| {
        let size = match w.size(fd)? {
            Kind::File(n) => n,
            Kind::Dir => return Err(EISDIR),
        };
        let f = w.fd(fd)?;
        if matches!(f.obj, Obj::Stdin(_) | Obj::Out(_)) {
            return Err(ESPIPE);
        }
        let base = match whence {
            0 => 0,
            1 => f.pos as i64,
            2 => size as i64,
            _ => return Err(EINVAL),
        };
        let at = base.checked_add(off).filter(|&a| a >= 0).ok_or(EINVAL)?;
        f.pos = at as u64;
        put64(m, out as u32, at as u64)
    });
    wasi!(l, "fd_fdstat_get", |w, m, fd: i32, out: i32| {
        let f = w.fd(fd)?;
        let ty = match f.obj {
            Obj::Stdin(_) | Obj::Out(_) => CHAR,
            Obj::Dir => DIR,
            _ => FILE,
        };
        let append = u16::from(f.append);
        let b = sl(m, out as u32, 24)?;
        b.fill(0);
        b[0] = ty;
        b[2..4].copy_from_slice(&append.to_le_bytes());
        b[8..16].copy_from_slice(&RIGHTS_ALL.to_le_bytes());
        b[16..24].copy_from_slice(&RIGHTS_ALL.to_le_bytes());
        Ok(())
    });
    wasi!(l, "fd_fdstat_set_flags", |w, _m, fd: i32, flags: i32| {
        w.fd(fd)?.append = flags & FD_APPEND != 0;
        Ok(())
    });
    wasi!(l, "fd_filestat_get", |w, m, fd: i32, out: i32| {
        let k = w.size(fd)?;
        let p = w.fd(fd)?.path.clone();
        filestat(m, out as u32, &p, &k)
    });
    wasi!(l, "fd_filestat_set_size", |w, _m, fd: i32, size: i64| {
        w.set_size(fd, size)
    });
    wasi!(l, "fd_prestat_get", |w, m, fd: i32, out: i32| {
        if fd as usize != ROOT_FD || w.fd(fd)?.path != b"/" {
            return Err(EBADF);
        }
        put32(m, out as u32, 0)?;
        put32(m, out as u32 + 4, 1)
    });
    wasi!(l, "fd_prestat_dir_name", |w, m, fd: i32, p: i32, n: i32| {
        if fd as usize != ROOT_FD || w.fd(fd)?.path != b"/" {
            return Err(EBADF);
        }
        if n < 1 {
            return Err(EINVAL);
        }
        sl(m, p as u32, 1)?[0] = b'/';
        Ok(())
    });
    wasi!(l, "fd_readdir", |w,
                            m,
                            fd: i32,
                            buf: i32,
                            len: i32,
                            cookie: i64,
                            out: i32| {
        let p = w.fd(fd)?.path.clone();
        if !matches!(w.fd(fd)?.obj, Obj::Dir) {
            return Err(ENOTDIR);
        }
        let es = w.entries(&p)?;
        // The guest's size and cookie are unsigned; read as signed, large ones would be negative.
        let len = len as u32 as usize;
        let mut bytes = Vec::new();
        for (i, (name, ty)) in es.iter().enumerate().skip(cookie as u64 as usize) {
            let mut d = [0u8; 24];
            d[..8].copy_from_slice(&(i as u64 + 1).to_le_bytes());
            d[8..16].copy_from_slice(&ino(&[&p[..], b"/", name].concat()).to_le_bytes());
            d[16..20].copy_from_slice(&(name.len() as u32).to_le_bytes());
            d[20] = *ty;
            bytes.extend_from_slice(&d);
            bytes.extend_from_slice(name);
            if bytes.len() >= len {
                break;
            }
        }
        // A full buffer tells the caller to read on from the last whole entry's cookie.
        let n = bytes.len().min(len);
        sl(m, buf as u32, n as u32)?.copy_from_slice(&bytes[..n]);
        put32(m, out as u32, n as u32)
    });
    wasi!(l, "path_open", |w,
                           m,
                           fd: i32,
                           _df: i32,
                           p: i32,
                           n: i32,
                           of: i32,
                           rb: i64,
                           _ri: i64,
                           ff: i32,
                           out: i32| {
        let p = w.path(m, fd, p as u32, n as u32)?;
        sl(m, out as u32, 4)?;
        let new = w.open(p, of, rb, ff)?;
        put32(m, out as u32, new)
    });
    wasi!(
        l,
        "path_filestat_get",
        |w, m, fd: i32, _f: i32, p: i32, n: i32, out: i32| {
            let p = w.path(m, fd, p as u32, n as u32)?;
            let k = w.stat(&p)?;
            filestat(m, out as u32, &p, &k)
        }
    );
    wasi!(
        l,
        "path_create_directory",
        |w, m, fd: i32, p: i32, n: i32| {
            let p = w.path(m, fd, p as u32, n as u32)?;
            w.mkdir(p)
        }
    );
    wasi!(
        l,
        "path_remove_directory",
        |w, m, fd: i32, p: i32, n: i32| {
            let p = w.path(m, fd, p as u32, n as u32)?;
            w.rmdir(p)
        }
    );
    wasi!(l, "path_unlink_file", |w, m, fd: i32, p: i32, n: i32| {
        let p = w.path(m, fd, p as u32, n as u32)?;
        w.unlink(p)
    });
    wasi!(l, "path_rename", |w,
                             m,
                             fa: i32,
                             pa: i32,
                             na: i32,
                             fb: i32,
                             pb: i32,
                             nb: i32| {
        let a = w.path(m, fa, pa as u32, na as u32)?;
        let b = w.path(m, fb, pb as u32, nb as u32)?;
        w.rename(a, b)
    });
    wasi!(l, "path_readlink", |w,
                               m,
                               fd: i32,
                               p: i32,
                               n: i32,
                               _b: i32,
                               _bl: i32,
                               _o: i32| {
        // No links: an existing path is not one.
        let p = w.path(m, fd, p as u32, n as u32)?;
        w.stat(&p)?;
        Err(EINVAL)
    });
    wasi!(l, "path_link", |_w,
                           _m,
                           _a: i32,
                           _b: i32,
                           _c: i32,
                           _d: i32,
                           _e: i32,
                           _f: i32,
                           _g: i32| {
        Err(ENOTSUP)
    });
    for imp in module.imports() {
        let wasi = imp.module() == "wasi_snapshot_preview1" && CALLS.contains(&imp.name());
        if let (false, ExternType::Func(ty)) = (wasi, imp.ty()) {
            let name = format!("{}::{}", imp.module(), imp.name());
            l.func_new(imp.module(), imp.name(), ty.clone(), move |_, _, _| {
                Err(Error::new(format!("call outside the recorded set: {name}")))
            })
            .map_err(|e| format!("{e}"))?;
        }
    }
    l.instantiate_and_start(store, module)
        .map_err(|e| format!("instantiation: {e}"))
}

#[cfg(test)]
mod tests;
