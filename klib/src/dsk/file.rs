//! Directories and files by name: Kernel/BlkDev/DskDirA.HC, DskDirB.HC, DskDirContext.HC,
//! DskFind.HC, DskFile.HC, DskCFile.HC and DskCopy.HC. Safety: see the parent module.
use super::redsea::{cfile_name, de_zero};
use super::*;
use crate::compress::{HEADER, compress, expand_buf};
use crate::qsort::qsort_i64;
use crate::str::{mstr_util, str_first_rem, str_last_rem, str_occ};

const TRIM: i64 = SUF_REM_LEADING | SUF_REM_TRAILING | SUF_REM_CTRL_CHARS;

/// `DirNew` (DskDirA.HC:1): writes a directory entry into the directory `cur_dir`.
pub unsafe fn dir_new(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    tmpde: *mut CDirEntry,
    free_old_chain: bool,
) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        if (*dv).fs_type as i64 != FSt_REDSEA {
            return Ok(false);
        }
        red_sea_dir_new(cx, dv, cur_dir, tmpde, free_old_chain)
    }
}

/// `DirEntryDel` (DskDirA.HC:14): frees a node of a `FilesFind` tree.
pub unsafe fn dir_entry_del(tmpde: *mut CDirEntry) {
    if !tmpde.is_null() {
        // SAFETY: the node and its name are live allocations.
        unsafe {
            free((*tmpde).full_name);
            free(tmpde.cast());
        }
    }
}

/// `DirTreeDel` (DskDirA.HC:33): frees a `FilesFind` tree.
pub unsafe fn dir_tree_del(mut tmpde: *mut CDirEntry) {
    // SAFETY: the tree's nodes are live allocations.
    unsafe {
        while !tmpde.is_null() {
            let next = (*tmpde).next;
            dir_tree_del((*tmpde).sub);
            dir_entry_del(tmpde);
            tmpde = next;
        }
    }
}

pub(super) fn name_key(name: &[u8]) -> (&[u8], &[u8]) {
    match file_ext_dot(name) {
        Some(i) => (&name[i + 1..], &name[..i]),
        None => (&[], name),
    }
}

/// `DirEntryCompareName` (DskDirA.HC:59): directories first, then by extension, then by name.
unsafe fn dir_entry_compare_name(e1: *mut CDirEntry, e2: *mut CDirEntry) -> i64 {
    // SAFETY: both are live nodes.
    unsafe {
        let (d1, d2) = (
            (*e1).attr as i64 & RS_ATTR_DIR,
            (*e2).attr as i64 & RS_ATTR_DIR,
        );
        if d1 != d2 {
            return if d2 != 0 { 1 } else { -1 };
        }
        name_key(de_name(e1)).cmp(&name_key(de_name(e2))) as i64
    }
}

/// `DirFilesSort` (DskDirA.HC:89): sorts a list and the lists under it, by name (key 0)
/// or by first block (key 1).
pub unsafe fn dir_files_sort(tmpde: *mut *mut CDirEntry, key: i64) {
    // SAFETY: the list's nodes are live; the sorted values are those nodes.
    unsafe {
        let mut sort_buf = Vec::new();
        let mut tmpde1 = *tmpde;
        while !tmpde1.is_null() {
            sort_buf.push(tmpde1 as i64);
            tmpde1 = (*tmpde1).next;
        }
        if sort_buf.len() > 1 {
            qsort_i64(&mut sort_buf, &mut |e1, e2| {
                let (e1, e2) = (e1 as *mut CDirEntry, e2 as *mut CDirEntry);
                if key == 0 {
                    dir_entry_compare_name(e1, e2)
                } else {
                    (*e1).clus.wrapping_sub((*e2).clus)
                }
            });
            *tmpde = sort_buf[0] as *mut CDirEntry;
            sort_buf.push(0);
            for pair in sort_buf.windows(2) {
                (*(pair[0] as *mut CDirEntry)).next = pair[1] as *mut CDirEntry;
            }
        }
        let mut tmpde1 = *tmpde;
        while !tmpde1.is_null() {
            if !(*tmpde1).sub.is_null() {
                dir_files_sort(&raw mut (*tmpde1).sub, key);
            }
            tmpde1 = (*tmpde1).next;
        }
    }
}

/// `DirFilesFlatten` (DskDirA.HC:133): links a tree into one list at `res`, without the
/// directories under `FUF_JUST_FILES`; returns where the list ends.
pub unsafe fn dir_files_flatten(
    mut tmpde: *mut CDirEntry,
    mut res: *mut *mut CDirEntry,
    fuf_flags: i64,
) -> *mut *mut CDirEntry {
    // SAFETY: the tree's nodes are live; `res` points to a list link.
    unsafe {
        while !tmpde.is_null() {
            let next = (*tmpde).next;
            let del = (*tmpde).attr as i64 & RS_ATTR_DIR != 0 && fuf_flags & FUF_JUST_FILES != 0;
            if !del {
                *res = tmpde;
                res = &raw mut (*tmpde).next;
            }
            let sub = (*tmpde).sub;
            if !sub.is_null() {
                (*tmpde).sub = null_mut();
                res = dir_files_flatten(sub, res, fuf_flags);
            }
            if del {
                dir_entry_del(tmpde);
            }
            tmpde = next;
        }
        *res = null_mut();
    }
    res
}

/// Changes to the drive `drv_let` unless it is the current one. False when `Drv` fails.
unsafe fn drv_to(cx: &Ctx, drv_let: u8) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe { Ok((*cx.fs).cur_dv == let2drv(cx, drv_let)? || drv(cx, drv_let)?) }
}

/// `Cd` (DskDirB.HC:9): changes the task's directory, to the home directory for `None`.
/// With `make_dirs` it makes the directories that are missing.
pub unsafe fn cd(cx: &Ctx, dirname: Option<&[u8]>, make_dirs: bool) -> Result<bool, Throw> {
    let mut dirname = dirname.unwrap_or(b"~");
    if dirname.is_empty() {
        return Ok(true);
    }
    // SAFETY: see the parent module.
    unsafe {
        if dirname.get(1) == Some(&b':') {
            if !drv_to(cx, dirname[0])? {
                return Ok(false);
            }
            dirname = &dirname[2..];
        }
        if dirname.first().is_none_or(|&c| c == b'/') || (*cx.fs).cur_dir.is_null() {
            cx.cur_dir_set(b"/")?;
            dirname = dirname.strip_prefix(b"/").unwrap_or(dirname);
        }
        let mut chg_to_buf = mstr_util(dirname, TRIM, 0.0);
        let mut new_cur_dir = cx.cur_dir();
        let mut res = true;
        while !chg_to_buf.is_empty() && res {
            let buf = str_first_rem(&mut chg_to_buf, b"/");
            match &buf[..] {
                b"" => new_cur_dir = b"/".to_vec(),
                b".." => {
                    str_last_rem(&mut new_cur_dir, b"/");
                    if new_cur_dir.is_empty() {
                        new_cur_dir.push(b'/');
                    }
                }
                b"~" => {
                    new_cur_dir = cx.home_dir().get(2..).unwrap_or(&[]).to_vec();
                    if !drv_to(cx, b'~')? {
                        return Ok(false);
                    }
                }
                b"." => {}
                _ => {
                    let cur_dir_clus = name2dir_clus(cx, (*cx.fs).cur_dv, &new_cur_dir)?;
                    res = red_sea_cd(cx, &buf, cur_dir_clus)?;
                    if !res && make_dirs {
                        cx.cur_dir_set(&new_cur_dir)?;
                        res = dir_mk(cx, &buf, 0)?;
                    }
                    if res {
                        if new_cur_dir != b"/" {
                            new_cur_dir.push(b'/');
                        }
                        new_cur_dir.extend_from_slice(&buf);
                    }
                }
            }
        }
        cx.cur_dir_set(&new_cur_dir)?;
        Ok(res)
    }
}

/// `IsDir` (DskDirB.HC:87): is the name an existing directory?
pub unsafe fn is_dir(cx: &Ctx, dir_name: &[u8]) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let dirc = dir_context_new(cx, &[dir_name, b"/*"].concat(), false, false, false)?;
        dir_context_del(cx, dirc, true)?;
        Ok(!dirc.is_null())
    }
}

/// `DirMk` (DskDirB.HC:162): makes a directory with room for `entry_cnt` entries. False
/// when it exists or cannot be made.
pub unsafe fn dir_mk(cx: &Ctx, filename: &[u8], entry_cnt: i64) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        if file_find(cx, filename, null_mut(), FUF_JUST_DIRS)? {
            return Ok(false);
        }
        with_dir(
            cx,
            dir_context_new(cx, filename, false, false, false)?,
            |dirc, cur_dir, mask| {
                if mask.is_empty() || !file_name_chk(mask) {
                    return Ok(false);
                }
                red_sea_mk_dir(
                    cx,
                    (*dirc).dv,
                    cur_dir,
                    &mstr_util(mask, TRIM, 0.0),
                    entry_cnt,
                )
            },
        )
    }
}

/// Runs `f` with a directory context, the directory it changed to and its mask, then
/// deletes the context, also when `f` fails. The default value for a null context.
unsafe fn with_dir<T: Default>(
    cx: &Ctx,
    dirc: *mut CDirContext,
    f: impl FnOnce(*mut CDirContext, &[u8], &[u8]) -> Result<T, Throw>,
) -> Result<T, Throw> {
    if dirc.is_null() {
        return Ok(T::default());
    }
    // SAFETY: `dirc` is a live context, whose mask is a string.
    unsafe {
        let res = f(dirc, &cx.cur_dir(), crate::cstr((*dirc).mask));
        dir_context_del(cx, dirc, true)?;
        res
    }
}

/// `DirContextDel` (DskDirContext.HC:1): frees a context and, with `restore`, changes back
/// to the drive and directory it saved.
pub unsafe fn dir_context_del(
    cx: &Ctx,
    dirc: *mut CDirContext,
    restore: bool,
) -> Result<(), Throw> {
    if dirc.is_null() {
        return Ok(());
    }
    // SAFETY: `dirc` is a live context; its strings are live allocations.
    unsafe {
        let (old_dv, old_dir) = ((*dirc).old_dv, crate::cstr((*dirc).old_dir).to_vec());
        let has_dir = !(*dirc).old_dir.is_null();
        free((*dirc).old_dir);
        free((*dirc).mask);
        free(dirc.cast());
        if restore && !old_dv.is_null() && !(*old_dv).bd.is_null() {
            if (*(*old_dv).bd).flags as i64 & BDF_INIT_IN_PROGRESS != 0 {
                (*cx.fs).cur_dv = old_dv;
                cx.cur_dir_set(b"/")?;
            } else if has_dir {
                drv(cx, drv2let(cx, old_dv)?)?;
                cd(cx, Some(&old_dir), false)?;
            }
        }
    }
    Ok(())
}

/// `DirContextNew` (DskDirContext.HC:23): saves the task's drive and directory, changes
/// to the directory of `mask` and keeps the rest as the context's mask. With `make_mask`
/// a mask that names a directory is entered and becomes `*`. Null when a directory does
/// not exist.
pub unsafe fn dir_context_new(
    cx: &Ctx,
    mask: &[u8],
    make_mask: bool,
    make_dirs: bool,
    no_mask: bool,
) -> Result<*mut CDirContext, Throw> {
    // SAFETY: the context is a fresh allocation.
    unsafe {
        let dirc = cx.calloc(size_of::<CDirContext>())?.cast::<CDirContext>();
        (*dirc).old_dv = (*cx.fs).cur_dv;
        let res = match cx.str_new(&cx.cur_dir()) {
            Ok(old_dir) => {
                (*dirc).old_dir = old_dir;
                dir_context_enter(cx, dirc, mask, make_mask, make_dirs, no_mask)
            }
            Err(e) => Err(e),
        };
        if res != Ok(true) {
            dir_context_del(cx, dirc, true)?; // the original leaks it when it throws
            return res.map(|_| null_mut());
        }
        Ok(dirc)
    }
}

/// The body of `DirContextNew`: false for a context that is not valid.
unsafe fn dir_context_enter(
    cx: &Ctx,
    dirc: *mut CDirContext,
    mask: &[u8],
    make_mask: bool,
    make_dirs: bool,
    no_mask: bool,
) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let trimmed = mstr_util(mask, TRIM, 0.0);
        let mut mask = &trimmed[..];
        let mut valid = true;
        if mask.len() > 1 && mask[1] == b':' {
            valid = drv_to(cx, mask[0])?;
            mask = &mask[2..];
        }
        if mask.first() == Some(&b'~') && !drv_to(cx, b'~')? {
            valid = false;
        }
        (*dirc).dv = drv_chk((*cx.fs).cur_dv)?;
        let mut buf = mask.to_vec();
        let mut dmask = Vec::new();
        if !no_mask {
            let mut rest = Vec::new();
            if str_occ(&buf, b';' as i64) != 0 {
                rest = buf;
                buf = str_first_rem(&mut rest, b";");
                rest.insert(0, b';');
            }
            dmask = str_last_rem(&mut buf, b"/");
            dmask.extend_from_slice(&rest);
        }
        if mask.first() == Some(&b'/') && buf.is_empty() {
            buf.push(b'/');
        }
        // If it began with a directory, change to it.
        if !buf.is_empty() && !cd(cx, Some(&buf), make_dirs)? {
            valid = false;
        }
        if valid && make_mask {
            // Try the mask to see if it is a directory; if so, change to it.
            if dmask.is_empty()
                || (!make_dirs || file_name_chk(&dmask)) && cd(cx, Some(&dmask), make_dirs)?
            {
                dmask = b"*".to_vec();
            }
        }
        (*dirc).mask = cx.str_new(&dmask)?;
        Ok(valid)
    }
}

/// `FilesFind` (DskFind.HC:27): the files that match a mask, as a list or, with
/// `FUF_RECURSE`, a tree; sorted by name. Null when nothing matches.
pub unsafe fn files_find(
    cx: &Ctx,
    files_find_mask: &[u8],
    fuf_flags: i64,
) -> Result<*mut CDirEntry, Throw> {
    if fuf_flags & !FUG_FILES_FIND != 0 {
        return Err(Throw::Fuf);
    }
    // SAFETY: see the parent module.
    unsafe {
        if fuf_flags & FUF_SINGLE != 0 {
            let res = cx.calloc(size_of::<CDirEntry>())?.cast::<CDirEntry>();
            let found = file_find(cx, files_find_mask, res, 0);
            if found != Ok(true) {
                free(res.cast());
                return found.map(|_| null_mut());
            }
            return Ok(res);
        }
        let dirc = dir_context_new(cx, files_find_mask, true, false, false)?;
        with_dir(cx, dirc, |_, _, mask| {
            // `FilesFind2` (DskFind.HC:1)
            let mut res = red_sea_files_find(cx, mask, fuf_flags, null_mut())?;
            if !res.is_null() {
                dir_files_sort(&mut res, 0);
                if fuf_flags & (FUF_FLATTEN_TREE | FUF_JUST_FILES) != 0 {
                    dir_files_flatten(res, &mut res, fuf_flags);
                }
                if fuf_flags & FUF_CLUS_ORDER != 0 {
                    dir_files_sort(&mut res, 1);
                }
            }
            Ok(Ptr(res))
        })
        .map(|p| p.0)
    }
}

/// A pointer whose default is null, for `with_dir`.
struct Ptr<T>(*mut T);
impl<T> Default for Ptr<T> {
    fn default() -> Self {
        Ptr(null_mut())
    }
}

/// `FileFind` (DskFind.HC:54): looks a file or directory up by name; with
/// `FUF_Z_OR_NOT_Z` also under the name with or without `.Z`, with `FUF_SCAN_PARENTS`
/// also in the directories above. Fills `de` unless it is null; the caller frees its
/// `full_name`.
pub unsafe fn file_find(
    cx: &Ctx,
    filename: &[u8],
    de_out: *mut CDirEntry,
    fuf_flags: i64,
) -> Result<bool, Throw> {
    if fuf_flags & !FUG_FILE_FIND != 0 {
        return Err(Throw::Fuf);
    }
    // SAFETY: `de_out` is null or a `CDirEntry`.
    unsafe {
        if !de_out.is_null() {
            de_out.write_bytes(0, 1);
        }
        if filename.len() > 1 && filename[1] == b':' && let2drv(cx, filename[0]).is_err() {
            return Ok(false);
        }
        let altname = toggle_z_vec(filename);
        let names = [filename, &altname[..]];
        let names = &names[..if fuf_flags & FUF_Z_OR_NOT_Z != 0 {
            2
        } else {
            1
        }];
        let mut de = de_zero();
        for parents in [false, true] {
            if parents && fuf_flags & FUF_SCAN_PARENTS == 0 {
                break;
            }
            for curname in names {
                let dirc = dir_context_new(cx, curname, false, false, false)?;
                let found = with_dir(cx, dirc, |dirc, _, mask| {
                    let dv = (*dirc).dv;
                    loop {
                        let cur_dir = cx.cur_dir();
                        if parents {
                            if cur_dir == b"/" {
                                return Ok(None);
                            }
                            cd(cx, Some(b".."), false)?;
                        }
                        let cur_dir = cx.cur_dir();
                        let cur_dir_clus = name2dir_clus(cx, dv, &cur_dir)?;
                        if red_sea_file_find(cx, dv, cur_dir_clus, mask, &mut de, fuf_flags)? {
                            let sep: &[u8] = if cur_dir == b"/" { b"" } else { b"/" };
                            let drv = drv2let(cx, null_mut())?.to_ascii_uppercase();
                            return Ok(Some(
                                [&[drv, b':'], &cur_dir[..], sep, de_name(&de)].concat(),
                            ));
                        }
                        if !parents {
                            return Ok(None);
                        }
                    }
                })?;
                if let Some(full_name) = found {
                    if !de_out.is_null() {
                        de.full_name = cx.str_new(&full_name)?;
                        *de_out = de;
                    }
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// `FileRead` (DskFile.HC:1): a whole file in a new allocation with a zero behind it, or
/// null. Tries the name, then the name with or without `.Z`, then both in the directories
/// above. A file found under a `.Z` name is expanded.
pub unsafe fn file_read(
    cx: &Ctx,
    filename: &[u8],
    size_out: Option<&mut i64>,
    attr_out: Option<&mut i64>,
) -> Result<*mut u8, Throw> {
    // SAFETY: see the parent module; a file's buffer holds `size` bytes.
    unsafe {
        let absname = file_name_abs_vec(cx, filename, 0)?;
        let altname = toggle_z_vec(&absname);
        let (mut res, mut size, mut attr) = (null_mut(), 0, 0);
        'found: for parents in [false, true] {
            for curname in [&absname, &altname] {
                let dirc = dir_context_new(cx, curname, false, false, false)?;
                res = with_dir(cx, dirc, |dirc, _, mask| {
                    let mut res = null_mut();
                    if !parents {
                        res = red_sea_file_read(
                            cx,
                            (*dirc).dv,
                            &cx.cur_dir(),
                            mask,
                            &mut size,
                            &mut attr,
                        )?;
                    }
                    while parents && res.is_null() && cx.cur_dir() != b"/" {
                        cd(cx, Some(b".."), false)?;
                        res = red_sea_file_read(
                            cx,
                            (*dirc).dv,
                            &cx.cur_dir(),
                            mask,
                            &mut size,
                            &mut attr,
                        )?;
                    }
                    Ok(Ptr(res))
                })?
                .0;
                if !res.is_null() {
                    break 'found;
                }
            }
        }
        if !res.is_null() && attr & RS_ATTR_COMPRESSED != 0 {
            let arc = res;
            // The file's bytes are known; the original trusts the sizes in the header.
            let expanded = if (size as usize) < HEADER {
                Err(Throw::Compress)
            } else {
                expand_buf(
                    core::slice::from_raw_parts(arc, size as usize),
                    (*cx.fs).data_heap,
                )
            };
            free(arc);
            (res, size) = expanded?;
        }
        if let Some(attr_out) = attr_out {
            *attr_out = attr;
        }
        if let Some(size_out) = size_out {
            *size_out = size;
        }
        Ok(res)
    }
}

/// The file of exactly this name, for the modern file service (AD7): unlike [`file_read`], no
/// name with or without `.Z`, no directory above and no expansion. Returns the allocation with
/// a zero behind it, or null when there is no such file, with its size and attributes. A file
/// over `max` bytes is not read: null with its size, so nothing is allocated for it.
pub unsafe fn file_read_exact(
    cx: &Ctx,
    filename: &[u8],
    max: i64,
) -> Result<(*mut u8, i64, i64), Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let absname = file_name_abs_vec(cx, filename, 0)?;
        let dirc = dir_context_new(cx, &absname, false, false, false)?;
        let (mut size, mut attr) = (0, 0);
        let res = with_dir(cx, dirc, |dirc, _, mask| {
            let dv = (*dirc).dv;
            if (*drv_chk(dv)?).fs_type as i64 == FSt_REDSEA {
                let dir = name2dir_clus(cx, dv, &cx.cur_dir())?;
                let mut de = de_zero();
                if red_sea_file_find(cx, dv, dir, mask, &mut de, FUF_JUST_FILES)? && de.size > max {
                    size = de.size;
                    return Ok(Ptr(null_mut()));
                }
            }
            let p = red_sea_file_read(cx, dv, &cx.cur_dir(), mask, &mut size, &mut attr)?;
            Ok(Ptr(p))
        })?;
        Ok((res.0, size, attr))
    }
}

/// Where a file lies on a RedSea drive: its first block, size and date, from its directory
/// entry. A reader by offset compares it between reads to see that the file was not replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub blk: i64,
    pub size: i64,
    pub date: i64,
}

/// Not in the original (X1): reads `buf.len()` bytes at `off` of the file `filename`, found as
/// `file_read_exact` finds it (exactly that name, a file), without reading the rest: RedSea
/// keeps a file in one run of blocks. Returns where the file lies, or None without such a file
/// on a RedSea drive. When `off + buf.len()` passes the size nothing is read; the caller
/// bounds the read by the run's size. Bytes are as stored, never expanded.
pub unsafe fn file_read_at(
    cx: &Ctx,
    filename: &[u8],
    off: u64,
    buf: &mut [u8],
) -> Result<Option<Run>, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let absname = file_name_abs_vec(cx, filename, 0)?;
        let dirc = dir_context_new(cx, &absname, false, false, false)?;
        with_dir(cx, dirc, |dirc, _, mask| {
            let dv = (*dirc).dv;
            if (*drv_chk(dv)?).fs_type as i64 != FSt_REDSEA {
                return Ok(None);
            }
            let dir = name2dir_clus(cx, dv, &cx.cur_dir())?;
            let mut de = de_zero();
            if !red_sea_file_find(cx, dv, dir, mask, &mut de, FUF_JUST_FILES)? {
                return Ok(None);
            }
            // An entry from the disk, which HolyC code can write.
            let blks = blk_cnt(de.size);
            if de.size < 0 || blks < 0 || blks > (*dv).size {
                return Err(Throw::Drv);
            }
            let end = off.checked_add(buf.len() as u64);
            if end.is_some_and(|e| e <= de.size as u64) {
                read_run(cx, dv, de.clus, off, buf)?;
            }
            Ok(Some(Run {
                blk: de.clus,
                size: de.size,
                date: de.datetime,
            }))
        })
    }
}

/// Not in the original (X1): reads `buf.len()` bytes at `off` of `run` on drive `drv_let`
/// without looking the file up again: the caller found the run with `file_read_at` and knows
/// that nothing wrote the drive since. `Throw::Drv` past the run's size.
pub unsafe fn run_read(
    cx: &Ctx,
    drv_let: u8,
    run: Run,
    off: u64,
    buf: &mut [u8],
) -> Result<(), Throw> {
    if run.size < 0
        || off
            .checked_add(buf.len() as u64)
            .is_none_or(|e| e > run.size as u64)
    {
        return Err(Throw::Drv);
    }
    // SAFETY: see the parent module; `ram_blks` bounds the blocks to the drive.
    unsafe { read_run(cx, let2drv(cx, drv_let)?, run.blk, off, buf) }
}

/// `buf.len()` bytes at `off` of the run of blocks from `blk`: whole blocks straight into
/// `buf`, a partial first or last block through one block on the stack.
unsafe fn read_run(
    cx: &Ctx,
    dv: *mut CDrv,
    blk: i64,
    off: u64,
    buf: &mut [u8],
) -> Result<(), Throw> {
    const B: usize = BLK_SIZE as usize;
    let mut done = 0;
    while done < buf.len() {
        let at = off + done as u64;
        // `blk` comes from the disk: `ram_blks` bounds the run, but the sum must not overflow.
        let b = blk.checked_add((at / B as u64) as i64).ok_or(Throw::Drv)?;
        let (skip, left) = (at as usize % B, buf.len() - done);
        // SAFETY: as for `blk_read`: each buffer has room for the blocks read into it.
        unsafe {
            if skip == 0 && left >= B {
                let n = left / B;
                blk_read(cx, dv, buf[done..].as_mut_ptr(), b, n as i64)?;
                done += n * B;
            } else {
                let mut one = [0u8; B];
                blk_read(cx, dv, one.as_mut_ptr(), b, 1)?;
                let n = (B - skip).min(left);
                buf[done..done + n].copy_from_slice(&one[skip..skip + n]);
                done += n;
            }
        }
    }
    Ok(())
}

/// `FileWrite` (DskFile.HC:79): writes a whole file, compressed when its name ends in
/// `.Z`, and makes the directories of its path. A date of 0 is now. Returns the first
/// block, -1 for an empty file, 0 on failure.
pub unsafe fn file_write(
    cx: &Ctx,
    filename: &[u8],
    fbuf: &[u8],
    cdt: i64,
    attr: i64,
) -> Result<i64, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let dirc = dir_context_new(cx, filename, false, true, false)?;
        with_dir(cx, dirc, |dirc, cur_dir, mask| {
            let attr = file_attr(mask, attr);
            let cdt = if cdt == 0 { (cx.now)() } else { cdt };
            if attr & RS_ATTR_COMPRESSED != 0 {
                red_sea_file_write(cx, (*dirc).dv, cur_dir, mask, &compress(fbuf), cdt, attr)
            } else {
                red_sea_file_write(cx, (*dirc).dv, cur_dir, mask, fbuf, cdt, attr)
            }
        })
    }
}

/// `Del` (DskCopy.HC:82): deletes the files that match a mask, and with `del_dir` the
/// entries of directories, not their content. Returns the number of files. The
/// `print_msg` argument is left out with the messages.
pub unsafe fn del(
    cx: &Ctx,
    files_find_mask: &[u8],
    make_mask: bool,
    del_dir: bool,
) -> Result<i64, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let dirc = dir_context_new(cx, files_find_mask, make_mask, false, false)?;
        with_dir(cx, dirc, |dirc, cur_dir, mask| {
            red_sea_files_del(cx, (*dirc).dv, cur_dir, mask, 0, del_dir)
        })
    }
}

/// Not in the original, whose `Move` copies and deletes (`Adam/ABlkDev/ADskA.HC:94`): gives
/// the file or directory `filename` the name `new_name` in its own directory, in place, so
/// its blocks and a directory's entries stay where they are and one directory block is
/// written (AD10). False when there is no such entry, or `new_name` is invalid or taken.
pub unsafe fn rename(cx: &Ctx, filename: &[u8], new_name: &[u8]) -> Result<bool, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let dirc = dir_context_new(cx, filename, false, false, false)?;
        with_dir(cx, dirc, |dirc, cur_dir, mask| {
            red_sea_rename(cx, (*dirc).dv, cur_dir, mask, new_name)
        })
    }
}

/// `CopySingleZ` (DskCopy.HC:1): copies a file by reading and writing it whole, so that
/// it is compressed or expanded as the new name asks.
unsafe fn copy_single_z(cx: &Ctx, f1: &[u8], f2: &[u8]) -> Result<bool, Throw> {
    // SAFETY: the buffer `file_read` returns holds `size` bytes.
    unsafe {
        let mut de = de_zero();
        if !file_find(cx, f1, &mut de, FUF_JUST_FILES)? {
            return Ok(false);
        }
        free(de.full_name);
        let (mut size, mut attr) = (0, 0);
        let file_buf = file_read(cx, f1, Some(&mut size), Some(&mut attr))?;
        if file_buf.is_null() {
            return Ok(false);
        }
        let c = file_write(
            cx,
            f2,
            core::slice::from_raw_parts(file_buf, size as usize),
            de.datetime,
            file_attr(f2, attr),
        );
        free(file_buf);
        Ok(c? != 0)
    }
}

/// `CopySingle` (DskCopy.HC:23): copies one file, block by block when both names ask for
/// the same form. False when the file is missing or the names are the same.
pub unsafe fn copy_single(cx: &Ctx, f1: &[u8], f2: &[u8]) -> Result<bool, Throw> {
    const COPY_BUF_BLKS: i64 = 0x80;
    // SAFETY: the buffer has room for the blocks of one round.
    unsafe {
        if file_name_abs_vec(cx, f1, 0)? == file_name_abs_vec(cx, f2, 0)? {
            return Ok(false); // onto itself
        }
        if file_attr(f1, 0) != file_attr(f2, 0) {
            return copy_single_z(cx, f1, f2);
        }
        let in_file = fopen(cx, f1, b"r", 0)?;
        if in_file.is_null() {
            return Ok(false);
        }
        let size = (*in_file).de.size;
        let mut cnt = blk_cnt(size);
        let out_file = match fopen(cx, f2, b"w", cnt) {
            Ok(out) => out,
            Err(e) => {
                fclose(cx, in_file)?;
                return Err(e);
            }
        };
        let mut buf = zeroed((COPY_BUF_BLKS << BLK_SIZE_BITS) as usize)?;
        while !out_file.is_null() && cnt > 0 {
            let n = cnt.min(COPY_BUF_BLKS);
            fblk_read(cx, in_file, buf.as_mut_ptr(), FFB_NEXT_BLK, n)?;
            fblk_write(cx, out_file, buf.as_ptr(), FFB_NEXT_BLK, n)?;
            cnt -= n;
        }
        if !out_file.is_null() {
            (*out_file).flags |= FF_USE_OLD_DATETIME;
            (*out_file).de.datetime = (*in_file).de.datetime;
            (*out_file).de.size = size;
            (*out_file).de.attr = file_attr(f2, (*in_file).de.attr as i64) as u16;
            fclose(cx, out_file)?;
        }
        fclose(cx, in_file)?;
        Ok(!out_file.is_null())
    }
}

/// `FOpen` (DskCFile.HC:9): opens a file for reading (`r`), writing a new file (`w`) or
/// writing an existing one (`w+`); null when it is missing. RedSea files are contiguous:
/// a new file gets `cnt` blocks here and cannot grow.
pub unsafe fn fopen(
    cx: &Ctx,
    filename: &[u8],
    flags: &[u8],
    cnt: i64,
) -> Result<*mut CFile, Throw> {
    // SAFETY: `f` is a fresh `CFile`; the drive is checked.
    unsafe {
        let full_name = file_name_abs_vec(cx, filename, 0)?;
        let dv = let2drv(cx, full_name.first().copied().unwrap_or(0))?;
        redsea_drv(dv)?;
        let f = cx.calloc(size_of::<CFile>())?.cast::<CFile>();
        let res = fopen_fill(cx, f, dv, &full_name, flags, cnt);
        if res != Ok(true) {
            free((*f).clus_buf);
            free(f.cast());
            return res.map(|_| null_mut());
        }
        Ok(f)
    }
}

/// The body of `FOpen`: false when the file cannot be opened.
unsafe fn fopen_fill(
    cx: &Ctx,
    f: *mut CFile,
    dv: *mut CDrv,
    full_name: &[u8],
    flags: &[u8],
    cnt: i64,
) -> Result<bool, Throw> {
    // SAFETY: `f` is a zeroed `CFile`.
    unsafe {
        (*f).clus = INVALID_CLUS;
        (*f).max_blk = if cnt > 0 { cnt - 1 } else { i64::MAX };
        (*f).file_clus_num = INVALID_CLUS;
        (*f).dv = dv;
        (*f).flags = FF_CONTIGUOUS;
        (*f).clus_buf = cx.calloc(((*dv).spc << BLK_SIZE_BITS) as usize)?;
        let write = flags.contains(&b'w');
        if write {
            (*f).flags |= FF_WRITE | FF_NEEDS_WRITE;
        }
        if !write || flags.contains(&b'+') {
            if file_find(cx, full_name, &raw mut (*f).de, FUF_JUST_FILES)? {
                (*f).max_blk = blk_cnt((*f).de.size) - 1;
                return Ok(true);
            }
            if !write {
                return Ok(false);
            }
        }
        let dirc = dir_context_new(cx, full_name, false, false, false)?;
        let opened = with_dir(cx, dirc, |dirc, cur_dir, mask| {
            // Not in the original, which copies a name of any length into the entry.
            let Some(name) = cfile_name(mask) else {
                return Ok(false);
            };
            redsea::prepare_file(cx, dv, cur_dir, mask, !flags.contains(&b'+'))?;
            (*f).de.name = name;
            (*f).flags |= FF_NEW_FILE;
            if cnt > 0 {
                // The whole file is allocated here.
                (*f).de.clus = clus_alloc(cx, dv, 0, cnt, true)?;
                (*f).de.size = cnt << BLK_SIZE_BITS;
                dir_new(cx, (*dirc).dv, cur_dir, &raw mut (*f).de, true)?;
                (*f).flags &= !FF_NEW_FILE;
            }
            Ok(true)
        })?;
        if opened {
            (*f).de.full_name = cx.str_new(full_name)?;
        }
        Ok(opened)
    }
}

/// `FClose` (DskCFile.HC:73): closes a file and writes its directory entry if it was
/// opened for writing.
pub unsafe fn fclose(cx: &Ctx, f: *mut CFile) -> Result<(), Throw> {
    if f.is_null() {
        return Ok(());
    }
    // SAFETY: `f` is a live `CFile` from `fopen`.
    unsafe {
        if (*f).flags & FF_NEEDS_WRITE != 0 {
            let dirc = dir_context_new(cx, crate::cstr((*f).de.full_name), false, false, false)?;
            if dirc.is_null() {
                return Err(Throw::File);
            }
            with_dir(cx, dirc, |dirc, cur_dir, _| {
                if (*f).flags & FF_USE_OLD_DATETIME == 0 {
                    (*f).de.datetime = (cx.now)();
                }
                dir_new(
                    cx,
                    (*dirc).dv,
                    cur_dir,
                    &raw mut (*f).de,
                    (*f).flags & FF_NEW_FILE != 0,
                )
            })?;
        }
        free((*f).clus_buf);
        free((*f).de.full_name);
        free(f.cast());
    }
    Ok(())
}

/// The first block on the drive of blocks `blk` to `blk+cnt` of a file, where `blk` can
/// be `FFB_NEXT_BLK`; `None` when the file does not hold them (DskCFile.HC:131-141).
/// Not in the original: for a file without blocks, which RedSea cannot grow, the result
/// is a block no drive has, where the original reads and writes from block 0 of the drive.
unsafe fn fblks(f: *mut CFile, blk: &mut i64, cnt: i64) -> Option<i64> {
    // SAFETY: `f` is null or a live `CFile`.
    unsafe {
        if f.is_null() || (*f).dv.is_null() {
            return None;
        }
        if *blk == FFB_NEXT_BLK {
            *blk = (*f).fblk_num;
        }
        if blk.checked_add(cnt.wrapping_sub(1))? > (*f).max_blk {
            return None;
        }
        let c = (*f).de.clus;
        if cnt <= 0 {
            return Some(0);
        }
        if *blk < 0 || (*f).flags & FF_CONTIGUOUS == 0 {
            return None;
        }
        // No block of a file is block 0 or below: `BlkRead` and `BlkWrite` refuse -1.
        Some(if c <= 0 {
            INVALID_CLUS
        } else {
            c.checked_add(*blk)?
        })
    }
}

/// `FBlkRead` (DskCFile.HC:129): reads blocks `blk` to `blk+cnt` of a file.
pub unsafe fn fblk_read(
    cx: &Ctx,
    f: *mut CFile,
    buf: *mut u8,
    mut blk: i64,
    cnt: i64,
) -> Result<bool, Throw> {
    // SAFETY: as for `blk_read`.
    unsafe {
        let Some(at) = fblks(f, &mut blk, cnt) else {
            return Ok(false);
        };
        if cnt > 0 {
            blk_read(cx, (*f).dv, buf, at, cnt)?;
            (*f).fblk_num = blk + cnt;
        }
    }
    Ok(true)
}

/// `FBlkWrite` (DskCFile.HC:181): writes blocks `blk` to `blk+cnt` of a file.
pub unsafe fn fblk_write(
    cx: &Ctx,
    f: *mut CFile,
    buf: *const u8,
    mut blk: i64,
    cnt: i64,
) -> Result<bool, Throw> {
    // SAFETY: as for `blk_write`.
    unsafe {
        let Some(at) = fblks(f, &mut blk, cnt) else {
            return Ok(false);
        };
        if (*f).flags & FF_WRITE == 0 {
            return Ok(false);
        }
        if cnt > 0 {
            blk_write(cx, (*f).dv, buf, at, cnt)?;
            (*f).fblk_num = blk + cnt;
        }
    }
    Ok(true)
}
