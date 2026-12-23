//! The workspace and installation services of AD8 (#43, docs/AD8-Install.md): projects in the
//! file service's directory, their checkpoints, and applications installed from a project's
//! manifest. Every call that writes drive C does it in one `disk` call, so it is one journal
//! transaction (I59): after a crash the drive holds the state before the call or after it.
//! Each call reads what it needs first and writes only once every check has passed.
use super::{
    Elf, FILES_DIR, File, ImageFile, Img, allowed, copy_in, copy_out, cur, disk, listable,
    read_exact, read_file, ring3, spawn, state, supervisor, unconfined, writable,
};
use crate::log;
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, Ordering};
use klib::policy::Confine;
use klib::sys::*;
use klib::{app, dsk, pkg, xfile};

/// Each project's checkpoints, numbered from 1: `<project>/<n>/`.
const HISTORY: &[u8] = b"C:/Modern/History/";
/// Each installed application: `<name>/App.ELF` and its manifest `<name>/App.TXT`.
const APPS: &[u8] = b"C:/Modern/Apps/";
/// The manifest a project gives `app_install`.
const MANIFEST: &[u8] = b"App.TXT";
/// An installed application's source record (AD25, I113), beside its manifest: written by
/// `app_install` from the project and image it installed, read by `app_source`. AD18's build record
/// extends it with further lines.
const SOURCE: &[u8] = b"Source.TXT";
/// Each file of an installed application and the name it keeps when a newer version replaces
/// it (AD18, I116): one previous version, which `app_previous` swaps back in.
const KEPT: [(&[u8], &[u8]); 5] = [
    (app::ICON_FILE, b"Prev.RAW"),
    (b"App.ELF", b"Prev.ELF"),
    (MANIFEST, b"Prev.TXT"),
    (SOURCE, b"Prev.SRC"),
    (pkg::NAME, b"Prev.REC"),
];
/// The name `app_previous` gives a file while it swaps two.
const SWAP: &[u8] = b"Swap.TMP";
/// Files of a project a checkpoint or a restore copies, and their bytes together: 6 MiB
/// (12,288 blocks) keeps the call one transaction with room for its directories (the journal
/// holds 16,131 blocks, AD8-Durability.md).
const PROJECT_FILES: usize = 32;
const PROJECT_MAX: usize = 6 << 20;
/// Entries `dir_list` returns at most, each kind.
const DIR_ENTRIES: usize = 4096;
/// Bytes of an installed image: what the file service writes (X1).
const APP_MAX: usize = FILE_MAX;
/// Blocks a workspace call may give directories besides its files: three new one-block
/// directories (`History/<project>/<n>/`), the new checkpoint's directory growing to hold 32
/// files (runs of 2, 3, 4 and 5 blocks, `dir_grow`), and parent entry updates.
/// Checkpoint and install also budget relocation of the existing ancestor.
const DIR_SLACK: i64 = 24;

type Files = Vec<(Vec<u8>, Vec<u8>)>;
/// Files by name and content, borrowed.
type View<'a> = [(&'a [u8], &'a [u8])];

/// `files` borrowed.
fn view(files: &Files) -> Vec<(&[u8], &[u8])> {
    files.iter().map(|(n, d)| (&n[..], &d[..])).collect()
}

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

/// Blocks of drive C a confined process's write must leave free (AD16, I77, #269): a write is
/// refused unless a run of its blocks plus these is free, so confined tools together never
/// fill the drive. 8 MiB, more than one journal transaction (16,131 blocks) holds: the supervisor can still take a
/// checkpoint of a full project (`PROJECT_MAX`, 12,288 blocks) or install an application
/// (`APP_MAX`, 8,192 blocks).
pub(super) const RESERVE: i64 = 16_384;

/// Refuses, before anything is written, a write of `blocks` blocks that drive C has no run
/// of free blocks for (RedSea places a file contiguously), so a drive too full fails with
/// nothing in the journal and stays writable (`journal::abandon` finds nothing to discard).
/// Blocks of files the write replaces or deletes are not counted. `E_IO` through `disk`.
///
/// # Safety
/// `cx` is `disk`'s context.
pub(super) unsafe fn room(cx: &dsk::Ctx, blocks: i64) -> Result<(), dsk::Throw> {
    // SAFETY: the caller's.
    if blocks > unsafe { dsk::red_sea_free_run(cx, b'C') }? {
        log!("file service: drive C has no run of {blocks} free blocks");
        return Err(dsk::Throw::Drv);
    }
    Ok(())
}

/// Blocks of the directory `dir` (no final `/`); 0 when it does not exist.
///
/// # Safety
/// `cx` is `disk`'s context.
pub(super) unsafe fn dir_blocks(cx: &dsk::Ctx, dir: &[u8]) -> Result<i64, dsk::Throw> {
    // SAFETY: the caller's; the entry is live until `dir_tree_del`.
    unsafe {
        // The first entry is `.` (`dir_read_dot`, then the sort), whose size is the
        // directory's own (`red_sea_mk_dir`, `dir_grow`).
        let e = dsk::files_find(cx, dir, 0)?;
        // A size from the disk, which HolyC code can write: a negative one counts as none.
        let n = if e.is_null() {
            0
        } else {
            blocks((*e).size.max(0) as usize)
        };
        dsk::dir_tree_del(e);
        Ok(n)
    }
}

/// Blocks of `len` bytes of file.
pub(super) fn blocks(len: usize) -> i64 {
    len.div_ceil(klib::hc::BLK_SIZE as usize) as i64
}

/// The names of the files (or, with `dirs`, the directories but `.` and `..`) directly in
/// `dir`, which ends in `/`; none when it does not exist. At most `max + 1` are kept, so a
/// caller that refuses more than `max` holds no more than that. Names outside the name rule,
/// a leading dot included, are listed too, so the callers can refuse them.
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
            if is_dir == dirs && n != b"." && n != b".." && out.len() <= max {
                out.push(n.to_vec());
            }
            e = (*e).next;
        }
        dsk::dir_tree_del(all);
        Ok(out)
    }
}

/// Every file directly in `dir` (ending in `/`) with its content: `E_NOENT` when `dir` does
/// not exist, `E_LIMIT` past `PROJECT_FILES` files or `PROJECT_MAX` bytes, or for a file the
/// service cannot read.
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
        let (mut out, mut left) = (Vec::new(), PROJECT_MAX);
        for n in names {
            // A name from the disk, which HolyC code can write: only one the service admits is
            // joined into a path, so no entry reaches outside the directories copied to.
            if app::file(&n).is_err() {
                return Ok(Err(E_LIMIT));
            }
            match read_exact(cx, &[dir, &n].concat(), left.min(FILE_MAX))? {
                Ok(data) => {
                    left -= data.len();
                    out.push((n, data));
                }
                Err(_) => return Ok(Err(E_LIMIT)), // compressed, too big or no heap
            }
        }
        Ok(Ok(out))
    }
}

/// Writes `files` into `dir` (ending in `/`), making it and the directories above it; with
/// `clear`, its files are deleted first. `room` for all of them, and `E_EXIST` when a name is
/// a directory (which `file_write` would replace), come before anything is staged.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn write_all(
    cx: &dsk::Ctx,
    dir: &[u8],
    files: &View<'_>,
    clear: bool,
) -> Result<Result<(), i64>, dsk::Throw> {
    // SAFETY: the caller's.
    unsafe {
        for &(n, _) in files {
            if dsk::is_dir(cx, &[dir, n].concat())? {
                return Ok(Err(E_EXIST));
            }
        }
        let need: i64 = files.iter().map(|(_, d)| blocks(d.len())).sum();
        room(cx, need + DIR_SLACK)?;
        if clear {
            dsk::del(cx, &[dir, b"*"].concat(), false, false)?;
        }
        mkdirs(cx, dir)?;
        for &(n, data) in files {
            if dsk::file_write(cx, &[dir, n].concat(), data, 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
        }
        Ok(Ok(()))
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

/// `file_open`'s check of a path to write: a nested file needs its parent, and no
/// directory may be replaced by a file. `E_NOENT` or `E_EXIST`.
pub(super) fn writable_path(path: &[u8]) -> Result<(), i64> {
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe { writable_in(cx, path) })?
}

/// `writable_path` inside `disk`. `handle_close` checks again: a project made since the open
/// would otherwise be replaced by the file, its files orphaned (#240).
///
/// # Safety
/// `cx` is `disk`'s context.
pub(super) unsafe fn writable_in(
    cx: &dsk::Ctx,
    path: &[u8],
) -> Result<Result<(), i64>, dsk::Throw> {
    let parent = path[FILES_DIR.len()..].iter().rposition(|&c| c == b'/');
    // SAFETY: the caller's.
    unsafe {
        if let Some(i) = parent
            && !dsk::is_dir(cx, &path[..FILES_DIR.len() + i])?
        {
            return Ok(Err(E_NOENT));
        }
        Ok(if dsk::is_dir(cx, path)? {
            Err(E_EXIST)
        } else {
            Ok(())
        })
    }
}

fn directory_in(ptr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > app::PATH_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut p = alloc::vec![0; len as usize];
    copy_in(ptr, &mut p)?;
    app::directory(&p)?;
    Ok(p)
}

/// Make one directory. Only the service root itself may be created implicitly.
/// `E_EXIST` when a file or directory of that name exists.
pub(super) fn project_create(ptr: u64, len: u64) -> Result<i64, i64> {
    unconfined()?;
    let p = directory_in(ptr, len)?;
    let dir = [FILES_DIR, &p, b"/"].concat();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        let path = &dir[..dir.len() - 1];
        if let Err(e) = writable_in(cx, path)? {
            return Ok(Err(e));
        }
        if dsk::file_find(cx, path, null_mut(), 0)? {
            return Ok(Err(E_EXIST));
        }
        room(cx, DIR_SLACK)?;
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
    unconfined()?;
    let p = name_in(ptr, len)?;
    Ok(keep(&p, &view(&project_files(&p)?), None)? as i64)
}

/// Every file of the project `p`, as a checkpoint copies them (`read_all`).
fn project_files(p: &[u8]) -> Result<Files, i64> {
    let dir = [FILES_DIR, p, b"/"].concat();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe { read_all(cx, &dir) })?
}

/// Only the deepest existing ancestor receives a new entry. Allow for
/// dir_grow relocating its complete run even when there are deleted slots.
/// DIR_SLACK separately covers new directories and the parent entry.
fn directory_growth<'a>(cx: &dsk::Ctx, target: &'a [u8]) -> Result<(&'a [u8], i64), dsk::Throw> {
    for path in [target, parent(target), b"C:/Modern", b"C:/"] {
        // SAFETY: disk owns C throughout the scan and subsequent writes.
        if unsafe { dsk::is_dir(cx, path) }? {
            // SAFETY: the existing directory remains locked during enumeration.
            return Ok((path, unsafe { dir_blocks(cx, path) }? + 1));
        }
    }
    Err(dsk::Throw::Drv)
}

/// The separate checkpoint can add History to the same parent that will
/// receive Apps. Its one insertion can lengthen that directory by one block.
/// Reserve against that later size before publishing the checkpoint.
fn install_budget(
    cx: &dsk::Ctx,
    dir: &[u8],
    payload: i64,
    checkpoint_parent: Option<&[u8]>,
) -> Result<i64, dsk::Throw> {
    let (ancestor, growth) = directory_growth(cx, &dir[..dir.len() - 1])?;
    Ok(payload + DIR_SLACK + growth + i64::from(checkpoint_parent == Some(ancestor)))
}

/// Reserve through checkpoint publication. An ordinary install follows in
/// its own transaction, so check both budgets before creating the revision.
fn keep(p: &[u8], files: &View<'_>, install: Option<(&[u8], i64)>) -> Result<u32, i64> {
    let hist = [HISTORY, p, b"/"].concat();
    let n = disk(|cx| {
        let (ancestor, growth) = directory_growth(cx, &hist[..hist.len() - 1])?;
        let copy = files.iter().map(|(_, d)| blocks(d.len())).sum::<i64>() + DIR_SLACK + growth;
        let install = if let Some((dir, bytes)) = install {
            // SAFETY: disk holds C for the installed file checks.
            if let Err(e) = unsafe { kept_files(cx, dir) }? {
                return Ok(Err(e));
            }
            install_budget(cx, dir, bytes, Some(ancestor))?
        } else {
            0
        };
        // SAFETY: the same disk lock protects the revision number.
        let n = unsafe { next(cx, &hist) }?;
        if n == u32::MAX {
            return Ok(Err(E_LIMIT));
        }
        let to = [&hist[..], alloc::format!("{n}/").as_bytes()].concat();
        if !reserve_install(cx, copy.max(install), false)? {
            return Ok(Err(E_LIMIT));
        }
        // SAFETY: disk holds C and no blocks have been staged.
        unsafe { room(cx, copy + install) }?;
        // SAFETY: disk still owns the same drive and reservation.
        Ok(unsafe { write_all(cx, &to, files, false) }?.map(|()| n))
    })??;
    log!(
        "checkpoint {n} of project {}",
        core::str::from_utf8(p).unwrap_or("?")
    );
    Ok(n)
}

/// `restore(project, len, n)`: the project's files become those of its checkpoint `n`; files
/// the checkpoint lacks are deleted. `E_NOENT` without the project or the checkpoint.
pub(super) fn restore(ptr: u64, len: u64, n: u64) -> Result<i64, i64> {
    unconfined()?;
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
    disk(|cx| unsafe { write_all(cx, &dir, &view(&files), true) })??;
    Ok(0)
}

/// `Manifest::check` on the load stack: `elf::check_app` needs more than 16 KiB of
/// stack in a debug build, as in `super::load`.
fn check(m: &app::Manifest, image: impl klib::elf::Src) -> Result<(), i64> {
    let mut r = Err(E_INVAL);
    let top = state().load_top;
    // SAFETY: the load stack is heap memory used by nothing else, and one load or check runs
    // at a time: interrupts are off and neither switches processes.
    unsafe { ring3::call_on(top, || r = m.check(image)) };
    r
}

/// An installed application whose files were checked.
struct Installed {
    /// Its image or module, read from the file a window at a time, never whole (X1).
    image: ImageFile,
    /// The bound its manifest grants, in frames (X2).
    bound: u64,
    version: u32,
    /// `Manifest::runtime`.
    runtime: Option<u32>,
    /// `Manifest::icon`.
    icon: bool,
}

/// The installed application `name`, its image checked against its manifest and the name.
fn installed(name: &[u8]) -> Result<Installed, i64> {
    let dir = [APPS, name, b"/"].concat();
    let text = read_file(&[&dir[..], MANIFEST].concat(), app::MANIFEST_MAX)?;
    let mut image = ImageFile::open(&[&dir[..], b"App.ELF"].concat(), APP_MAX)?;
    let m = app::manifest(&text)?;
    check(&m, &mut image)?;
    if m.name != name {
        return Err(E_INVAL);
    }
    Ok(Installed {
        image,
        bound: u64::from(m.memory) * (1 << 20) / 4096,
        version: m.version,
        runtime: m.runtime,
        icon: m.icon,
    })
}

/// What starts the application `name`: its own image, or for a module (AD26.3) the installed
/// runtime's, with the module as an open file. The bound is `name`'s own in both cases.
/// `E_INVAL` without a native runtime of the version the module needs.
fn startable(name: &[u8]) -> Result<(ImageFile, u64, Option<File>), i64> {
    let app = installed(name)?;
    let Some(least) = app.runtime else {
        return Ok((app.image, app.bound, None));
    };
    let rt = match installed(app::RUNTIME) {
        Ok(rt) if rt.version >= least => rt,
        Err(e) if e != E_NOENT => return Err(e),
        _ => {
            log!(
                "module refused: {} needs wasi {least} or later installed",
                core::str::from_utf8(name).unwrap_or("?")
            );
            return Err(E_INVAL);
        }
    };
    let module = File {
        path: [APPS, name, b"/App.ELF"].concat(),
        data: Vec::new(),
        run: Some(app.image.run),
        pos: 0,
    };
    Ok((rt.image, app.bound, Some(module)))
}

fn read_icon(dir: &[u8]) -> Option<app::Icon> {
    app::Icon::new(read_file(&[dir, app::ICON_FILE].concat(), app::ICON_BYTES).ok()?)
}

pub(super) fn product_session() -> bool {
    let k = state();
    k.restarts.is_some() && matches!(&k.images[2].elf, Elf::Mem(v) if !v.is_empty())
}

/// Snapshot at startup and each successful install, rollback or removal. Tab never
/// rereads or hashes application images. The launcher may shorten its own copy.
static mut CATALOGUE: Result<Vec<u8>, i64> = Ok(Vec::new());

/// The snapshot's names, each followed by NUL, or the error that kept it from being read.
/// The caller drops the borrow before any process switch or `refresh_apps`.
fn catalogue() -> Result<&'static [u8], i64> {
    // SAFETY: As for proc::state, one core and no interrupt access; only `refresh_apps`
    // writes it, which no caller holding the borrow reaches.
    #[allow(clippy::deref_addrof)] // `&CATALOGUE` is a static_mut_refs error in edition 2024
    let c = unsafe { &*(&raw const CATALOGUE) };
    c.as_deref().map_err(|&e| e)
}

pub(super) fn app_list(buf: u64, cap: u64) -> Result<i64, i64> {
    unconfined()?;
    let data = catalogue()?;
    let len = data.len() as u64;
    if cap < len {
        return Err(E_LIMIT);
    }
    writable(state(), buf, len)?;
    copy_out(buf, data)?;
    Ok(len as i64)
}

/// Set once the live session's drive C is in RAM. The look-only preview has it without an NVMe
/// driver.
pub(super) static LIVE_C: AtomicBool = AtomicBool::new(false);

/// Gives the launcher the installed applications (AD12): every directory of `APPS` whose
/// manifest and image check (`installed`), in name order. None without drive C.
pub(super) fn refresh_apps() {
    let names = if crate::nvme::INSTALL || LIVE_C.load(Ordering::Relaxed) {
        // SAFETY: `disk`'s context.
        disk(|cx| unsafe {
            if !dsk::is_dir(cx, &APPS[..APPS.len() - 1])? {
                return Ok(Vec::new());
            }
            // Room for some directories that fail the checks below; each is read in full.
            list(cx, APPS, true, app::APP_DIRS)
        })
    } else {
        Ok(Vec::new())
    };
    // Keep directory membership separate from launchability. A manifest or image
    // read can fail even when the application's directory is still present.
    let dirs = names.as_ref().ok().cloned();
    let mut ok = Vec::new();
    let mut icons = Vec::new();
    let snapshot = names
        .inspect_err(|e| {
            log!("shell apps: drive C unreadable ({e}), none listed");
        })
        .and_then(|dirs| {
            ok = dirs;
            app::catalogue(&mut ok, |n| {
                let Ok(Installed { icon, .. }) = installed(n) else {
                    return false;
                };
                if icon && let Some(i) = read_icon(&[APPS, n, b"/"].concat()) {
                    icons.push((n.to_vec(), i));
                }
                true
            })
        });
    // SAFETY: As for proc::state, no interrupt handler or other core accesses this
    // snapshot, and app_list never holds a reference across a process switch.
    unsafe { CATALOGUE = snapshot };
    // Only the display list is filtered. The snapshot above still includes Tasks.
    super::window::set_apps(ok, product_session(), dirs, icons);
}

// Reserve inside the disk call that performs the writes. Live RAM has no journal.
fn reserve_install(cx: &dsk::Ctx, payload: i64, guarded: bool) -> Result<bool, dsk::Throw> {
    // SAFETY: called only inside disk with exclusive access to C.
    let bd = unsafe { dsk::drv_is_writable(cx, b'C')? };
    // SAFETY: the same disk lock keeps the drive mounted for this scan.
    let (_, _, sectors) = unsafe { dsk::red_sea_free(cx, b'C')? };
    let bitmap = usize::try_from(sectors)
        .map_err(|_| dsk::Throw::Drv)?
        .div_ceil(4096);
    let required = usize::try_from(payload)
        .map_err(|_| dsk::Throw::Drv)?
        .saturating_add(bitmap);
    Ok(crate::journal::reserve_files(bd, required).unwrap_or(!guarded))
}

/// `app_install(project, len, index)`, the supervisor only: installs image `index` of
/// `/Modern/Run.TXT`, or with `index` 0 the project's own `App.ELF` (AD14's verified remote
/// build), as the application the project's `App.TXT` describes, which must name that image
/// exactly and a version above the one installed (`E_EXIST` otherwise, so a
/// repeated install changes nothing). The image and the manifest replace the installed ones
/// in one transaction, which keeps the replaced version as the previous one (`KEPT`).
///
/// With `index` 0 and a build record `Build.REC` in the project (AD18, `klib::pkg`), the record
/// must name the manifest's application, version and image, and every source of the record must
/// be a project file with that size and CRC-32 (`E_INVAL`); the install then makes a checkpoint of the project, the revision the source
/// record names, and keeps the record beside the image. A project a checkpoint cannot copy is
/// `E_LIMIT`. Product installs publish the checkpoint and package under a single
/// deadline-checked journal header. Other callers retain separate transactions.
///
/// With `index` `INSTALL_PACKAGE` the first argument is the path `<project>/<file>` of an
/// `.XFILE` (D27, `klib::xfile`): its digest and format are checked (`E_INVAL`), and its
/// manifest, image, record and sources take the place of the project's, the checkpoint holding
/// the package's members; the source record names `image package`. Only a package installs a
/// module (AD26.3), which is kept under the image's name, `App.ELF`.
pub(super) fn app_install(ptr: u64, len: u64, index: u64, deadline: u64) -> Result<i64, i64> {
    supervisor()?;
    // Only the fixed product session sends project, NUL and the exact record
    // captured when the user was asked. Copy the bounded request once.
    let mut approved = None;
    let (p, bytes) = if index == 0 && product_session() {
        if deadline == 0 || len > (app::NAME_MAX + 1 + pkg::MAX) as u64 {
            return Err(E_INVAL);
        }
        let mut request = alloc::vec![0; len as usize];
        copy_in(ptr, &mut request)?;
        let sep = request.iter().position(|&b| b == 0).ok_or(E_INVAL)?;
        app::name(&request[..sep])?;
        if !(1..=pkg::MAX).contains(&(request.len() - sep - 1)) {
            return Err(E_INVAL);
        }
        approved = Some(request.split_off(sep + 1));
        request.truncate(sep);
        (request, None)
    } else if index == INSTALL_PACKAGE {
        let path = path_in(ptr, len)?;
        let rel = &path[FILES_DIR.len()..];
        let slash = rel.iter().position(|&c| c == b'/').ok_or(E_INVAL)?;
        // AD18 imports only a direct file of the project.
        app::file(&rel[slash + 1..])?;
        (rel[..slash].to_vec(), Some(read_file(&path, xfile::MAX)?))
    } else {
        (name_in(ptr, len)?, None)
    };
    let pack = bytes.as_deref().map(xfile::unpack).transpose();
    let pack = pack.inspect_err(|e| log!("app install refused: package error {e}"))?;
    let (own, own_text);
    let image: &[u8] = match (&pack, index) {
        (Some(k), _) => k.image,
        (None, 0) => {
            own = read_file(&[FILES_DIR, &p, b"/App.ELF"].concat(), APP_MAX)?;
            &own
        }
        _ => match &state().images[super::image(index)?].elf {
            Elf::Mem(v) => v,
            Elf::File(_) => return Err(E_INVAL), // `/Modern/Run.TXT` images are in memory
        },
    };
    // The fixed session provisions directly from the selected system image. It needs
    // no writable staging project and cannot replace even a damaged installation.
    let provision = state().restarts.is_some() && index != 0 && pack.is_none();
    let text: &[u8] = match &pack {
        Some(k) => k.manifest,
        None if provision => {
            if state().images[index as usize].name != p || image.is_empty() {
                return Err(E_INVAL);
            }
            let path = [APPS, &p].concat();
            // `Panel::open` takes E_EXIST as installed, so a file in the place of APPS is E_IO.
            // SAFETY: disk supplies the locked filesystem context.
            if disk(|cx| unsafe {
                let apps = &APPS[..APPS.len() - 1];
                if dsk::file_find(cx, apps, null_mut(), klib::hc::FUF_JUST_FILES)? {
                    return Err(dsk::Throw::File);
                }
                dsk::file_find(cx, &path, null_mut(), 0)
            })? {
                installed(&p)?;
                return Err(E_EXIST);
            }
            // The runtime's version is distribution.py's; version 1 ran no packages (AD26.3).
            let (version, memory) = if p == app::RUNTIME {
                (2, "memory=1024\n")
            } else {
                (1, "")
            };
            own_text = alloc::format!(
                "name={}\nabi=1\nversion={version}\nsize={}\ncrc={:08x}\n{memory}",
                core::str::from_utf8(&p).map_err(|_| E_INVAL)?,
                image.len(),
                klib::gpt::crc32(&[image])
            )
            .into_bytes();
            &own_text
        }
        None => {
            own_text = read_file(&[FILES_DIR, &p, b"/", MANIFEST].concat(), app::MANIFEST_MAX)?;
            &own_text
        }
    };
    let m = app::manifest(text).and_then(|m| {
        if image.len() > APP_MAX {
            return Err(E_LIMIT);
        }
        check(&m, image).map(|()| m)
    });
    let from = match index {
        INSTALL_PACKAGE => alloc::format!("package of {}", core::str::from_utf8(&p).unwrap_or("?")),
        i => alloc::format!("image {i}"),
    };
    let m = m.inspect_err(|e| log!("app install refused: {from}: manifest error {e}"))?;
    if m.runtime.is_some() && pack.is_none() {
        log!("app install refused: {from}: a module installs only from a package");
        return Err(E_INVAL);
    }
    if index == 0 && product_session() && state().images[1..].iter().any(|img| img.name == m.name) {
        return Err(E_RIGHTS);
    }
    let dir = [APPS, m.name, b"/"].concat();
    let now = match read_file(&[&dir[..], MANIFEST].concat(), app::MANIFEST_MAX) {
        Ok(old) => app::manifest(&old).map_or(0, |o| o.version),
        Err(E_NOENT) => 0,
        Err(e) => return Err(e),
    };
    if m.version <= now {
        return Err(E_EXIST);
    }
    let own_rec;
    let record: Option<&[u8]> = match (&pack, index) {
        (Some(k), _) => k.record,
        (None, 0) => match read_file(&[FILES_DIR, &p, b"/", pkg::NAME].concat(), pkg::MAX) {
            Ok(t) => {
                own_rec = t;
                Some(&own_rec)
            }
            Err(E_NOENT) => None,
            Err(e) => return Err(e),
        },
        _ => None,
    };
    let guarded = approved.is_some();
    if guarded && approved.as_deref() != record {
        log!("app install refused: staged record differs from approval");
        return Err(E_INVAL);
    }
    // The installed files' blocks: the image, the manifest, the record and the source record.
    // Never fill a missing package member from a stale staging project.
    let local_icon = if m.icon && pack.is_none() {
        read_icon(&[FILES_DIR, &p, b"/"].concat())
    } else {
        None
    };
    let icon = if m.icon {
        pack.as_ref()
            .and_then(|k| k.artwork())
            .or_else(|| local_icon.as_ref().map(app::Icon::bytes))
    } else {
        None
    };
    let need = blocks(image.len())
        + icon.map_or(0, |data| blocks(data.len()))
        + blocks(text.len())
        + record.as_ref().map_or(0, |t| blocks(t.len()))
        + 1;
    let mut checkpoint = None;
    let revision = match &record {
        None => None,
        Some(t) => {
            // The checkpoint of a package holds its members, borrowed from it.
            let own = match &pack {
                Some(_) => Files::new(),
                None => project_files(&p)?,
            };
            let local = view(&own);
            // A package carries exactly the record's sources; a project may hold more files.
            let exact = |r: &pkg::Record<'_>| {
                pack.as_ref()
                    .is_none_or(|k| k.sources.len() == r.sources.len())
            };
            pkg::record(t)
                .and_then(|r| {
                    if exact(&r) {
                        // Only explicit src/ members can satisfy Build.REC.
                        r.check(&m, image, pack.as_ref().map_or(&local, |k| &k.sources))
                    } else {
                        Err(E_INVAL)
                    }
                })
                .inspect_err(|e| log!("app install refused: build record error {e}"))?;
            let view = match &pack {
                Some(k) => k.revision_files(m.icon)?,
                None => local,
            };
            if guarded {
                let copy: i64 = view.iter().map(|(_, d)| blocks(d.len())).sum();
                let hist = [HISTORY, &p, b"/"].concat();
                // SAFETY: disk holds the filesystem lock. No process switch occurs
                // between selecting this revision and staging it in this call.
                let n = disk(|cx| unsafe { next(cx, &hist) })?;
                if n == u32::MAX {
                    return Err(E_LIMIT);
                }
                checkpoint = Some((
                    [&hist[..], alloc::format!("{n}/").as_bytes()].concat(),
                    own,
                    copy,
                ));
                Some(n)
            } else {
                Some(keep(&p, &view, Some((&dir, need)))?)
            }
        }
    };
    let source = app::source_record(&p, index, revision);
    let mut files = alloc::vec![
        (&b"App.ELF"[..], image),
        (MANIFEST, text),
        (SOURCE, &source[..]),
    ];
    if let Some(data) = icon {
        files.push((app::ICON_FILE, data));
    }
    if let Some(t) = record {
        files.push((pkg::NAME, t));
    }
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        let at = |n: &[u8]| [&dir[..], n].concat();
        if let Err(e) = kept_files(cx, &dir)? {
            return Ok(Err(e));
        }
        // A split commit after the first rename would hide the active version.
        // Reserve the payload, directory growth, existing entries and bitmap
        // before any write. The ordinary disk commit releases this reservation.
        let extra = if let Some((_, _, copy)) = &checkpoint {
            let (_, growth) = directory_growth(cx, &[HISTORY, &p].concat())?;
            copy + DIR_SLACK + growth
        } else {
            0
        };
        let total = install_budget(cx, &dir, need, None)? + extra;
        if !reserve_install(cx, total, checkpoint.is_some())? {
            return Ok(Err(E_LIMIT));
        }
        room(cx, total)?;
        let device = if let Some((to, contents, _)) = &checkpoint {
            if let Err(e) = write_all(cx, to, &view(contents), false)? {
                return Ok(Err(e));
            }
            Some(dsk::drv_is_writable(cx, b'C')?)
        } else {
            None
        };
        // The installed version becomes the previous one, which replaces the one kept before.
        if dsk::file_find(cx, &at(b"App.ELF"), null_mut(), 0)? {
            for (cur, prev) in KEPT {
                if dsk::file_find(cx, &at(prev), null_mut(), 0)? {
                    dsk::del(cx, &at(prev), false, false)?;
                }
                if dsk::file_find(cx, &at(cur), null_mut(), 0)? && !dsk::rename(cx, &at(cur), prev)?
                {
                    return Err(dsk::Throw::File); // checked above; abandon what is staged
                }
            }
        }
        for (n, data) in files {
            if dsk::file_write(cx, &at(n), data, 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
        }
        if let Some(bd) = device {
            use crate::journal::Install;
            match crate::journal::commit_install(bd, || {
                let (reg, reg_b) = crate::timer::cmos_time();
                app::approval_valid(klib::date::unix_time(reg, reg_b), deadline)
            })? {
                Install::Published => return Ok(Ok(())),
                Install::RecoveryPending => {
                    log!("app install: recovery pending; reboot to verify version");
                    return Ok(Err(E_RECOVERY));
                }
                Install::Expired => (),
            }
            // No header was published. Reload the old bitmap, root and free list.
            log!("app install expired before journal header");
            let dv = dsk::let2drv(cx, b'C')?;
            if let Err(e) = dsk::red_sea_init(cx, dv) {
                crate::ramdisk::read_only(bd);
                return Err(e);
            }
            return Ok(Err(E_INVAL));
        }
        Ok(Ok(()))
    })??;
    let name = core::str::from_utf8(m.name).unwrap_or("?");
    log!("app install: {name} version {}", m.version);
    refresh_apps();
    Ok(0)
}

/// `app_export(name, len, to, tlen)` (AD18, D27, call 52), the supervisor only: writes the
/// installed application `name` as one `.XFILE` package (`klib::xfile`) to the file service path
/// `to`, in one transaction, and returns its length. The package holds the manifest and the image,
/// both checked as a launch checks them, and, for an application installed with a build record,
/// the record and its sources from the revision its source record names, checked against the
/// record. `E_NOENT` when it is not installed or the revision is gone, `E_INVAL` when its files no
/// longer match, `E_LIMIT` for a package over 4 MiB, and as `file_open` for `to`.
pub(super) fn app_export(ptr: u64, len: u64, to: u64, tlen: u64) -> Result<i64, i64> {
    supervisor()?;
    let name = name_in(ptr, len)?;
    let path = path_in(to, tlen)?;
    let dir = [APPS, &name, b"/"].concat();
    let at = |n: &[u8]| [&dir[..], n].concat();
    let text = read_file(&at(MANIFEST), app::MANIFEST_MAX)?;
    let image = read_file(&at(b"App.ELF"), APP_MAX)?;
    let m = app::manifest(&text)?;
    check(&m, &image[..])?;
    if m.name != name {
        return Err(E_INVAL);
    }
    let record = match read_file(&at(pkg::NAME), pkg::MAX) {
        Ok(t) => Some(t),
        Err(E_NOENT) => None,
        Err(e) => return Err(e),
    };
    let mut sources = Files::new();
    if let Some(t) = &record {
        let src = read_file(&at(SOURCE), app::SOURCE_MAX)?;
        let (project, rev) = app::source_revision(&src).ok_or(E_INVAL)?;
        let from = [HISTORY, project, alloc::format!("/{rev}/").as_bytes()].concat();
        // SAFETY: `disk`'s context.
        let files = disk(|cx| unsafe { read_all(cx, &from) })??;
        let view = view(&files);
        let r = pkg::record(t)?;
        r.check(&m, &image, &view)?;
        // The record's sources, in its (ascending) order; the checkpoint may hold more files.
        sources = r
            .sources
            .iter()
            .filter_map(|s| files.iter().find(|(n, _)| &n[..] == s.name).cloned())
            .collect();
    }
    // Icon.RAW read by the compiler already travels as a source.
    let icon = if m.icon && !sources.iter().any(|(n, _)| n == app::ICON_FILE) {
        read_icon(&dir)
    } else {
        None
    };
    let package = xfile::Package {
        icon: icon.as_ref().map(app::Icon::bytes),
        manifest: &text,
        image: &image,
        record: record.as_deref(),
        sources: sources.iter().map(|(n, d)| (&n[..], &d[..])).collect(),
    };
    let bytes = xfile::pack(&package)?;
    let exclusive = state().restarts.is_some();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if exclusive && dsk::file_find(cx, &path, null_mut(), 0)? {
            return Ok(Err(E_EXIST));
        }
        if let Err(e) = writable_in(cx, &path)? {
            return Ok(Err(e));
        }
        room(cx, blocks(bytes.len()) + DIR_SLACK)?;
        if dsk::file_write(cx, &path, &bytes, 0, 0)? == 0 {
            return Err(dsk::Throw::File);
        }
        Ok(Ok(()))
    })??;
    log!(
        "app export: {} version {} {} bytes",
        core::str::from_utf8(&name).unwrap_or("?"),
        m.version,
        bytes.len()
    );
    Ok(bytes.len() as i64)
}

/// `E_EXIST` when a regular file has the place of `APPS` or of the application directory `dir`
/// (#827), or a name of `KEPT` in `dir` is a directory (compatibility code can make both):
/// `file_write` and `rename` would fail on it after staging or after a published checkpoint.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn kept_files(cx: &dsk::Ctx, dir: &[u8]) -> Result<Result<(), i64>, dsk::Throw> {
    for d in [APPS, dir] {
        let d = &d[..d.len() - 1];
        // SAFETY: the caller's; the null pointer asks for no entry back.
        if unsafe { dsk::file_find(cx, d, null_mut(), klib::hc::FUF_JUST_FILES) }? {
            return Ok(Err(E_EXIST));
        }
    }
    for n in KEPT.iter().flat_map(|&(c, p)| [c, p]) {
        // SAFETY: the caller's.
        if unsafe { dsk::is_dir(cx, &[dir, n].concat()) }? {
            return Ok(Err(E_EXIST));
        }
    }
    Ok(Ok(()))
}

/// `app_previous(name, len)` (AD18, call 51), the supervisor only: the installed version of
/// `name` and the previous one `app_install` kept swap places in one transaction, so a second
/// call returns to the newer one. Returns the version now installed. `E_NOENT` when no previous
/// version is kept, `E_INVAL` when its manifest or its build record no longer matches its image or
/// names another application (it could not be launched), `E_EXIST` when a name the swap writes is a directory
/// or `Swap.TMP` exists (which compatibility code can make).
pub(super) fn app_previous(ptr: u64, len: u64) -> Result<i64, i64> {
    supervisor()?;
    let name = name_in(ptr, len)?;
    let dir = [APPS, &name, b"/"].concat();
    let at = |n: &[u8]| [&dir[..], n].concat();
    let text = read_file(&at(b"Prev.TXT"), app::MANIFEST_MAX)?;
    let mut image = ImageFile::open(&at(b"Prev.ELF"), APP_MAX)?;
    let m = app::manifest(&text)?;
    check(&m, &mut image)?;
    if m.name != name {
        return Err(E_INVAL);
    }
    // A kept build record must still be the image's; `Prev.SRC` is the kernel's own record and
    // is returned as it is by `app_source`.
    match read_file(&at(b"Prev.REC"), pkg::MAX) {
        Ok(t) => {
            let elf = read_file(&at(b"Prev.ELF"), APP_MAX)?;
            if !pkg::record(&t).is_ok_and(|r| r.binds(&m, &elf)) {
                return Err(E_INVAL);
            }
        }
        Err(E_NOENT) => {}
        Err(e) => return Err(e),
    }
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if let Err(e) = kept_files(cx, &dir)? {
            return Ok(Err(e));
        }
        if dsk::file_find(cx, &at(SWAP), null_mut(), 0)? {
            return Ok(Err(E_EXIST));
        }
        // RedSea renames rewrite one entry in place. Swap.TMP reuses the
        // original entry, so at most two distinct blocks per pair can change.
        let bd = dsk::drv_is_writable(cx, b'C')?;
        if crate::journal::reserve_files(bd, 2 * KEPT.len()) == Some(false) {
            return Ok(Err(E_LIMIT));
        }
        let mv = |from: &[u8], to: &[u8]| dsk::rename(cx, &at(from), to);
        for (cur, prev) in KEPT {
            let has = (
                dsk::file_find(cx, &at(cur), null_mut(), 0)?,
                dsk::file_find(cx, &at(prev), null_mut(), 0)?,
            );
            let ok = match has {
                (true, true) => mv(cur, SWAP)? && mv(prev, cur)? && mv(SWAP, prev)?,
                (true, false) => mv(cur, prev)?,
                (false, true) => mv(prev, cur)?,
                (false, false) => true,
            };
            if !ok {
                return Err(dsk::Throw::File); // checked above; abandon what is staged
            }
        }
        Ok(Ok(()))
    })??;
    log!(
        "app previous: {} version {}",
        core::str::from_utf8(&name).unwrap_or("?"),
        m.version
    );
    refresh_apps();
    Ok(m.version as i64)
}

/// `app_source(name, len, buf, cap)` (AD25, call 49), unconfined processes only: copies the
/// installed application's source record (`app::source_record`) to `buf` and returns its
/// length. `E_RIGHTS` when confined (I113), `E_NOENT` when it is not installed or was installed
/// before the record existed, `E_LIMIT` when `cap` is smaller than the record.
pub(super) fn app_source(ptr: u64, len: u64, buf: u64, cap: u64) -> Result<i64, i64> {
    unconfined()?;
    let name = name_in(ptr, len)?;
    let rec = read_file(&[APPS, &name, b"/", SOURCE].concat(), app::SOURCE_MAX)?;
    if (rec.len() as u64) > cap {
        return Err(E_LIMIT);
    }
    writable(state(), buf, rec.len() as u64)?;
    copy_out(buf, &rec)?;
    Ok(rec.len() as i64)
}

/// `app_spawn(entry, len, out, flags)`, the supervisor only: `process_spawn` of the installed
/// application a launcher entry names (`app::entry`). An entry of a name alone starts it
/// without arguments; a name, a NUL and a file service path (GUI32) start it with the
/// arguments name and path. `E_INVAL` for a malformed entry, `E_NOENT` when the application is
/// not installed, `E_INVAL` when its manifest no longer matches its image.
pub(super) fn app_spawn(ptr: u64, len: u64, out: u64, flags: u64) -> Result<i64, i64> {
    supervisor()?;
    if len > app::ENTRY_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; app::ENTRY_MAX];
    let e = &mut buf[..len as usize];
    copy_in(ptr, e)?;
    let (name, file) = app::entry(e)?;
    let (image, bound, module) = startable(name)?;
    let (args, argc) = match file {
        Some(_) => ([&e[..], b"\0"].concat(), 2),
        None => (Vec::new(), 0),
    };
    let mut img = Img {
        elf: Elf::File(image),
        args,
        argc,
        name: name.to_vec(),
        module,
    };
    spawn(Some(&mut img), 0, out, flags, None, None, bound)
}

/// `app_open(path, len)` (GUI32, call 58), unconfined processes only: queues the file service
/// path for the session supervisor, as the launcher queues a name, with the installed
/// application that opens its ending (`app::opener`, the settings' choice among several).
/// The supervisor's `shell_take` gives the entry and its `app_spawn` starts the application
/// with the path as its argument. Nothing reads the file. `E_RIGHTS` when confined, `E_INVAL`
/// for a path `app::path` refuses, `E_NOENT` when no installed application opens the ending
/// (nothing is queued), `E_LIMIT` when the launcher's queue is full, `E_IO` without a desk.
pub(super) fn app_open(ptr: u64, len: u64) -> Result<i64, i64> {
    unconfined()?;
    if len > app::PATH_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; app::PATH_MAX];
    let p = &mut buf[..len as usize];
    copy_in(ptr, p)?;
    app::path(p)?;
    // Copied: the disk reads below must not hold the snapshot's borrow.
    let names = catalogue()?.to_vec();
    let mut apps = Vec::new();
    for n in names.split(|&c| c == 0).filter(|n| !n.is_empty()) {
        // A manifest unreadable since the snapshot opens nothing.
        let dir = [APPS, n, b"/", MANIFEST].concat();
        if let Ok(text) = read_file(&dir, app::MANIFEST_MAX)
            && let Ok(m) = app::manifest(&text)
        {
            apps.push((n.to_vec(), m.opens.to_vec()));
        }
    }
    let k = state();
    let pairs = apps.iter().map(|(n, o)| (&n[..], &o[..]));
    let name = app::opener(p, pairs, |e| k.settings.choice(e))?;
    super::window::queue_open([name, b"\0", p].concat())?;
    Ok(0)
}

/// `app_launch(req, len, out, flags)`, any process (AD9): `process_spawn` of the installed
/// application its request names, with the request's arguments, current directory and
/// environment in the child's start block (`klib::sys::launch`). `flags` combines
/// `SPAWN_STDERR`, `LAUNCH_CONFINE` and `LAUNCH_READ_ONLY`, which confine the child to the
/// project of the request's current directory (AD16, `Confine::child`; a confined caller's
/// child inherits its confinement); `LAUNCH_CHECK` alone only checks that the application is
/// installed and returns 0. `E_INVAL` for a malformed request or another flag, `E_RIGHTS` for
/// a confinement wider than the caller's, `E_NOENT` for a name the service refuses, then as
/// `app_spawn`. A launched process ends with its launcher (`terminate`).
pub(super) fn app_launch(ptr: u64, len: u64, out: u64, flags: u64) -> Result<i64, i64> {
    if !(4..=4 + ARGS_MAX as u64).contains(&len) {
        return Err(E_INVAL);
    }
    // On the heap: the process's kernel stack is small.
    let mut req = alloc::vec![0u8; len as usize];
    copy_in(ptr, &mut req)?;
    let (argc, name, cwd) = launch(&req)?;
    // Only the image Agent passes an absolute launch deadline in the upper bits.
    let deadline = if cur(state()).image_agent {
        flags >> 8
    } else {
        0
    };
    let flags = if deadline == 0 { flags } else { flags & 255 };
    // Checks the flags too: any bit but these four, or `LAUNCH_CHECK` with another, is `E_INVAL`.
    let confine = Confine::child(cur(state()).confine.as_ref(), flags, cwd)?;
    // No application has a name the service refuses: the shell reports it as not found.
    app::name(name).map_err(|_| E_NOENT)?;
    let from_slot = name == b"Agent" && cur(state()).image_agent;
    let (elf, bound, module) = if from_slot {
        // Keep the boot image immutable across spawns. Only the authenticated panel
        // and its runtime take this path, including Agent's confined file tools.
        let Elf::Mem(bytes) = &state().images[1].elf else {
            return Err(E_INVAL);
        };
        (Elf::Mem(bytes.clone()), super::vm::PROC_FRAMES, None)
    } else {
        let (image, bound, module) = startable(name)?;
        (Elf::File(image), bound, module)
    };
    if flags == LAUNCH_CHECK {
        return Ok(0);
    }
    let mut img = Img {
        elf,
        name: name.to_vec(),
        args: req.split_off(4),
        argc,
        module,
    };
    if from_slot {
        // The selected image runtime always receives this mode, independent
        // of the installed version or environment supplied by its caller.
        img.args.extend_from_slice(b"TOS_SESSION=1\0");
    }
    spawn(
        Some(&mut img),
        usize::from(from_slot),
        out,
        flags & SPAWN_STDERR,
        Some(deadline),
        confine,
        bound,
    )
}

/// `dir_list(name, len, buf, cap)` (AD9): the entries of the file service's directory (`len`
/// 0) or of the directory `name`, each a kind byte (`d` a directory, `f` a file), the name and a
/// NUL, written to `buf`; returns their length. Only names the service admits are listed.
/// `E_NOENT` without the directory, `E_LIMIT` when they pass `cap` (nothing is written).
pub(super) fn dir_list(ptr: u64, len: u64, buf: u64, cap: u64) -> Result<i64, i64> {
    let dir = match len {
        0 => {
            listable(None)?;
            FILES_DIR.to_vec()
        }
        _ => {
            let n = directory_in(ptr, len)?;
            listable(Some(&n))?;
            [FILES_DIR, &n, b"/"].concat()
        }
    };
    // SAFETY: `disk`'s context.
    let entries = disk(|cx| unsafe {
        let mut out = Vec::new();
        let dv = dsk::let2drv(cx, dir[0])?;
        let clus = dsk::name2dir_clus(cx, dv, &dir[2..])?;
        if clus == 0 {
            // The service's directory appears with its first file; a project must exist.
            return Ok(if len == 0 { Ok(out) } else { Err(E_NOENT) });
        }
        let Some([dirs, files]) = dsk::red_sea_dir_names(cx, dv, clus, DIR_ENTRIES)? else {
            return Ok(Err(E_LIMIT));
        };
        let rel = &dir[FILES_DIR.len()..];
        for (names, is_dir) in [(&dirs, true), (&files, false)] {
            if let Err(e) = app::list_entries(&mut out, rel, names, is_dir, DIR_ENTRIES, cap) {
                return Ok(Err(e));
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
/// it is not installed, `E_LIMIT` when its directory holds a directory or a file outside the
/// name rule (which compatibility code can make): `del` skips both, so removing the directory
/// would orphan them.
pub(super) fn app_remove(ptr: u64, len: u64) -> Result<i64, i64> {
    supervisor()?;
    let name = name_in(ptr, len)?;
    let dir = [APPS, &name].concat();
    // SAFETY: `disk`'s context.
    let r = disk(|cx| unsafe {
        if !dsk::is_dir(cx, &dir)? {
            return Ok(Err(E_NOENT));
        }
        let d = [&dir[..], b"/"].concat();
        if !list(cx, &d, true, 0)?.is_empty()
            || list(cx, &d, false, usize::MAX)?
                .iter()
                .any(|n| app::name(n).is_err())
        {
            return Ok(Err(E_LIMIT));
        }
        dsk::del(cx, &[&dir[..], b"/*"].concat(), false, false)?;
        dsk::del(cx, &dir, false, true)?;
        Ok(Ok(0))
    })?;
    if r.is_ok() {
        // The deletion committed even if the following enumeration fails or overflows.
        super::window::app_removed(&name);
        refresh_apps();
    }
    r
}

/// A file service path of `len` bytes at `ptr` (`app::path`), copied once, as a path on drive C.
fn path_in(ptr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > app::PATH_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; app::PATH_MAX];
    let p = &mut buf[..len as usize];
    copy_in(ptr, p)?;
    app::path(p)?;
    // Its callers write the file service or install from it, each a change (AD16, I75).
    allowed(p, true)?;
    Ok([FILES_DIR, p].concat())
}

/// Whether the project at `path` (a file service path) has checkpoints. They are never changed
/// or removed (AD8), so such a project is neither removed nor renamed: a project made later
/// under its name would restore them, and a renamed one would lose them.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn has_history(cx: &dsk::Ctx, path: &[u8]) -> Result<bool, dsk::Throw> {
    let p = &path[FILES_DIR.len()..];
    // SAFETY: the caller's. Only projects own history.
    unsafe { Ok(!p.contains(&b'/') && dsk::is_dir(cx, &[HISTORY, p].concat())?) }
}

/// `file_remove(name, len)` (AD10, docs/AD10-Files-Contract.md): removes the file `name`, or
/// the directory `name` when it holds no entry at all, in one transaction. `E_NOENT` when there
/// is neither, `E_EXIST` for a directory that holds an entry (a hidden one included, which
/// compatibility code can make), so nothing is ever left allocated without its directory, and
/// `E_RIGHTS` for a project with checkpoints (`has_history`).
pub(super) fn file_remove(ptr: u64, len: u64) -> Result<i64, i64> {
    let path = path_in(ptr, len)?;
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        if dsk::is_dir(cx, &path)? {
            let d = [&path[..], b"/"].concat();
            if !list(cx, &d, true, 0)?.is_empty() || !list(cx, &d, false, 0)?.is_empty() {
                return Ok(Err(E_EXIST));
            }
            if has_history(cx, &path)? {
                return Ok(Err(E_RIGHTS));
            }
            dsk::del(cx, &path, false, true)?;
        } else if dsk::file_find(cx, &path, null_mut(), 0)? {
            dsk::del(cx, &path, false, false)?;
        } else {
            return Ok(Err(E_NOENT));
        }
        Ok(Ok(0))
    })?
}

/// The same preflight owns all source, destination and child metadata.
fn info(
    cx: &dsk::Ctx,
    path: &[u8],
    ranges: &mut dsk::WorkspaceRanges,
) -> Result<Result<FileInfo, i64>, dsk::Throw> {
    let scan = match children(cx, parent(path), DIR_ENTRIES, ranges)? {
        Ok(scan) => scan,
        Err(e) => return Ok(Err(e)),
    };
    let Some(entry) = scan.find(&path[parent(path).len() + 1..]) else {
        return Ok(Err(E_NOENT));
    };
    let (dir, size, date, cluster) = (entry.dir, entry.size, entry.date, entry.cluster);
    let mut record = [0; 40];
    let mut day = 0;
    if date > 0 && date >> 32 < 3_652_425 {
        let d = klib::date::date2struct(date);
        day = i64::from(d.year) * 10000 + i64::from(d.mon) * 100 + i64::from(d.day_of_mon);
    }
    for (field, word) in record
        .chunks_exact_mut(8)
        .zip([i64::from(dir), size, date, cluster, day])
    {
        field.copy_from_slice(&word.to_le_bytes());
    }
    Ok(Ok(record))
}

fn parent(path: &[u8]) -> &[u8] {
    &path[..path.iter().rposition(|&b| b == b'/').unwrap_or(0)]
}

/// Reserve all possible bitmap blocks as well as the payload and metadata.
/// The ordinary disk commit releases begin_single, including on an empty call.
fn reserve_change(cx: &dsk::Ctx, writes: usize) -> Result<bool, dsk::Throw> {
    // SAFETY: disk holds C exclusively. No unjournaled fallback is permitted.
    unsafe {
        let bd = dsk::drv_is_writable(cx, b'C')?;
        let (_, _, sectors) = dsk::red_sea_free(cx, b'C')?;
        let bitmap = (sectors as u64).div_ceil(4096) as usize;
        Ok(crate::journal::begin_install(
            bd,
            writes.saturating_add(bitmap),
        ))
    }
}

/// A parent insertion may relocate the directory. Count the full replacement,
/// every child link, the parent entry, each insertion and each source deletion.
fn prepare_insert(
    cx: &dsk::Ctx,
    path: &[u8],
    plan: dsk::WorkspaceDir,
    payload: usize,
    entries: usize,
) -> Result<bool, dsk::Throw> {
    let dir = &parent(path)[2..];
    // SAFETY: path is a checked absolute path on C. The scan and prepare
    // share the same lock, with no writes between them.
    unsafe {
        let dv = dsk::let2drv(cx, b'C')?;
        let Some(growth) = plan.growth() else {
            return Ok(false);
        };
        let needed = payload + growth;
        room(cx, needed as i64)?;
        if !reserve_change(cx, needed + 2 * entries)? {
            return Ok(false);
        }
        plan.prepare(cx, dv, dir)?;
        Ok(true)
    }
}

fn children(
    cx: &dsk::Ctx,
    path: &[u8],
    limit: usize,
    ranges: &mut dsk::WorkspaceRanges,
) -> Result<Result<dsk::WorkspaceDir, i64>, dsk::Throw> {
    // SAFETY: disk owns C and the walk starts from its checked root.
    unsafe { dsk::workspace_dir(cx, dsk::let2drv(cx, b'C')?, &path[2..], limit, ranges) }
}

/// Finish registration while still inside the disk call. This consumes the
/// shared range set before any payload reads, reservation or staging.
fn verified(cx: &dsk::Ctx, ranges: dsk::WorkspaceRanges) -> Result<bool, dsk::Throw> {
    // SAFETY: all children scans used C under this same disk lock.
    unsafe { ranges.verify(cx, dsk::let2drv(cx, b'C')?) }
}

/// Listing and stat finish their only scan before returning data to the caller.
fn workspace_read<T>(
    read: impl FnOnce(&dsk::Ctx, &mut dsk::WorkspaceRanges) -> Result<Result<T, i64>, dsk::Throw>,
) -> Result<T, i64> {
    disk(|cx| {
        let mut ranges = dsk::WorkspaceRanges::default();
        let result = read(cx, &mut ranges)?;
        if result.is_ok() && !verified(cx, ranges)? {
            return Ok(Err(E_LIMIT));
        }
        Ok(result)
    })?
}

/// Keep the original AD10 rename contract separate. A Files rename checks
/// every directory on the way down, even if the old and new names are short.
fn rename_fits(
    cx: &dsk::Ctx,
    path: &[u8],
    new_len: usize,
    ranges: &mut dsk::WorkspaceRanges,
) -> Result<bool, dsk::Throw> {
    let mut pending = alloc::vec![(path.to_vec(), new_len)];
    let mut left = DIR_ENTRIES;
    while let Some((dir, len)) = pending.pop() {
        let Ok(scan) = children(cx, &dir, left, ranges)? else {
            return Ok(false);
        };
        left -= scan.entries.len();
        for entry in scan.entries {
            let next = len + 1 + entry.name.len();
            if next > FILES_DIR.len() + app::PATH_MAX {
                return Ok(false);
            }
            if entry.dir {
                let sub = [&dir[..], b"/", &entry.name].concat();
                if app::directory(&sub[FILES_DIR.len()..]).is_err() {
                    return Ok(false);
                }
                pending.push((sub, next));
            }
        }
    }
    Ok(true)
}

/// Same records as dir_list, but only after validating the complete path.
fn workspace_list(ptr: u64, len: u64, buf: u64, cap: u64) -> Result<i64, i64> {
    let name = if len == 0 {
        Vec::new()
    } else {
        directory_in(ptr, len)?
    };
    let path = [FILES_DIR, &name].concat();
    let scan = match workspace_read(|cx, ranges| children(cx, &path, DIR_ENTRIES, ranges)) {
        Ok(scan) => scan,
        Err(E_NOENT) if name.is_empty() => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    let prefix = if name.is_empty() {
        name
    } else {
        [&name[..], b"/"].concat()
    };
    for entry in scan.entries {
        app::list_entries(
            &mut out,
            &prefix,
            core::slice::from_ref(&entry.name),
            entry.dir,
            DIR_ENTRIES,
            cap,
        )?;
    }
    writable(state(), buf, out.len() as u64)?;
    copy_out(buf, &out)?;
    Ok(out.len() as i64)
}

/// Preflight both paths for every child, including hidden entries. Stage
/// parents first, then remove sources in reverse order in the same journal.
fn transfer_tree(
    cx: &dsk::Ctx,
    from: Vec<u8>,
    to: Vec<u8>,
    folder: bool,
    moving: bool,
    plan: dsk::WorkspaceDir,
    mut ranges: dsk::WorkspaceRanges,
) -> Result<Result<i64, i64>, dsk::Throw> {
    let mut tree = alloc::vec![(from, to, folder, Vec::new())];
    let mut counts = [0; PROJECT_FILES];
    let mut payload = 0;
    let mut left = FILE_MAX;
    let mut i = 0;
    // SAFETY: disk owns cx throughout. Paths stay in the validated workspace.
    // After staging starts every failure must reach disk as Throw.
    unsafe {
        while i < tree.len() {
            let (a, b, dir, _) = &tree[i];
            if *dir {
                let src = [&a[..], b"/"].concat();
                let dst = [&b[..], b"/"].concat();
                let scan = match children(cx, a, PROJECT_FILES, &mut ranges)? {
                    Ok(scan) => scan,
                    Err(e) => return Ok(Err(e)),
                };
                if tree.len() + scan.entries.len() > PROJECT_FILES {
                    return Ok(Err(E_LIMIT));
                }
                counts[i] = scan.entries.len();
                // RedSea reserves the two dot slots and an end marker.
                payload += (counts[i] + 3).div_ceil(8);
                for entry in scan.entries {
                    let (name, sub) = (entry.name, entry.dir);
                    let old = [&src[..], &name].concat();
                    let new = [&dst[..], &name].concat();
                    if app::transfer(&old[FILES_DIR.len()..], &new[FILES_DIR.len()..], sub).is_err()
                    {
                        return Ok(Err(E_INVAL));
                    }
                    tree.push((old, new, sub, Vec::new()));
                }
            }
            i += 1;
        }
        // All source metadata and the destination's relocation writes
        // now share one validated range set. Only now read file contents.
        if plan.growth().is_none() || !verified(cx, ranges)? {
            return Ok(Err(E_LIMIT));
        }
        for (a, _, dir, bytes) in &mut tree {
            if !*dir {
                *bytes = match read_exact(cx, a, left)? {
                    Ok(data) => data,
                    Err(e) => return Ok(Err(e)),
                };
                left -= bytes.len();
                payload += blocks(bytes.len()) as usize;
            }
        }
        if !prepare_insert(cx, &tree[0].1, plan, payload, tree.len())? {
            return Ok(Err(E_LIMIT));
        }
        for (i, (_, path, dir, data)) in tree.iter().enumerate() {
            if *dir {
                if !dsk::dir_mk(cx, path, counts[i] as i64)? {
                    return Err(dsk::Throw::File);
                }
            } else if dsk::file_write(cx, path, data, 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
        }
        if moving {
            for (path, _, dir, _) in tree.iter().rev() {
                dsk::del(cx, path, false, *dir)?;
            }
        }
    }
    Ok(Ok(0))
}

/// Call 59. Low byte selects operation. Upper bytes count the destination,
/// list capacity or initial file bytes. Disk addresses only come from C.
pub(super) fn workspace(ptr: u64, len: u64, buf: u64, request: u64) -> Result<i64, i64> {
    unconfined()?;
    let op = request & 255;
    let n = request >> 8;
    if op == WS_LIST {
        return workspace_list(ptr, len, buf, n);
    }
    let a = path_in(ptr, len)?;
    if !matches!(
        (op, n),
        (WS_STAT | WS_DELETE | WS_MKDIR, 0) | (WS_COPY | WS_MOVE, 1..=75) | (WS_INIT, 1..=512)
    ) {
        return Err(E_INVAL);
    }
    if op == WS_STAT {
        writable(state(), buf, 40)?;
        let record = workspace_read(|cx, ranges| info(cx, &a, ranges))?;
        copy_out(buf, &record)?;
        return Ok(0);
    }
    if crate::install::live() {
        return Err(E_NOSYS);
    }
    if matches!(op, WS_MKDIR | WS_INIT) {
        let mut initial = [0; 512];
        let dir = if op == WS_INIT {
            if !a[FILES_DIR.len()..].contains(&b'/') {
                return Err(E_INVAL);
            }
            copy_in(buf, &mut initial[..n as usize])?;
            parent(&a)
        } else {
            a.as_slice()
        };
        app::directory(&dir[FILES_DIR.len()..])?;
        // SAFETY: disk owns C from the verified parent scan through commit.
        // The new directory has room for its first leaf. Both allocations
        // are single blocks, after any relocation reserved by prepare_insert.
        return disk(|cx| unsafe {
            let mut ranges = dsk::WorkspaceRanges::default();
            let plan = match children(cx, parent(dir), DIR_ENTRIES, &mut ranges)? {
                Ok(scan) => scan,
                Err(e) => return Ok(Err(e)),
            };
            if plan.find(&dir[parent(dir).len() + 1..]).is_some() {
                return Ok(Err(E_EXIST));
            }
            let entries = 1 + usize::from(op == WS_INIT);
            if op == WS_INIT {
                ranges.check_allocations(cx)?;
            }
            if !verified(cx, ranges)? || !prepare_insert(cx, dir, plan, entries, entries)? {
                return Ok(Err(E_LIMIT));
            }
            if !dsk::dir_mk(cx, dir, 0)? {
                return Err(dsk::Throw::File);
            }
            if op == WS_INIT && dsk::file_write(cx, &a, &initial[..n as usize], 0, 0)? == 0 {
                return Err(dsk::Throw::File);
            }
            Ok(Ok(0))
        })?;
    }
    let mut expected = [0; 40];
    copy_in(buf, &mut expected)?;
    let b = if n == 0 {
        Vec::new()
    } else {
        path_in(buf.checked_add(40).ok_or(E_FAULT)?, n)?
    };
    // SAFETY: disk serializes validation and publication. Paths were copied
    // once and checked; only a fresh lookup selects the entry to change.
    disk(|cx| unsafe {
        let mut ranges = dsk::WorkspaceRanges::default();
        let current = match info(cx, &a, &mut ranges)? {
            Ok(record) => record,
            Err(e) => return Ok(Err(e)),
        };
        if current != expected {
            return Ok(Err(E_EXIST));
        }
        let dir = current[0] == 1;
        let rel = &a[FILES_DIR.len()..];
        if dir && op != WS_COPY && !rel.contains(&b'/') {
            match children(cx, HISTORY, DIR_ENTRIES, &mut ranges)? {
                Ok(scan) if scan.contains_dir(rel) => return Ok(Err(E_RIGHTS)),
                Ok(_) | Err(E_NOENT) => {}
                Err(e) => return Ok(Err(e)),
            }
        }
        if op == WS_DELETE {
            if dir {
                match children(cx, &a, DIR_ENTRIES, &mut ranges)? {
                    Ok(scan) if !scan.entries.is_empty() => return Ok(Err(E_EXIST)),
                    Err(e) => return Ok(Err(e)),
                    _ => {}
                }
            }
            if !verified(cx, ranges)? || !reserve_change(cx, 1)? {
                return Ok(Err(E_LIMIT));
            }
            dsk::del(cx, &a, false, dir)?;
            return Ok(Ok(0));
        }
        if let Err(e) = app::transfer(&a[FILES_DIR.len()..], &b[FILES_DIR.len()..], dir) {
            return Ok(Err(e));
        }
        let plan = match children(cx, parent(&b), DIR_ENTRIES, &mut ranges)? {
            Ok(scan) => scan,
            Err(e) => return Ok(Err(e)),
        };
        if plan.find(&b[parent(&b).len() + 1..]).is_some() {
            return Ok(Err(E_EXIST));
        }
        // Both paths have now been checked under the same lock.
        if op == WS_MOVE && parent(&a) == parent(&b) {
            if dir && b.len() > a.len() && !rename_fits(cx, &a, b.len(), &mut ranges)? {
                return Ok(Err(E_LIMIT));
            }
            if !verified(cx, ranges)? || !reserve_change(cx, 1)? {
                return Ok(Err(E_LIMIT));
            }
            return Ok(if dsk::rename(cx, &a, &b[parent(&b).len() + 1..])? {
                Ok(0)
            } else {
                Err(E_EXIST)
            });
        }
        transfer_tree(cx, a, b, dir, op == WS_MOVE, plan, ranges)
    })?
}

/// A longer directory name must not put descendants beyond the service path limit.
/// One budget covers files and directories across the whole subtree.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn fits(cx: &dsk::Ctx, root: &[u8], new_len: usize) -> Result<bool, dsk::Throw> {
    let room = FILES_DIR.len() + app::PATH_MAX - new_len;
    // SAFETY: both paths were validated under FILES_DIR and the disk context is live.
    unsafe {
        let dv = dsk::let2drv(cx, root[0])?;
        let clus = dsk::name2dir_clus(cx, dv, &root[2..])?;
        dsk::red_sea_tree_fits(cx, dv, clus, DIR_ENTRIES, room, |n| app::file(n).is_ok())
    }
}

/// `file_rename(from, flen, to, tlen)` (AD10): gives the file or directory `from` the path `to`
/// in one transaction, so after a crash it lies under one of the two. Within one directory
/// the entry is renamed in place (`dsk::rename`), a project with its files; a file moved to
/// another directory is written there and deleted here, at most `FILE_MAX` bytes (`E_LIMIT`).
/// A file `to` is replaced. `E_NOENT` without `from` or `to`'s parent, `E_EXIST` when `to`
/// is a directory or a directory would replace a file, `E_INVAL` for changing its parent,
/// `E_RIGHTS` for a project with checkpoints (`has_history`).
pub(super) fn file_rename(from: u64, flen: u64, to: u64, tlen: u64) -> Result<i64, i64> {
    let (a, b) = (path_in(from, flen)?, path_in(to, tlen)?);
    let split = |p: &[u8]| p.iter().rposition(|&c| c == b'/').unwrap_or(0);
    let same = a[..split(&a)] == b[..split(&b)];
    let confined = cur(state()).confine.is_some();
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe {
        let directory = dsk::is_dir(cx, &a)?;
        if !directory && !dsk::file_find(cx, &a, null_mut(), 0)? {
            return Ok(Err(E_NOENT));
        }
        if a == b {
            return Ok(Ok(0));
        }
        if directory && (!same || app::directory(&b[FILES_DIR.len()..]).is_err()) {
            return Ok(Err(E_INVAL));
        }
        if directory && has_history(cx, &a)? {
            return Ok(Err(E_RIGHTS));
        }
        if let Err(e) = writable_in(cx, &b)? {
            return Ok(Err(e));
        }
        let taken = dsk::file_find(cx, &b, null_mut(), 0)?;
        if directory && taken {
            return Ok(Err(E_EXIST));
        }
        if same {
            if directory && b.len() > a.len() && !fits(cx, &a, b.len())? {
                return Ok(Err(E_LIMIT));
            }
            if taken {
                dsk::del(cx, &b, false, false)?;
            }
            return match dsk::rename(cx, &a, &b[split(&b) + 1..])? {
                true => Ok(Ok(0)),
                false => Err(dsk::Throw::File), // checked above; abandon what `del` staged
            };
        }
        let data = match read_exact(cx, &a, FILE_MAX)? {
            Ok(d) => d,
            Err(e) => return Ok(Err(e)),
        };
        let reserve = if confined {
            RESERVE + dir_blocks(cx, &b[..split(&b)])? + 1
        } else {
            0
        };
        room(cx, blocks(data.len()) + reserve)?;
        if dsk::file_write(cx, &b, &data, 0, 0)? == 0 {
            return Err(dsk::Throw::File);
        }
        dsk::del(cx, &a, false, false)?;
        Ok(Ok(0))
    })?
}

/// `files_write(request, len)` (I93): writes the files of an `app::files_request`, at most
/// `app::FILES_MAX` of `app::FILES_BYTES` together, in one transaction, so after a crash all
/// or none of them have their new contents. Every file is checked as `file_open` and
/// `handle_close` check a write (confinement, a project that exists, no directory replaced,
/// room on drive C with a confined process's reserve) before anything is written. The number
/// of files written; `E_INVAL` or `E_LIMIT` for a request `app::files` refuses.
pub(super) fn files_write(ptr: u64, len: u64) -> Result<i64, i64> {
    if len > app::FILES_REQUEST_MAX as u64 {
        return Err(E_LIMIT);
    }
    // A length the process chose: a heap that cannot hold it is `E_LIMIT`, never a panic.
    let mut req = Vec::new();
    req.try_reserve_exact(len as usize).map_err(|_| E_LIMIT)?;
    req.resize(len as usize, 0);
    copy_in(ptr, &mut req)?;
    let files = app::files(&req)?;
    let mut paths = Vec::new();
    for (p, _) in &files {
        allowed(p, true)?;
        paths.push([FILES_DIR, p].concat());
    }
    let writes: Vec<_> = paths
        .iter()
        .zip(&files)
        .map(|(path, (_, data))| (path.as_slice(), *data))
        .collect();
    commit_files(&writes, None)
}

struct Condition<'a> {
    expected: Option<&'a [u8]>,
    delete: bool,
}

/// Call 60. The path and both adjacent byte strings are owned by the kernel
/// before disk access. change_lengths bounds their sum to 5 MiB.
pub(super) fn file_change(ptr: u64, len: u64, data: u64, sizes: u64) -> Result<i64, i64> {
    let (old, new) = change_lengths(sizes)?;
    let path = path_in(ptr, len)?;
    let split = old.unwrap_or_default();
    let total = split + new.unwrap_or_default();
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(total).map_err(|_| E_LIMIT)?;
    bytes.resize(total, 0);
    if total != 0 {
        copy_in(data, &mut bytes)?;
    }
    let (before, after) = bytes.split_at(split);
    let condition = Condition {
        expected: old.map(|_| before),
        delete: new.is_none(),
    };
    commit_files(&[(&path, after)], Some(condition)).map(|_| 0)
}

/// All paths are validated absolute file-service paths with change permission.
/// Only call 60 supplies a condition, for exactly one file.
fn commit_files(writes: &View<'_>, condition: Option<Condition<'_>>) -> Result<i64, i64> {
    let confined = cur(state()).confine.is_some();
    let delete = condition.as_ref().is_some_and(|c| c.delete);
    // SAFETY: disk holds C from lookup through publication. All paths and
    // buffers are kernel-owned. The run is used only while C is unchanged.
    let result = disk(|cx| unsafe {
        let mut need = 0;
        let mut dirs: Vec<&[u8]> = Vec::new();
        for &(path, data) in writes {
            if let Err(e) = writable_in(cx, path)? {
                return Ok(Err(e));
            }
            if let Some(c) = &condition {
                let run = dsk::file_read_at(cx, path, 0, &mut [])?;
                match (run, c.expected) {
                    (None, None) => {}
                    (Some(r), Some(old)) if r.size == old.len() as i64 => {
                        dsk::red_sea_validate_extent(cx, path, r)?;
                        let mut buf = [0u8; 4096];
                        for (i, part) in old.chunks(buf.len()).enumerate() {
                            let off = (i * buf.len()) as u64;
                            let chunk = &mut buf[..part.len()];
                            dsk::run_read(cx, b'C', r, off, chunk)?;
                            if chunk != part {
                                return Ok(Err(E_EXIST));
                            }
                        }
                    }
                    _ => return Ok(Err(E_EXIST)),
                }
            }
            need += blocks(data.len());
            let dir = &path[..path.iter().rposition(|&c| c == b'/').unwrap_or(0)];
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        if confined && !delete {
            // As `handle_close`: the reserve stays free, also after each directory grows.
            need += RESERVE;
            for d in &dirs {
                need += dir_blocks(cx, d)? + 1;
            }
        }
        room(cx, need)?;
        // Deleting a matched file releases its run and touches its directory
        // slot. A zero-byte replacement covers both without allocating data.
        let required = dsk::red_sea_write_plan(cx, writes, false)?;
        let bd = dsk::drv_is_writable(cx, b'C')?;
        let reservation = crate::journal::reserve_files(bd, required);
        if reservation == Some(false) {
            // A rejected begin_single leaves the journal empty and unreserved.
            let exact = dsk::red_sea_write_plan(cx, writes, true)?;
            if crate::journal::reserve_files(bd, exact) != Some(true) {
                return Err(dsk::Throw::Drv);
            }
        }
        let dv = dsk::let2drv(cx, b'C')?;
        let root = (*dv).root_clus;
        let staged = writes.iter().try_for_each(|&(path, data)| {
            if delete {
                if dsk::del(cx, path, false, false)? != 1 {
                    return Err(dsk::Throw::File);
                }
            } else if dsk::file_write(cx, path, data, 0, 0)? == 0 {
                return Err(dsk::Throw::File); // abandons the files written before it
            }
            #[cfg(debug_assertions)]
            if crate::journal::FAULT == Some("files-root") && (*dv).root_clus != root {
                log!("journal: fault files-root after staged root relocation");
                return Err(dsk::Throw::BlkDev);
            }
            Ok(())
        });
        // DirGrow publishes the new root in memory immediately. For this
        // rare journaled move, keep the old root through the commit itself.
        // The normal disk epilogue finds an empty journal on success. On
        // failure it still abandons staged writes or preserves pending replay.
        if reservation.is_some() && (*dv).root_clus != root {
            if let Err(e) = staged.and_then(|()| crate::journal::commit()) {
                (*dv).root_clus = root;
                dsk::red_sea_free_free_lst(dv);
                (*dv).cur_fat_blk_num = -1;
                (*dv).fat_blk_dirty = 0;
                return Err(e);
            }
        } else {
            staged?;
        }
        Ok(Ok(writes.len() as i64))
    });
    #[cfg(debug_assertions)]
    if crate::journal::FAULT == Some("files-root")
        && result.is_err()
        && read_file(b"C:/Keep", 16).as_deref() == Ok(b"committed")
    {
        log!("journal: committed root readable after abort");
    }
    result?
}
