//! Drives, directories and files for HolyC code (Kernel/BlkDev, Kernel/Compress.HC), on
//! `klib::dsk` and the RAM disk. Where the original throws, so do these.
use super::strs::{new_vec, print_err, put, puts};
use super::{heap, s};
use crate::ramdisk::{cx, throw};
use crate::{cpu, mem, task};
use core::ptr::null_mut;
use klib::dsk::{self, Throw};
use klib::hc::*;
use klib::que::{bt, lbtr, lbts};
use x86_64::instructions::interrupts::without_interrupts;

pub use crate::ramdisk::BLKDEV as blkdev;

/// The result, or the exception of the original.
fn t<T>(r: Result<T, Throw>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => throw(e),
    }
}

/// As `t`, but a function called with `except` FALSE gives `none` instead of throwing.
fn te<T>(r: Result<T, Throw>, except: bool, none: T) -> T {
    match r {
        Err(_) if !except => none,
        r => t(r),
    }
}

/// Runs a disk function with interrupts off: it uses heaps and the drive's structures.
/// What it wrote to a journaled drive is committed before the lock is released (AD8).
/// Like the original's `DrvUnlock`, which ends in `BlkDevUnlock`'s `Yield`
/// (`BlkDev/DskBlkDev.HC:25`), it lets the core's other tasks run afterwards: a task that
/// only reads files and compiles, as LoadTest's on core 1, would keep its core otherwise.
fn d<T: Copy>(f: impl FnOnce(&dsk::Ctx) -> Result<T, Throw>) -> T {
    let r = locked(|| {
        let r = f(&cx());
        let c = crate::journal::commit();
        r.and_then(|v| c.map(|()| v))
    });
    mem::heaplog_deliver();
    task::yield_now();
    t(r)
}

static DSK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// One disk operation at a time on all cores, with interrupts off. The original's file
/// code takes `DrvLock` (`BlkDev/DskDrv.HC:1`) around its work; the port's disk code in
/// `klib::dsk` takes none, so this lock stands for it. `f` runs no HolyC code.
pub fn locked<T>(f: impl FnOnce() -> T) -> T {
    use core::sync::atomic::Ordering;
    without_interrupts(|| {
        while DSK.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let r = f();
        DSK.store(false, Ordering::Release);
        r
    })
}

/// A name argument: `None` for NULL.
fn opt<'a>(p: *mut u8) -> Option<&'a [u8]> {
    (!p.is_null()).then(|| s(p))
}

// SAFETY of the blocks below: HolyC code passes drives, devices, directory entries and
// files that these functions made, and buffers of the sizes it names.

// Devices, drives, clusters

pub fn BlkRead(dv: *mut CDrv, buf: *mut u8, blk: i64, cnt: i64) -> bool {
    d(|c| unsafe { dsk::blk_read(c, dv, buf, blk, cnt) })
}

pub fn BlkWrite(dv: *mut CDrv, buf: *mut u8, blk: i64, cnt: i64) -> bool {
    d(|c| unsafe { dsk::blk_write(c, dv, buf, blk, cnt) })
}

pub fn BlkDevDel(bd: *mut CBlkDev) {
    let r = mem::logged(|| unsafe { dsk::blk_dev_del(&cx(), bd) });
    // Even after a failure: `blk_dev_del` deletes the drives and bounds before it can fail.
    // The journal first: it commits what `blk_dev_del` wrote (its `fclose`). Its I/O goes to
    // the drivers, which still own `bd`; `blk_dev_del` zeroed the structure, not the device.
    locked(|| crate::journal::forget(bd));
    crate::nvme::forget(bd);
    crate::ahci::forget(bd);
    t(r);
}

pub fn BlkDevNextFreeSlot(first_drv_let: u8, r#type: i64) -> *mut CBlkDev {
    d(|c| unsafe { dsk::blk_dev_next_free_slot(c, first_drv_let, r#type) })
}

pub fn BlkDevChk(bd: *mut CBlkDev, except: bool) -> *mut CBlkDev {
    te(unsafe { dsk::blk_dev_chk(bd) }, except, null_mut())
}

pub fn DrvChk(dv: *mut CDrv, except: bool) -> *mut CDrv {
    te(unsafe { dsk::drv_chk(dv) }, except, null_mut())
}

pub fn Let2BlkDev(drv_let: u8, except: bool) -> *mut CBlkDev {
    te(
        unsafe { dsk::let2blk_dev(&cx(), drv_let) },
        except,
        null_mut(),
    )
}

pub fn Let2Drv(drv_let: u8, except: bool) -> *mut CDrv {
    te(unsafe { dsk::let2drv(&cx(), drv_let) }, except, null_mut())
}

pub fn Let2Let(drv_let: u8) -> u8 {
    t(unsafe { dsk::let2let(&cx(), drv_let) })
}

pub fn Let2BlkDevType(drv_let: u8) -> i64 {
    unsafe { dsk::let2blk_dev_type(&cx(), drv_let) }.unwrap_or(BDT_NULL)
}

pub fn Drv2Let(dv: *mut CDrv) -> u8 {
    t(unsafe { dsk::drv2let(&cx(), dv) })
}

pub fn Drv(drv_let: u8) -> bool {
    d(|c| unsafe { dsk::drv(c, drv_let) })
}

pub fn DrvIsWritable(drv_let: u8, except: bool) -> bool {
    let r = unsafe { dsk::drv_is_writable(&cx(), drv_let) };
    te(r.map(|bd| !bd.is_null()), except, false)
}

pub fn DrvMakeFreeSlot(drv_let: u8) -> *mut CDrv {
    d(|c| unsafe { dsk::drv_make_free_slot(c, drv_let) })
}

pub fn DrvNextFreeLet(first_drv_let: u8) -> u8 {
    t(unsafe { dsk::drv_next_free_let(&cx(), first_drv_let) })
}

pub fn DrvTextAttrGet(drv_let: u8) -> u8 {
    t(unsafe { dsk::drv_text_attr_get(&cx(), drv_let) })
}

pub fn DskChg(drv_let: u8) {
    d(|c| unsafe { dsk::dsk_chg(c, drv_let) })
}

/// `BlkDevLock` (DskBlkDev.HC:1): waits until this task owns the device.
pub fn BlkDevLock(bd: *mut CBlkDev) -> bool {
    BlkDevChk(bd, true);
    unsafe {
        if bt(&raw const (*bd).locked_flags, BDlf_LOCKED) && (*bd).owning_task == cpu::fs() {
            return false;
        }
        while lbts(&raw mut (*bd).locked_flags, BDlf_LOCKED) {
            task::yield_now();
        }
        (*bd).owning_task = cpu::fs();
    }
    true
}

pub fn BlkDevUnlock(bd: *mut CBlkDev, rst: bool) -> bool {
    BlkDevChk(bd, true);
    unsafe {
        if !bt(&raw const (*bd).locked_flags, BDlf_LOCKED) || (*bd).owning_task != cpu::fs() {
            return false;
        }
        if rst {
            (*bd).flags &= !(BDF_INITIALIZED | BDF_INIT_IN_PROGRESS) as u32;
        }
        (*bd).owning_task = null_mut();
        lbtr(&raw mut (*bd).locked_flags, BDlf_LOCKED);
    }
    task::yield_now(); // prevent deadlock
    true
}

/// `DrvLock` (DskDrv.HC:1).
pub fn DrvLock(dv: *mut CDrv) -> bool {
    DrvChk(dv, true);
    unsafe {
        BlkDevLock((*dv).bd);
        if bt(&raw const (*dv).locked_flags, DVlf_LOCKED) && (*dv).owning_task == cpu::fs() {
            return false;
        }
        while lbts(&raw mut (*dv).locked_flags, DVlf_LOCKED) {
            task::yield_now();
        }
        (*dv).owning_task = cpu::fs();
    }
    true
}

pub fn DrvUnlock(dv: *mut CDrv, rst: bool) -> bool {
    DrvChk(dv, true);
    unsafe {
        if !bt(&raw const (*dv).locked_flags, DVlf_LOCKED) || (*dv).owning_task != cpu::fs() {
            return false;
        }
        BlkDevUnlock((*dv).bd, rst);
        (*dv).owning_task = null_mut();
        lbtr(&raw mut (*dv).locked_flags, DVlf_LOCKED);
    }
    task::yield_now();
    true
}

pub fn Clus2Blk(dv: *mut CDrv, c: i64) -> i64 {
    t(unsafe { dsk::clus2blk(dv, c) })
}

pub fn ClusNumNext(dv: *mut CDrv, c: i64, cnt: i64) -> i64 {
    t(unsafe { dsk::clus_num_next(dv, c, cnt) })
}

pub fn ClusRead(dv: *mut CDrv, buf: *mut u8, c: i64, cnt: i64) -> i64 {
    d(|x| unsafe { dsk::clus_read(x, dv, buf, c, cnt) })
}

pub fn ClusWrite(dv: *mut CDrv, buf: *mut u8, c: i64, cnt: i64) -> i64 {
    d(|x| unsafe { dsk::clus_write(x, dv, buf, c, cnt) })
}

pub fn ClusBlkRead(dv: *mut CDrv, buf: *mut u8, c: i64, blks: i64) -> i64 {
    d(|x| unsafe { dsk::clus_blk_read(x, dv, buf, c, blks) })
}

pub fn ClusBlkWrite(dv: *mut CDrv, buf: *mut u8, c: i64, blks: i64) -> i64 {
    d(|x| unsafe { dsk::clus_blk_write(x, dv, buf, c, blks) })
}

pub fn ClusAlloc(dv: *mut CDrv, c: i64, cnt: i64, contiguous: bool) -> i64 {
    d(|x| unsafe { dsk::clus_alloc(x, dv, c, cnt, contiguous) })
}

pub fn RedSeaFreeClus(dv: *mut CDrv, c: i64, cnt: i64) {
    d(|x| unsafe { dsk::red_sea_free_clus(x, dv, c, cnt) })
}

// ATA (DskATAId.HC:123-195)

/// `ATARep` with the original's prompt, which takes one key, then a report of what this
/// kernel supports instead of the probe it does not port (decision I42). It returns the
/// probe's hits, so 0; `just_ide` only narrows that probe.
pub fn ATARep(pmt: bool, _just_ide: bool, _head: *mut *mut CATARep) -> i64 {
    if !_head.is_null() {
        // SAFETY: HolyC passes NULL or the address of its list head, perhaps unaligned.
        unsafe { _head.write_unaligned(null_mut()) };
    }
    if pmt {
        puts(
            b"\nWe're going to probe hardware.\n$RED$Exit all other applications.$FG$\n\
              Press '$PURPLE$p$FG$' to probe or '$PURPLE$s$FG$' to skip.\n",
        );
        if matches!(
            u8::try_from(super::GetChar(null_mut(), false, false)),
            Ok(b'S' | b's')
        ) {
            return 0;
        }
    }
    // SAFETY: the registry is the RAM disk's, set up before any HolyC code runs.
    let cnt = unsafe { dsk::ata_blk_dev_cnt(&cx()) };
    let fmt = c"\nATA/ATAPI probing is not supported by this kernel: no ports were probed.\n\
                Registered ATA/ATAPI block devices: %d\n\n";
    super::Print(fmt.as_ptr() as *mut u8, 1, &cnt);
    0
}

// Names (DskStrA.HC, DskStrB.HC)

pub fn FileExtDot(src: *mut u8) -> *mut u8 {
    dsk::file_ext_dot(s(src)).map_or(null_mut(), |i| src.wrapping_add(i))
}

pub fn FileExtRem(src: *mut u8, dst: *mut u8) -> *mut u8 {
    let mut v = s(src).to_vec();
    let ext = dsk::file_ext_rem(&mut v);
    put(src, &v);
    drop(v);
    if dst.is_null() {
        return new_vec(ext);
    }
    put(dst, &ext);
    dst
}

pub fn IsDotZ(filename: *mut u8) -> bool {
    dsk::is_dot_z(s(filename))
}

pub fn IsDotC(filename: *mut u8) -> bool {
    dsk::is_dot_c(s(filename))
}

pub fn FilesFindMatch(test_name: *mut u8, files_find_mask: *mut u8, fuf_flags: i64) -> bool {
    dsk::files_find_match(s(test_name), s(files_find_mask), fuf_flags)
}

pub fn FileAttr(name: *mut u8, attr: i64) -> i64 {
    dsk::file_attr(s(name), attr)
}

pub fn FileNameChk(filename: *mut u8) -> bool {
    dsk::file_name_chk(s(filename))
}

pub fn DirNameAbs(dirname: *mut u8) -> *mut u8 {
    d(|c| unsafe { dsk::dir_name_abs(c, s(dirname)) })
}

pub fn FileNameAbs(filename: *mut u8, fuf_flags: i64) -> *mut u8 {
    d(|c| unsafe { dsk::file_name_abs(c, s(filename), fuf_flags) })
}

pub fn ExtChg(filename: *mut u8, extension: *mut u8) -> *mut u8 {
    d(|c| unsafe { dsk::ext_chg(c, s(filename), s(extension)) })
}

pub fn ExtDft(filename: *mut u8, extension: *mut u8) -> *mut u8 {
    d(|c| unsafe { dsk::ext_dft(c, s(filename), s(extension)) })
}

pub fn ToggleZorNotZ(name: *mut u8) -> *mut u8 {
    d(|c| unsafe { dsk::toggle_z_or_not_z(c, s(name)) })
}

pub fn Cd2DirEntry(tmpde: *mut CDirEntry, abs_name: *mut u8) -> *mut CDirEntry {
    unsafe { dsk::cd2dir_entry(tmpde, s(abs_name)) }
}

pub fn DirCur(task: *mut CTask, mem_task: *mut CTask) -> *mut u8 {
    let task = if task.is_null() { cpu::fs() } else { task };
    let hc = heap(mem_task);
    t(mem::logged(|| unsafe { dsk::dir_cur(task, hc) }))
}

pub fn DirFile(dirname: *mut u8, name: *mut u8, extension: *mut u8) -> *mut u8 {
    d(|c| unsafe { dsk::dir_file(c, s(dirname), opt(name), s(extension)) })
}

// Directories and files

pub fn DirNew(dv: *mut CDrv, cur_dir: *mut u8, tmpde: *mut CDirEntry, free_old: bool) -> bool {
    d(|c| unsafe { dsk::dir_new(c, dv, s(cur_dir), tmpde, free_old) })
}

pub fn DirEntryDel(tmpde: *mut CDirEntry) {
    mem::logged(|| unsafe { dsk::dir_entry_del(tmpde) })
}

pub fn DirTreeDel(tmpde: *mut CDirEntry) {
    mem::logged(|| unsafe { dsk::dir_tree_del(tmpde) })
}

pub fn Cd(dirname: *mut u8, make_dirs: bool) -> bool {
    d(|c| unsafe { dsk::cd(c, opt(dirname), make_dirs) })
}

pub fn IsDir(dir_name: *mut u8) -> bool {
    d(|c| unsafe { dsk::is_dir(c, s(dir_name)) })
}

pub fn DirMk(filename: *mut u8, entry_cnt: i64) -> bool {
    d(|c| unsafe { dsk::dir_mk(c, s(filename), entry_cnt) })
}

pub fn DirContextNew(
    mask: *mut u8,
    make_mask: bool,
    make_dirs: bool,
    no_mask: bool,
) -> *mut CDirContext {
    d(|c| unsafe { dsk::dir_context_new(c, s(mask), make_mask, make_dirs, no_mask) })
}

pub fn DirContextDel(dirc: *mut CDirContext, restore: bool) {
    d(|c| unsafe { dsk::dir_context_del(c, dirc, restore) })
}

pub fn FilesFind(files_find_mask: *mut u8, fuf_flags: i64) -> *mut CDirEntry {
    d(|c| unsafe { dsk::files_find(c, s(files_find_mask), fuf_flags) })
}

/// The RAM disk holds the ISO's `.Z` files expanded, without `.Z` (decision I22), so a
/// name that misses is also tried in its other form, the name the file has on the ISO
/// (`ACTask.HC:135` looks for `StandBy.DD.Z`).
pub fn FileFind(filename: *mut u8, _de: *mut CDirEntry, fuf_flags: i64) -> bool {
    d(|c| unsafe {
        Ok(dsk::file_find(c, s(filename), _de, fuf_flags)?
            || dsk::file_find(c, s(filename), _de, fuf_flags | FUF_Z_OR_NOT_Z)?)
    })
}

/// A missing file gives NULL and the message of the original (DskFile.HC:62).
pub fn FileRead(filename: *mut u8, _size: *mut i64, _attr: *mut i64) -> *mut u8 {
    let (mut size, mut attr) = (0, 0);
    let res = d(|c| unsafe { dsk::file_read(c, s(filename), Some(&mut size), Some(&mut attr)) });
    if res.is_null() {
        print_err(b"File not found: \"", s(filename), b"\".\n");
    }
    unsafe {
        if !_size.is_null() {
            _size.write_unaligned(size);
        }
        if !_attr.is_null() {
            _attr.write_unaligned(attr);
        }
    }
    res
}

pub fn FileWrite(filename: *mut u8, fbuf: *mut u8, size: i64, cdt: i64, attr: i64) -> i64 {
    let buf = unsafe { core::slice::from_raw_parts(fbuf, size.max(0) as usize) };
    d(|c| unsafe { dsk::file_write(c, s(filename), buf, cdt, attr) })
}

pub fn Del(files_find_mask: *mut u8, make_mask: bool, del_dir: bool, _print_msg: bool) -> i64 {
    d(|c| unsafe { dsk::del(c, s(files_find_mask), make_mask, del_dir) })
}

pub fn CopySingle(f1: *mut u8, f2: *mut u8) -> bool {
    d(|c| unsafe { dsk::copy_single(c, s(f1), s(f2)) })
}

pub fn FOpen(filename: *mut u8, flags: *mut u8, cnt: i64) -> *mut CFile {
    d(|c| unsafe { dsk::fopen(c, s(filename), s(flags), cnt) })
}

pub fn FClose(f: *mut CFile) {
    d(|c| unsafe { dsk::fclose(c, f) })
}

pub fn FBlkRead(f: *mut CFile, buf: *mut u8, blk: i64, cnt: i64) -> bool {
    d(|c| unsafe { dsk::fblk_read(c, f, buf, blk, cnt) })
}

pub fn FBlkWrite(f: *mut CFile, buf: *mut u8, blk: i64, cnt: i64) -> bool {
    d(|c| unsafe { dsk::fblk_write(c, f, buf, blk, cnt) })
}

// Compression (Compress.HC)

pub fn CompressBuf(src: *mut u8, size: i64, mem_task: *mut CTask) -> *mut CArcCompress {
    let hc = heap(mem_task);
    let buf = unsafe { core::slice::from_raw_parts(src, size.max(0) as usize) };
    let r = mem::logged(|| unsafe { klib::compress::compress_buf(buf, hc) });
    t(r).cast()
}

pub fn ExpandBuf(arc: *mut CArcCompress, mem_task: *mut CTask) -> *mut u8 {
    let hc = heap(mem_task);
    // The buffer is as long as its header says; the block that holds it bounds that.
    let len = unsafe { (*arc).compressed_size }.clamp(0, mem::msize(arc.cast()).max(0));
    let buf = unsafe { core::slice::from_raw_parts(arc.cast::<u8>(), len as usize) };
    let r = mem::logged(|| unsafe { klib::compress::expand_buf(buf, hc) });
    t(r).0
}

/// `DirCur` of the running task for the prompt, empty without a drive.
pub(super) fn prompt_dir() -> alloc::vec::Vec<u8> {
    // SAFETY: `Fs` is the running task; its heap takes the string, which is freed here.
    unsafe {
        let fs = cpu::fs();
        if (*fs).cur_dv.is_null() {
            return alloc::vec::Vec::new();
        }
        match without_interrupts(|| dsk::dir_cur(fs, (*fs).data_heap)) {
            Ok(p) if !p.is_null() => {
                let v = s(p).to_vec();
                mem::free(p);
                v
            }
            _ => alloc::vec::Vec::new(),
        }
    }
}

// The AD17 SDK volume (docs/AD17-SDK.md): not in the original.

/// Checks every file the manifest of the SDK drive `drv_let` lists against its size and
/// SHA-256 (`klib::sdk`), and returns how many match, or -1 when the manifest is missing or
/// refused or `drv_let` is neither 0 nor the SDK drive. Each failure is logged as
/// `sdk: <path>: <why>`. It throws nothing and runs no HolyC code until everything it owns
/// is dropped.
pub fn SdkChk(drv_let: u8) -> i64 {
    let sdk = crate::nvme::SDK_LET;
    let r = if drv_let == 0 || drv_let.to_ascii_uppercase() == sdk {
        sdk_chk(sdk)
    } else {
        crate::log!("sdk: drive {:#04x} is not the SDK drive", drv_let);
        -1
    };
    mem::heaplog_deliver();
    task::yield_now();
    r
}

fn sdk_chk(drv_let: u8) -> i64 {
    use alloc::vec::Vec;
    use klib::sdk;
    let name = |p: &[u8]| [&[drv_let, b':', b'/'][..], p].concat();
    // Where a file lies, from its directory entry; the drive is never written, so its run
    // stays valid for the reads that follow.
    let find = |p: &[u8]| {
        locked(|| unsafe { dsk::file_read_at(&cx(), &name(p), 0, &mut []) })
            .ok()
            .flatten()
    };
    let read = |run: dsk::Run, off: u64, b: &mut [u8]| {
        locked(|| unsafe { dsk::run_read(&cx(), drv_let, run, off, b) }).is_ok()
    };
    let mut text = Vec::new();
    let manifest = find(sdk::MANIFEST).filter(|r| {
        (0..=sdk::MANIFEST_MAX as i64).contains(&r.size)
            && text.try_reserve_exact(r.size as usize).is_ok()
    });
    let Some(run) = manifest else {
        crate::log!("sdk: no manifest on drive {}", drv_let as char);
        return -1;
    };
    text.resize(run.size as usize, 0);
    if !read(run, 0, &mut text) {
        crate::log!("sdk: manifest unreadable");
        return -1;
    }
    let entries = match sdk::parse(&text) {
        Ok(e) => e,
        Err(sdk::Bad(line)) => {
            crate::log!("sdk: manifest refused at line {line}");
            return -1;
        }
    };
    let mut buf = Vec::new();
    if buf.try_reserve_exact(1 << 20).is_err() {
        crate::log!("sdk: no memory");
        return -1;
    }
    buf.resize(1 << 20, 0);
    let mut good = 0;
    for e in &entries {
        let run = find(e.path);
        let size = run.map(|r| r.size as u64);
        match sdk::check(e, size, &mut buf, |off, b| {
            run.is_some_and(|r| read(r, off, b))
        }) {
            Ok(()) => good += 1,
            Err(f) => crate::log!(
                "sdk: {}: {f:?}",
                core::str::from_utf8(e.path).unwrap_or("?")
            ),
        }
    }
    crate::log!("sdk: {good} of {} files verified", entries.len());
    good
}
