//! File names and paths: Kernel/BlkDev/DskStrA.HC. Safety: see the parent module.
use super::redsea::name_of;
use super::*;
use crate::str::{CHAR_BMP_FILENAME, mstr_util, str_first_rem, str_last_rem, str_occ, wild_match};

const FILEMASK_JIT: &[u8] = b"*.HC*;*.HH*";
const FILEMASK_AOT: &[u8] = b"*.HC*;*.HH*;*.PRJ*";
const FILEMASK_SRC: &[u8] = b"*.HC*;*.HH*;*.IN*;*.PRJ*";
const FILEMASK_DD: &[u8] = b"*.HC*;*.HH*;*.IN*;*.PRJ*;*.DD*";
const FILEMASK_TXT: &[u8] = b"*.HC*;*.HH*;*.IN*;*.PRJ*;*.DD*;*.TXT*";
const FILEMASK_GR: &[u8] = b"*.GR*";
/// What the path functions strip from a name before they use it.
const TRIM: i64 = SUF_REM_LEADING | SUF_REM_TRAILING | SUF_REM_CTRL_CHARS;

/// `FileExtDot` (DskStrA.HC:1): where the first dot is that neither a `/` nor a dot follows.
pub fn file_ext_dot(src: &[u8]) -> Option<usize> {
    (0..src.len()).find(|&i| src[i] == b'.' && !matches!(src.get(i + 1), Some(b'/' | b'.')))
}

/// `FileExtRem` (DskStrA.HC:10): cuts the extension off `src` and returns it without its dot.
pub fn file_ext_rem(src: &mut Vec<u8>) -> Vec<u8> {
    let Some(dot) = file_ext_dot(src) else {
        return Vec::new();
    };
    let ext = src[dot + 1..].to_vec();
    src.truncate(dot);
    ext
}

fn is_dot(filename: &[u8], ch: u8) -> bool {
    str_occ(filename, b'.' as i64) > 1 && filename.ends_with(&[b'.', ch])
}

/// `IsDotZ` (DskStrA.HC:22): does the name have two dots and end in `.Z`?
pub fn is_dot_z(filename: &[u8]) -> bool {
    is_dot(filename, b'Z')
}

/// `IsDotC` (DskStrA.HC:31): does the name have two dots and end in `.C`?
pub fn is_dot_c(filename: &[u8]) -> bool {
    is_dot(filename, b'C')
}

/// `FilesFindMatch` (DskStrA.HC:40): does a name meet a mask of `;`-separated wild cards?
/// A part that starts with `!` excludes. A part without a `/` is tried on the name
/// without its directory.
pub fn files_find_match(test_name: &[u8], files_find_mask: &[u8], fuf_flags: i64) -> bool {
    let mut mask1 = files_find_mask.to_vec();
    let last = test_name
        .iter()
        .rposition(|&c| c == b'/')
        .map(|i| &test_name[i + 1..]);
    let mut res = false;
    loop {
        let mask2 = str_first_rem(&mut mask1, b";");
        let name = match last {
            Some(last) if str_occ(&mask2, b'/' as i64) == 0 => last,
            _ => test_name,
        };
        match mask2.first() {
            None => return res,
            Some(b'!') => {
                if wild_match(name, &mask2[1..]) {
                    return false;
                }
            }
            Some(_) => {
                if wild_match(name, &mask2) {
                    for (flag, mask) in [
                        (FUF_JUST_TXT, FILEMASK_TXT),
                        (FUF_JUST_DD, FILEMASK_DD),
                        (FUF_JUST_SRC, FILEMASK_SRC),
                        (FUF_JUST_AOT, FILEMASK_AOT),
                        (FUF_JUST_JIT, FILEMASK_JIT),
                        (FUF_JUST_GR, FILEMASK_GR),
                    ] {
                        if fuf_flags & flag != 0 && !files_find_match(test_name, mask, 0) {
                            return false;
                        }
                    }
                    res = true;
                }
            }
        }
    }
}

/// `DirNameAbs` (DskStrA.HC:110) into a vector.
pub(super) unsafe fn dir_name_abs_vec(cx: &Ctx, dirname: &[u8]) -> Result<Vec<u8>, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let cur_dir = cx.cur_dir();
        if cur_dir.is_empty() {
            return Ok(dirname.to_vec());
        }
        let trimmed = mstr_util(dirname, TRIM, 0.0);
        let mut dirname = &trimmed[..];
        let home = cx.home_dir();
        let home_let = home.first().copied().unwrap_or(0);
        let mut drv = drv2let(cx, null_mut())?;
        let mut buf3 = cur_dir;
        if dirname.len() > 1 && dirname[1] == b':' {
            drv = match dirname[0] {
                b':' => (*cx.blkdev).boot_drv_let,
                b'~' => home_let,
                l => l,
            };
            dirname = &dirname[2..];
            buf3 = b"/".to_vec();
        }
        if dirname.first() == Some(&b'/') {
            buf3 = b"/".to_vec();
            dirname = &dirname[1..];
        }
        let mut buf2 = dirname.to_vec();
        while !buf2.is_empty() {
            let buf4 = str_first_rem(&mut buf2, b"/");
            match &buf4[..] {
                b"" => buf3 = b"/".to_vec(),
                b".." => {
                    str_last_rem(&mut buf3, b"/");
                    if buf3.is_empty() {
                        buf3.push(b'/');
                    }
                }
                b"~" => {
                    buf3 = home.get(2..).unwrap_or(&[]).to_vec();
                    drv = home_let;
                }
                b"." => {}
                _ => {
                    if buf3 != b"/" {
                        buf3.push(b'/');
                    }
                    buf3.extend_from_slice(&buf4);
                }
            }
        }
        Ok([&[drv, b':'], &buf3[..]].concat())
    }
}

/// `DirNameAbs` (DskStrA.HC:110): the directory with its drive letter, from the root,
/// without `.`, `..` and `~`.
pub unsafe fn dir_name_abs(cx: &Ctx, dirname: &[u8]) -> Result<*mut u8, Throw> {
    // SAFETY: see the parent module.
    unsafe { cx.str_new(&dir_name_abs_vec(cx, dirname)?) }
}

/// `FileNameAbs` (DskStrA.HC:171) into a vector.
pub(super) unsafe fn file_name_abs_vec(
    cx: &Ctx,
    filename: &[u8],
    fuf_flags: i64,
) -> Result<Vec<u8>, Throw> {
    let filename = mstr_util(filename, TRIM, 0.0);
    let drv = if filename.len() > 1 && filename[1] == b':' {
        2
    } else {
        0
    };
    let mut buf = filename.clone();
    let mut dir = buf.split_off(drv);
    let buf_file = str_last_rem(&mut dir, b"/");
    if filename.get(drv) == Some(&b'/') && dir.is_empty() {
        dir.push(b'/');
    }
    buf.extend_from_slice(&dir);
    // SAFETY: see the parent module; `full_name` is the string `file_find` allocated.
    unsafe {
        let mut res = dir_name_abs_vec(cx, &buf)?;
        if res.last() != Some(&b'/') {
            res.push(b'/');
        }
        res.extend_from_slice(&buf_file);
        let mut de = redsea::de_zero();
        if fuf_flags != 0 && file_find(cx, &res, &mut de, fuf_flags | FUF_JUST_FILES)? {
            res = crate::cstr(de.full_name).to_vec();
            free(de.full_name);
        }
        Ok(res)
    }
}

/// `FileNameAbs` (DskStrA.HC:171): the name with drive and directory. With
/// `FUF_Z_OR_NOT_Z` or `FUF_SCAN_PARENTS`, the name of the file that `FileFind` finds.
pub unsafe fn file_name_abs(cx: &Ctx, filename: &[u8], fuf_flags: i64) -> Result<*mut u8, Throw> {
    // SAFETY: see the parent module.
    unsafe { cx.str_new(&file_name_abs_vec(cx, filename, fuf_flags)?) }
}

/// `ExtChg` (DskStrA.HC:204): the name with its extension replaced.
pub unsafe fn ext_chg(cx: &Ctx, filename: &[u8], extension: &[u8]) -> Result<*mut u8, Throw> {
    let mut res = filename.to_vec();
    file_ext_rem(&mut res);
    // SAFETY: see the parent module.
    unsafe { cx.str_new(&[&res[..], b".", extension].concat()) }
}

/// `ExtDft` (DskStrA.HC:213): the name, with the extension if it has none.
pub unsafe fn ext_dft(cx: &Ctx, filename: &[u8], extension: &[u8]) -> Result<*mut u8, Throw> {
    let mut res = filename.to_vec();
    if file_ext_dot(filename).is_none() {
        res.push(b'.');
        res.extend_from_slice(extension);
    }
    // SAFETY: see the parent module.
    unsafe { cx.str_new(&res) }
}

/// `Cd2DirEntry` (DskStrA.HC:222): the node of a `FilesFind` tree whose `full_name` is
/// `abs_name`.
pub unsafe fn cd2dir_entry(mut tmpde: *mut CDirEntry, abs_name: &[u8]) -> *mut CDirEntry {
    // SAFETY: the tree's nodes and their names are live.
    unsafe {
        while !tmpde.is_null() {
            let full = crate::cstr((*tmpde).full_name);
            let after = abs_name.get(full.len()).copied().unwrap_or(0);
            if !abs_name.starts_with(full)
                || !full.is_empty() && !full.ends_with(b"/") && after != 0 && after != b'/'
            {
                tmpde = (*tmpde).next;
            } else if abs_name.len() == full.len() {
                break;
            } else {
                tmpde = (*tmpde).sub;
            }
        }
    }
    tmpde
}

/// `FileAttr` (DskStrA.HC:238): the attributes a name implies: `.Z` is compressed, `.C`
/// contiguous.
pub fn file_attr(name: &[u8], mut attr: i64) -> i64 {
    if is_dot_z(name) {
        attr |= RS_ATTR_COMPRESSED;
    } else {
        attr &= !RS_ATTR_COMPRESSED;
    }
    if is_dot_c(name) {
        attr |= RS_ATTR_CONTIGUOUS;
    }
    attr
}

/// `FileNameChk` (DskStrA.HC:249): can this be a file name?
pub fn file_name_chk(filename: &[u8]) -> bool {
    match filename {
        b"" => false,
        b"." | b".." => true,
        _ => {
            (filename.len() as i64) < CDIR_FILENAME_LEN
                && filename
                    .iter()
                    .all(|&c| CHAR_BMP_FILENAME[(c >> 5) as usize] >> (c & 31) & 1 != 0)
        }
    }
}

/// `ToggleZorNotZ` (DskStrA.HC:265) into a vector.
pub(super) fn toggle_z_vec(name: &[u8]) -> Vec<u8> {
    if is_dot_z(name) {
        name[..name.len() - 2].to_vec()
    } else {
        [name, b".Z"].concat()
    }
}

/// `ToggleZorNotZ` (DskStrA.HC:265): the name without its `.Z`, or with one added.
pub unsafe fn toggle_z_or_not_z(cx: &Ctx, name: &[u8]) -> Result<*mut u8, Throw> {
    // SAFETY: see the parent module.
    unsafe { cx.str_new(&toggle_z_vec(name)) }
}

/// `DirCur` (DskStrA.HC:282): a task's current directory with its drive letter, allocated
/// from `hc`; null when the task has none.
pub unsafe fn dir_cur(task: *mut CTask, hc: *mut CHeapCtrl) -> Result<*mut u8, Throw> {
    // SAFETY: `task` is a live task; its `cur_dir` is null or a string.
    unsafe {
        if (*task).cur_dir.is_null() {
            return Ok(null_mut());
        }
        let drv = (*drv_chk((*task).cur_dv)?).drv_let;
        let st = str_new(&[&[drv, b':'], crate::cstr((*task).cur_dir)].concat(), hc);
        if st.is_null() {
            Err(Throw::OutMem)
        } else {
            Ok(st)
        }
    }
}

/// `DirFile` (DskStrA.HC:295): strips the file from `dirname`, then looks in that
/// directory and the ones above it for `name` with the extension, or for a file named
/// like the directory. Returns the first that exists, else the lowest candidate, which is
/// null when the path has no directory that exists.
pub unsafe fn dir_file(
    cx: &Ctx,
    dirname: &[u8],
    name: Option<&[u8]>,
    extension: &[u8],
) -> Result<*mut u8, Throw> {
    // SAFETY: see the parent module.
    unsafe {
        let mut st = dir_name_abs_vec(cx, dirname)?;
        let dot: &[u8] = if extension.is_empty() || extension[0] == b'.' {
            b""
        } else {
            b"."
        };
        let has = |st: &[u8]| str_occ(st, b'/' as i64) != 0;
        while has(&st) && !is_dir(cx, &st)? {
            str_last_rem(&mut st, b"/");
        }
        let mut dft: Option<Vec<u8>> = None;
        while has(&st) {
            let mut st2 = st.clone();
            let st3 = str_last_rem(&mut st2, b"/");
            let res = match name {
                Some(name) => [&st[..], b"/", name, dot, extension].concat(),
                None if !extension.is_empty() => [&st[..], b"/", &st3, dot, extension].concat(),
                None => st,
            };
            if extension.is_empty() && name.is_none_or(|n| n.is_empty())
                || file_find(cx, &res, null_mut(), 0)?
            {
                return cx.str_new(&res);
            }
            dft.get_or_insert(res);
            st = st2;
        }
        dft.map_or(Ok(null_mut()), |dft| cx.str_new(&dft))
    }
}

/// The name in a `CDirEntry`.
pub(super) unsafe fn de_name<'a>(de: *const CDirEntry) -> &'a [u8] {
    // SAFETY: `de` is a live `CDirEntry`; its name field has alignment 1.
    name_of(unsafe { &(*de).name })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::tests::heap;
    use alloc::format;
    use alloc::string::{String, ToString};

    /// `tests/ref/Dsk.txt` is what `tools/scripts/probes/DskRef.HC` printed on the
    /// reference machine, with drive `C` as boot drive and `/Kernel/BlkDev` as directory.
    #[test]
    fn reference() {
        let (_ram, _bp, hc) = heap(4000);
        // SAFETY: zero is a value for each structure; the fields the path functions
        // read are set below.
        let (mut task, mut glbls, mut dv): (CTask, CBlkDevGlbls, CDrv) =
            unsafe { core::mem::zeroed() };
        dv.dv_signature = DRV_SIGNATURE_VAL as u32;
        dv.drv_let = b'C';
        task.data_heap = hc;
        task.cur_dv = &mut dv;
        task.cur_dir = c"/Kernel/BlkDev".as_ptr() as *mut u8;
        glbls.boot_drv_let = b'C';
        glbls.home_dir = c"C:/Home".as_ptr() as *mut u8;
        let mut bounds = [super::Bound::NONE; DRVS_NUM as usize];
        let cx = Ctx {
            fs: &mut task,
            adam: null_mut(),
            blkdev: &mut glbls,
            now: || 0,
            bounds: &mut bounds,
            hw: None,
        };
        let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        // SAFETY: the string is a live allocation of the heap.
        let heap_str = |p: Result<*mut u8, Throw>| unsafe {
            let p = p.unwrap();
            let s = format!("[{}]", text(crate::cstr(p)));
            free(p);
            s
        };
        let mut lines = 0;
        for line in include_str!("../../tests/ref/Dsk.txt").lines() {
            lines += 1;
            let Some((call, want)) = line.split_once(")=") else {
                assert!(line == "boot=[C]" || line == "home=[C:/Home]", "{line}");
                continue;
            };
            let (name, args) = call.split_once('(').unwrap();
            let args: Vec<&str> = if args.starts_with('[') {
                args.split("],")
                    .map(|a| a.trim_matches(['[', ']']))
                    .collect()
            } else {
                alloc::vec![args]
            };
            let a = args[0].as_bytes();
            let hex = |i: usize| i64::from_str_radix(args[i], 16).unwrap();
            let letter = if a == b"0" {
                0
            } else {
                a.first().copied().unwrap_or(0)
            };
            // SAFETY: the context is set up for functions that do not read a disk.
            let got = unsafe {
                match name {
                    "FileExtDot" => file_ext_dot(a).map_or(-1, |i| i as i64).to_string(),
                    "FileExtRem" => {
                        let mut rest = a.to_vec();
                        let ext = file_ext_rem(&mut rest);
                        format!("[{}],[{}]", text(&rest), text(&ext))
                    }
                    "IsDotZ" => (is_dot_z(a) as i64).to_string(),
                    "IsDotC" => (is_dot_c(a) as i64).to_string(),
                    "FileAttr" => format!("{:X}", file_attr(a, hex(1))),
                    "FileNameChk" => (file_name_chk(a) as i64).to_string(),
                    "ExtChg" => heap_str(ext_chg(&cx, a, args[1].as_bytes())),
                    "ExtDft" => heap_str(ext_dft(&cx, a, args[1].as_bytes())),
                    "ToggleZorNotZ" => heap_str(toggle_z_or_not_z(&cx, a)),
                    "FilesFindMatch" => {
                        (files_find_match(a, args[1].as_bytes(), hex(2)) as i64).to_string()
                    }
                    "DirNameAbs" => heap_str(dir_name_abs(&cx, a)),
                    "FileNameAbs" => heap_str(file_name_abs(&cx, a, 0)),
                    "DirCur" => heap_str(dir_cur(cx.fs, hc)),
                    "Let2BlkDevType" => format!(
                        "{},{:02X}",
                        let2blk_dev_type(&cx, letter).unwrap(),
                        drv_text_attr_get(&cx, letter).unwrap()
                    ),
                    "Let2Let" => (let2let(&cx, letter).unwrap() as char).to_string(),
                    "DrvTextAttrGet" => format!("{:02X}", drv_text_attr_get(&cx, letter).unwrap()),
                    _ => panic!("{line}"),
                }
            };
            assert_eq!(got, want, "{call}");
        }
        assert_eq!(lines, 585);
    }
}
