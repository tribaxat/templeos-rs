//! The workspace and installation services of AD8 (#43, docs/AD8-Install.md): projects in the
//! file service's directory, their checkpoints, and applications installed from a project's
//! manifest. Every call that writes drive C does it in one `disk` call, so it is one journal
//! transaction (I59): after a crash the drive holds the state before the call or after it.
//! Each call reads what it needs first and writes only once every check has passed.
use super::{
    FILES_DIR, Img, copy_in, copy_out, disk, read_exact, read_file, ring3, spawn, state,
    supervisor, writable,
};
use crate::log;
use alloc::vec::Vec;
use core::ptr::null_mut;
use klib::sys::*;
use klib::{app, dsk};

/// Each project's checkpoints, numbered from 1: `<project>/<n>/`.
const HISTORY: &[u8] = b"C:/Modern/History/";
/// Each installed application: `<name>/App.ELF` and its manifest `<name>/App.TXT`.
const APPS: &[u8] = b"C:/Modern/Apps/";
/// The manifest a project gives `app_install`.
const MANIFEST: &[u8] = b"App.TXT";
/// Files of a project a checkpoint or a restore copies: with `FILE_MAX` each, 2 MiB, which
/// keeps the call one transaction (the journal holds 16,131 blocks, AD8-Durability.md).
const PROJECT_FILES: usize = 32;
/// Entries `dir_list` returns at most, each kind.
const DIR_ENTRIES: usize = 4096;
/// Bytes of an installed image.
const APP_MAX: usize = 1 << 20;

type Files = Vec<(Vec<u8>, Vec<u8>)>;

/// The name of `len` bytes at `ptr`, copied once and checked (`app::name`).
fn name_in(ptr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > app::NAME_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; app::NAME_MAX];
    let name = &mut buf[..len as usize];
    copy_in(ptr, name)?;
    app::name(name)?;
    Ok(name.to_vec())
}

/// The names of the files (or, with `dirs`, the directories but `.` and `..`) directly in
/// `dir`, which ends in `/`; none when it does not exist. At most `max + 1` are kept, so a
/// caller that refuses more than `max` holds no more than that.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn list(
    cx: &dsk::Ctx,
    dir: &[u8],
    dirs: bool,
    max: usize,
) -> Result<Vec<Vec<u8>>, dsk::Throw> {
    // SAFETY: the caller's; the list's nodes are live until `dir_tree_del`.
    unsafe {
        let all = dsk::files_find(cx, &[dir, b"*"].concat(), 0)?;
        let (mut out, mut e) = (Vec::new(), all);
        while !e.is_null() {
            let is_dir = (*e).attr as i64 & klib::hc::RS_ATTR_DIR != 0;
            let n = &(*e).name;
            let n = &n[..n.iter().position(|&c| c == 0).unwrap_or(n.len())];
            if is_dir == dirs && n.first() != Some(&b'.') && out.len() <= max {
                out.push(n.to_vec());
            }
            e = (*e).next;
        }
        dsk::dir_tree_del(all);
        Ok(out)
    }
}

/// Every file directly in `dir` (ending in `/`) with its content: `E_NOENT` when `dir` does
/// not exist, `E_LIMIT` past `PROJECT_FILES` files or for a file the service cannot read.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn read_all(cx: &dsk::Ctx, dir: &[u8]) -> Result<Result<Files, i64>, dsk::Throw> {
    // SAFETY: the caller's.
    unsafe {
        if !dsk::is_dir(cx, &dir[..dir.len() - 1])? {
            return Ok(Err(E_NOENT));
        }
        let names = list(cx, dir, false, PROJECT_FILES)?;
        if names.len() > PROJECT_FILES {
            return Ok(Err(E_LIMIT));
        }
        let mut out = Vec::new();
        for n in names {
            // A name from the disk, which HolyC code can write: only one the service admits is
            // joined into a path, so no entry reaches outside the directories copied to.
            if app::name(&n).is_err() {
                return Ok(Err(E_LIMIT));
            }
            match read_exact(cx, &[dir, &n].concat(), FILE_MAX)? {
                Ok(data) => out.push((n, data)),
                Err(_) => return Ok(Err(E_LIMIT)), // compressed, too big or no heap
            }
        }
        Ok(Ok(out))
    }
}

/// Writes `files` into `dir` (ending in `/`), making it and the directories above it.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn write_all(cx: &dsk::Ctx, dir: &[u8], files: &Files) -> Result<(), dsk::Throw> {
    // SAFETY: the caller's.
    unsafe {
        mkdirs(cx, dir)?;
        for (n, data) in files {
            if dsk::file_write(cx, &[dir, n].concat(), data, 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
        }
        Ok(())
    }
}

/// Makes the directory `dir` (ending in `/`) and those above it that do not exist.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn mkdirs(cx: &dsk::Ctx, dir: &[u8]) -> Result<(), dsk::Throw> {
    // SAFETY: the caller's; a context made is deleted.
    unsafe {
        let dirc = dsk::dir_context_new(cx, dir, false, true, false)?;
        if dirc.is_null() {
            return Err(dsk::Throw::File);
        }
        dsk::dir_context_del(cx, dirc, true)
    }
}

/// `file_open`'s check of a path to write: a file in a project needs the project, and no
/// directory may be replaced by a file. `E_NOENT` or `E_EXIST`.
pub(super) fn writable_path(path: &[u8]) -> Result<(), i64> {
    let project = path[FILES_DIR.len()..].iter().position(|&c| c == b'/');
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if let Some(i) = project
            && !dsk::is_dir(cx, &path[..FILES_DIR.len() + i])?
        {
            return Ok(Err(E_NOENT));
        }
        Ok(if dsk::is_dir(cx, path)? {
            Err(E_EXIST)
        } else {
            Ok(())
        })
    })?
}

/// `project_create(name, len)`: makes the project `name`, a directory of the file service.
/// `E_EXIST` when a file or directory of that name exists.
pub(super) fn project_create(ptr: u64, len: u64) -> Result<i64, i64> {
    let p = name_in(ptr, len)?;
    let dir = [FILES_DIR, &p, b"/"].concat();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if dsk::file_find(cx, &dir[..dir.len() - 1], null_mut(), 0)? {
            return Ok(Err(E_EXIST));
        }
        mkdirs(cx, &dir).map(|()| Ok(0))
    })?
}

/// The number of the next checkpoint: one more than the highest in `hist`.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn next(cx: &dsk::Ctx, hist: &[u8]) -> Result<u32, dsk::Throw> {
    // SAFETY: the caller's.
    let names = unsafe { list(cx, hist, true, usize::MAX) }?;
    let n = names
        .iter()
        .filter_map(|n| core::str::from_utf8(n).ok()?.parse::<u32>().ok());
    Ok(n.max().unwrap_or(0).saturating_add(1))
}

/// `checkpoint(project, len)`: copies the project's files into its next checkpoint and
/// returns its number, from 1. A checkpoint is never changed or removed.
pub(super) fn checkpoint(ptr: u64, len: u64) -> Result<i64, i64> {
    let p = name_in(ptr, len)?;
    let dir = [FILES_DIR, &p, b"/"].concat();
    let hist = [HISTORY, &p, b"/"].concat();
    // SAFETY: `disk`'s context.
    let (files, n) = disk(|cx| unsafe {
        let n = next(cx, &hist)?;
        Ok(read_all(cx, &dir)?.map(|f| (f, n)))
    })??;
    if n == u32::MAX {
        return Err(E_LIMIT);
    }
    let to = [&hist[..], alloc::format!("{n}/").as_bytes()].concat();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe { write_all(cx, &to, &files) })?;
    log!(
        "checkpoint {n} of project {}",
        core::str::from_utf8(&p).unwrap_or("?")
    );
    Ok(n as i64)
}

/// `restore(project, len, n)`: the project's files become those of its checkpoint `n`; files
/// the checkpoint lacks are deleted. `E_NOENT` without the project or the checkpoint.
pub(super) fn restore(ptr: u64, len: u64, n: u64) -> Result<i64, i64> {
    let p = name_in(ptr, len)?;
    let dir = [FILES_DIR, &p, b"/"].concat();
    let from = [HISTORY, &p, b"/", alloc::format!("{n}/").as_bytes()].concat();
    // SAFETY: `disk`'s context.
    let files = disk(|cx| unsafe {
        if !dsk::is_dir(cx, &dir[..dir.len() - 1])? {
            return Ok(Err(E_NOENT));
        }
        read_all(cx, &from)
    })??;
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        dsk::del(cx, &[&dir[..], b"*"].concat(), false, false)?;
        write_all(cx, &dir, &files)
    })?;
    Ok(0)
}

/// `Manifest::check` on the load stack: `elf::check_app` needs more than a process's 16 KiB
/// kernel stack in a debug build, as in `super::load`.
fn check(m: &app::Manifest, image: &[u8]) -> Result<(), i64> {
    let mut r = Err(E_INVAL);
    let top = state().load_top;
    // SAFETY: the load stack is heap memory used by nothing else, and one load or check runs
    // at a time: interrupts are off and neither switches processes.
    unsafe { ring3::call_on(top, || r = m.check(image)) };
    r
}

/// The installed manifest and image of `name`, checked against each other and the name.
fn installed(name: &[u8]) -> Result<(Vec<u8>, Vec<u8>), i64> {
    let dir = [APPS, name, b"/"].concat();
    let text = read_file(&[&dir[..], MANIFEST].concat(), app::MANIFEST_MAX)?;
    let image = read_file(&[&dir[..], b"App.ELF"].concat(), APP_MAX)?;
    let m = app::manifest(&text)?;
    check(&m, &image)?;
    if m.name != name {
        return Err(E_INVAL);
    }
    Ok((text, image))
}

/// `app_install(project, len, index)`, the supervisor only: installs image `index` of
/// `/Modern/Run.TXT` as the application the project's `App.TXT` describes, which must name
/// that image exactly and a version above the one installed (`E_EXIST` otherwise, so a
/// repeated install changes nothing). The image and the manifest replace the installed ones
/// in one transaction.
pub(super) fn app_install(ptr: u64, len: u64, index: u64) -> Result<i64, i64> {
    supervisor()?;
    let p = name_in(ptr, len)?;
    let index = super::image(index)?;
    let text = read_file(&[FILES_DIR, &p, b"/", MANIFEST].concat(), app::MANIFEST_MAX)?;
    let image: &[u8] = &state().images[index].elf;
    let m = app::manifest(&text).and_then(|m| {
        if image.len() > APP_MAX {
            return Err(E_LIMIT);
        }
        check(&m, image).map(|()| m)
    });
    let m = m.inspect_err(|e| log!("app install refused: image {index}: manifest error {e}"))?;
    let dir = [APPS, m.name, b"/"].concat();
    let now = match read_file(&[&dir[..], MANIFEST].concat(), app::MANIFEST_MAX) {
        Ok(old) => app::manifest(&old).map_or(0, |o| o.version),
        Err(E_NOENT) => 0,
        Err(e) => return Err(e),
    };
    if m.version <= now {
        return Err(E_EXIST);
    }
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        for (n, data) in [(&b"App.ELF"[..], image), (MANIFEST, &text[..])] {
            if dsk::file_write(cx, &[&dir[..], n].concat(), data, 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
        }
        Ok(())
    })?;
    let name = core::str::from_utf8(m.name).unwrap_or("?");
    log!("app install: {name} version {}", m.version);
    Ok(0)
}

/// `app_spawn(name, len, out, flags)`, the supervisor only: `process_spawn` of the installed
/// application `name`, without arguments. `E_NOENT` when it is not installed, `E_INVAL` when
/// its manifest no longer matches its image.
pub(super) fn app_spawn(ptr: u64, len: u64, out: u64, flags: u64) -> Result<i64, i64> {
    supervisor()?;
    let name = name_in(ptr, len)?;
    let (_, elf) = installed(&name)?;
    let img = Img {
        elf,
        args: Vec::new(),
        argc: 0,
    };
    spawn(Some(&img), 0, out, flags, false)
}

/// `app_launch(req, len, out, flags)`, any process (AD9): `process_spawn` of the installed
/// application its request names, with the request's arguments, current directory and
/// environment in the child's start block (`klib::sys::launch`). `flags` is 0 or
/// `SPAWN_STDERR`; `LAUNCH_CHECK` only checks that the application is installed and returns 0.
/// `E_INVAL` for a malformed request or another flag, `E_NOENT` for a name the service
/// refuses, then as `app_spawn`. A launched process ends with its launcher (`terminate`).
pub(super) fn app_launch(ptr: u64, len: u64, out: u64, flags: u64) -> Result<i64, i64> {
    if !(4..=4 + ARGS_MAX as u64).contains(&len)
        || !matches!(flags, 0 | SPAWN_STDERR | LAUNCH_CHECK)
    {
        return Err(E_INVAL);
    }
    // On the heap: the process's kernel stack is small.
    let mut req = alloc::vec![0u8; len as usize];
    copy_in(ptr, &mut req)?;
    let (argc, _, name) = launch(&req)?;
    // No application has a name the service refuses: the shell reports it as not found.
    app::name(name).map_err(|_| E_NOENT)?;
    let (_, elf) = installed(name)?;
    if flags == LAUNCH_CHECK {
        return Ok(0);
    }
    let img = Img {
        elf,
        args: req.split_off(4),
        argc,
    };
    spawn(Some(&img), 0, out, flags, true)
}

/// `dir_list(name, len, buf, cap)` (AD9): the entries of the file service's directory (`len`
/// 0) or of the project `name`, each a kind byte (`d` a project, `f` a file), the name and a
/// NUL, written to `buf`; returns their length. Only names the service admits are listed.
/// `E_NOENT` without the project, `E_LIMIT` when they pass `cap` (nothing is written).
pub(super) fn dir_list(ptr: u64, len: u64, buf: u64, cap: u64) -> Result<i64, i64> {
    let dir = match len {
        0 => FILES_DIR.to_vec(),
        _ => [FILES_DIR, &name_in(ptr, len)?, b"/"].concat(),
    };
    // SAFETY: `disk`'s context.
    let entries = disk(|cx| unsafe {
        let mut out = Vec::new();
        if !dsk::is_dir(cx, &dir[..dir.len() - 1])? {
            // The service's directory appears with its first file; a project must exist.
            return Ok(if len == 0 { Ok(out) } else { Err(E_NOENT) });
        }
        // Each entry takes at least 3 bytes, so `cap` bounds what is kept, and so does DIR_ENTRIES.
        let max = DIR_ENTRIES.min(cap as usize / 3);
        for (dirs, kind) in [(true, b'd'), (false, b'f')] {
            let names = list(cx, &dir, dirs, max)?;
            if names.len() > max {
                return Ok(Err(E_LIMIT));
            }
            for n in names {
                if app::name(&n).is_ok() {
                    out.push(kind);
                    out.extend_from_slice(&n);
                    out.push(0);
                }
                if out.len() as u64 > cap {
                    return Ok(Err(E_LIMIT)); // nothing more is kept than `cap` allows
                }
            }
        }
        Ok(Ok(out))
    })??;
    writable(state(), buf, entries.len() as u64)?;
    copy_out(buf, &entries)?;
    Ok(entries.len() as i64)
}

/// `app_remove(name, len)`, the supervisor only: removes the installed application `name`,
/// its directory and all, in one transaction. A running copy keeps running. `E_NOENT` when
/// it is not installed.
pub(super) fn app_remove(ptr: u64, len: u64) -> Result<i64, i64> {
    supervisor()?;
    let name = name_in(ptr, len)?;
    let dir = [APPS, &name].concat();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if !dsk::is_dir(cx, &dir)? {
            return Ok(Err(E_NOENT));
        }
        dsk::del(cx, &[&dir[..], b"/*"].concat(), false, false)?;
        dsk::del(cx, &dir, false, true)?;
        Ok(Ok(0))
    })?
}
