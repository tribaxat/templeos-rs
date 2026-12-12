//! Block devices on memory, drives, clusters, RedSea, directories and files, ported from
//! Kernel/BlkDev: DskBlk.HC, DskBlkDev.HC, DskDrv.HC and DskClus.HC here, FileSysRedSea.HC
//! in `redsea`, DskStrA.HC and DskStrB.HC in `path`, the rest in `file`.
//!
//! The original takes its surroundings from globals; here a [`Ctx`] carries them. Where
//! the original throws, a function returns a [`Throw`] and the kernel wrapper throws.
//! Strings come in as byte slices without their NUL. What the original returns in
//! `MAlloc`ed memory is allocated from the task's heap, so HolyC code can `Free` it;
//! buffers that never leave a function are Rust vectors.
//!
//! Left out: every device type but `BDT_RAM` and a driver-served `BDT_ATA` ([`Ctx::hw`]),
//! FAT32, the disk cache, the messages the
//! original prints, `bd->last_time`, `RS_ATTR_RESIDENT` files, and the locks. `DrvLock`
//! and `BlkDevLock` wait with `Yield`; nothing here yields, and the system has one core,
//! so a lock taken and released inside one of these functions cannot be seen.
//!
//! An image is untrusted. `BlkRead` and `BlkWrite` refuse blocks outside the RAM disk,
//! and sizes and cluster numbers read from disk are checked before they are used, where
//! the original trusts them.
//!
//! # Safety
//! Every function here is unsafe for the same reasons: the pointers in the [`Ctx`] must
//! be live as its fields describe, every `CDrv`, `CBlkDev`, `CDirEntry` and `CFile`
//! pointer passed in must be null or point to such a structure, and the structures must
//! be consistent as this module leaves them: a `RAM_dsk` holds `max_blk+1` blocks and
//! heap pointers are null or live allocations.
#![allow(clippy::missing_safety_doc)] // one contract for all, above
use crate::hc::*;
use crate::mem::log::{calloc, free, malloc, str_new};
use crate::mem::msize;
use alloc::vec::Vec;
use core::ptr::null_mut;

mod file;
mod path;
mod redsea;
pub use file::*;
pub use path::*;
pub use redsea::*;

/// The exception the original throws at this point, by its name there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Throw {
    /// `'Drv'`: no such drive, a block outside it, a full drive, a damaged file system.
    Drv,
    /// `'BlkDev'`: no such device, or a write to a read-only one.
    BlkDev,
    /// `'FUF'`: a flag the function does not accept.
    Fuf,
    /// `'File'`
    File,
    /// `'Compress'`: a damaged compressed buffer.
    Compress,
    /// `'OutMem'`
    OutMem,
}

/// What the original takes from globals.
pub struct Ctx {
    /// `Fs`: the task whose `cur_dv` and `cur_dir` are used and whose `data_heap` results
    /// are allocated from.
    pub fs: *mut CTask,
    /// `adam_task`: its `data_heap` is where `AMAlloc` allocates.
    pub adam: *mut CTask,
    /// `blkdev`, with `blkdevs` and `drvs` pointing to `BLKDEVS_NUM` and `DRVS_NUM` slots.
    pub blkdev: *mut CBlkDevGlbls,
    /// `Now` (Kernel/KDate.HC:181).
    pub now: fn() -> i64,
    /// The [`Bound`]s of the drives in `blkdev.drvs`. Rust code owns them; no HolyC
    /// structure points to them.
    pub bounds: *mut Bounds,
    /// The I/O of `BDT_ATA` devices, which a hardware driver serves; `None` refuses them.
    pub hw: Option<Hw>,
}

/// A request to a hardware block device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Read,
    Write,
    Flush,
}

/// A hardware device's I/O: `cnt` whole blocks from block `blk` of `bd` to or from `buf`.
/// `Flush` ignores `blk`, `cnt` and `buf`. The request has passed the drive's checks and
/// lies on the device; `buf` comes from HolyC code and may be anything.
pub type Hw =
    unsafe fn(bd: *mut CBlkDev, op: Op, blk: i64, cnt: i64, buf: *mut u8) -> Result<(), Throw>;

/// The exception of a block-contract error (docs/P7-Block-Readiness.md, "Errors"):
/// a range error is `'Drv'` (DskBlk.HC:42, 84), everything else `'BlkDev'`.
impl From<crate::blk::Error> for Throw {
    fn from(e: crate::blk::Error) -> Throw {
        match e {
            crate::blk::Error::OutOfRange => Throw::Drv,
            _ => Throw::BlkDev,
        }
    }
}

/// Where a checked request goes.
enum At {
    Ram(*mut u8),
    Hw(Hw, *mut CBlkDev),
}

/// `MemCpy` for a HolyC buffer: a NULL one goes through `REP MOVSB` as in the original
/// (StrA.HC), because `ptr::copy` does not allow it.
unsafe fn copy(dst: *mut u8, src: *const u8, n: usize) {
    // SAFETY: the caller's buffers hold `n` bytes, or the original would fault too.
    unsafe {
        if dst.is_null() || src.is_null() {
            core::arch::asm!("rep movsb", inout("rdi") dst => _, inout("rsi") src => _,
                inout("rcx") n => _, options(nostack, preserves_flags));
        } else {
            core::ptr::copy(src, dst, n);
        }
    }
}

/// The window of a drive mounted from a partition table, kept below every HolyC-writable
/// field: every request through the drive must lie in it, and a read-only bound refuses
/// writes whatever `BDF_READ_ONLY_OVERRIDE` says (docs/P7-Block-Readiness.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bound {
    /// The device; null for a drive without a bound.
    pub bd: *mut CBlkDev,
    /// The first block and the block past the last, absolute on the device.
    pub start: i64,
    pub end: i64,
    pub read_only: bool,
}

impl Bound {
    pub const NONE: Bound = Bound {
        bd: null_mut(),
        start: 0,
        end: 0,
        read_only: false,
    };
}

/// One [`Bound`] per slot of `blkdev.drvs`.
pub type Bounds = [Bound; DRVS_NUM as usize];

/// The slot of `dv` in `drvs`, if it is one.
unsafe fn drv_slot(cx: &Ctx, dv: *mut CDrv) -> Option<usize> {
    // SAFETY: only the addresses are compared.
    let base = unsafe { (*cx.blkdev).drvs } as usize;
    let off = (dv as usize).wrapping_sub(base);
    let i = off / size_of::<CDrv>();
    (off.is_multiple_of(size_of::<CDrv>()) && i < DRVS_NUM as usize).then_some(i)
}

/// The bound of a request through `dv` to `bd`: the drive's own, or `'Drv'` when the
/// device has bounds and this drive, a copy or another slot, has none.
unsafe fn bound(cx: &Ctx, dv: *mut CDrv, bd: *mut CBlkDev) -> Result<Option<Bound>, Throw> {
    // SAFETY: `bounds` has a bound per slot.
    let all = unsafe { &*cx.bounds };
    // SAFETY: as above.
    match unsafe { drv_slot(cx, dv) }.map(|i| all[i]) {
        Some(b) if !bd.is_null() && b.bd == bd => Ok(Some(b)),
        _ if !bd.is_null() && all.iter().any(|b| b.bd == bd) => Err(Throw::Drv),
        _ => Ok(None),
    }
}

impl Ctx {
    /// `CAlloc` from the task's heap.
    unsafe fn calloc(&self, size: usize) -> Result<*mut u8, Throw> {
        // SAFETY: `fs` is a live task with a heap.
        let p = unsafe { calloc(size as i64, (*self.fs).data_heap) };
        if p.is_null() {
            Err(Throw::OutMem)
        } else {
            Ok(p)
        }
    }

    /// `StrNew` from the task's heap.
    unsafe fn str_new(&self, st: &[u8]) -> Result<*mut u8, Throw> {
        // SAFETY: `fs` is a live task with a heap.
        let p = unsafe { str_new(st, (*self.fs).data_heap) };
        if p.is_null() {
            Err(Throw::OutMem)
        } else {
            Ok(p)
        }
    }

    /// `AMAlloc`.
    unsafe fn amalloc(&self, size: i64) -> Result<*mut u8, Throw> {
        // SAFETY: `adam` is a live task with a heap.
        let p = unsafe { malloc(size, (*self.adam).data_heap) };
        if p.is_null() {
            Err(Throw::OutMem)
        } else {
            Ok(p)
        }
    }

    /// `Fs->cur_dir`; empty when it is null.
    unsafe fn cur_dir(&self) -> Vec<u8> {
        // SAFETY: `cur_dir` is null or a NUL-terminated string.
        unsafe { crate::cstr((*self.fs).cur_dir).to_vec() }
    }

    /// `Free(Fs->cur_dir); Fs->cur_dir=StrNew(dir);`
    unsafe fn cur_dir_set(&self, dir: &[u8]) -> Result<(), Throw> {
        // SAFETY: `cur_dir` is null or a live allocation.
        unsafe {
            let new = self.str_new(dir)?;
            free((*self.fs).cur_dir);
            (*self.fs).cur_dir = new;
        }
        Ok(())
    }

    /// `blkdev.home_dir`; empty when it is null.
    unsafe fn home_dir(&self) -> &[u8] {
        // SAFETY: `home_dir` is null or a NUL-terminated string.
        unsafe { crate::cstr((*self.blkdev).home_dir) }
    }
}

/// A zeroed vector whose size comes from disk: out of memory is an error, not a panic.
fn zeroed(len: usize) -> Result<Vec<u8>, Throw> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Throw::OutMem)?;
    v.resize(len, 0);
    Ok(v)
}

/// The blocks that `size` bytes take. Negative for a size no file can have.
fn blk_cnt(size: i64) -> i64 {
    size.wrapping_add(BLK_SIZE - 1) >> BLK_SIZE_BITS
}

/// `BlkDevChk` (DskBlkDev.HC:163) with `except=TRUE`.
pub unsafe fn blk_dev_chk(bd: *mut CBlkDev) -> Result<*mut CBlkDev, Throw> {
    // SAFETY: `bd` is null or a block device.
    unsafe {
        if bd.is_null()
            || (*bd).bd_signature as i64 != BD_SIGNATURE_VAL
            || !(BDT_NULL < (*bd).r#type as i64 && ((*bd).r#type as i64) < BDT_TYPES_NUM)
        {
            return Err(Throw::BlkDev);
        }
    }
    Ok(bd)
}

/// `DrvChk` (DskDrv.HC:137) with `except=TRUE`.
pub unsafe fn drv_chk(dv: *mut CDrv) -> Result<*mut CDrv, Throw> {
    // SAFETY: `dv` is null or a drive.
    if dv.is_null() || unsafe { (*dv).dv_signature } as i64 != DRV_SIGNATURE_VAL {
        return Err(Throw::Drv);
    }
    Ok(dv)
}

/// `BlkDevInit` (DskBlkDev.HC:34), the `BDT_RAM` case. False for the other types. Not in
/// the original: a failed init clears `BDF_INIT_IN_PROGRESS` too.
pub unsafe fn blk_dev_init(cx: &Ctx, bd: *mut CBlkDev) -> Result<bool, Throw> {
    // SAFETY: see the module.
    unsafe {
        let r = blk_dev_init_ram(cx, bd);
        if r.is_err() {
            (*bd).flags &= !(BDF_INIT_IN_PROGRESS as u32);
        }
        r
    }
}

unsafe fn blk_dev_init_ram(cx: &Ctx, bd: *mut CBlkDev) -> Result<bool, Throw> {
    // SAFETY: see the module.
    unsafe {
        let dv = let2drv(cx, (*bd).first_drv_let)?;
        if (*bd).flags & BDF_INITIALIZED as u32 != 0 {
            return Ok(true);
        }
        (*bd).flags |= (BDF_INITIALIZED | BDF_INIT_IN_PROGRESS) as u32;
        let ram = (*bd).r#type as i64 == BDT_RAM;
        if ram {
            let fresh = (*bd).RAM_dsk.is_null();
            if fresh {
                (*bd).RAM_dsk = cx.amalloc((*bd).max_blk.wrapping_add(1) << BLK_SIZE_BITS)?;
                (*bd).max_blk = (msize((*bd).RAM_dsk) >> BLK_SIZE_BITS) - 1;
            }
            (*dv).fs_type = FSt_REDSEA as u16;
            let (offset, size) = ((*dv).drv_offset, (*dv).size);
            // A partition drive gets its Rust-owned window back, never the whole device.
            match bound(cx, dv, bd)? {
                Some(b) => ((*dv).drv_offset, (*dv).size) = (b.start, b.end - b.start),
                None => (*dv).size = (*bd).max_blk + 1 - (*bd).drv_offset,
            }
            if red_sea_validate(cx, (*bd).first_drv_let)? {
                red_sea_init(cx, dv)?;
            } else if !fresh
                && (*bd).max_blk >= 0
                && crate::gpt::claimed(core::slice::from_raw_parts(
                    (*bd).RAM_dsk,
                    BLK_SIZE as usize,
                ))
            {
                // Not in the original: a GPT disk is mounted by `gpt_drvs_add` and never
                // formatted as one drive here, even after HolyC code clears
                // `BDF_INITIALIZED` (Adam/ABlkDev/DskPrt.HC:155).
                ((*dv).drv_offset, (*dv).size) = (offset, size);
                return Err(Throw::BlkDev);
            } else {
                red_sea_fmt(cx, (*bd).first_drv_let, true)?;
            }
        }
        (*bd).flags &= !(BDF_INIT_IN_PROGRESS as u32);
        Ok(ram)
    }
}

/// The checks of `BlkRead` and `BlkWrite` (DskBlk.HC:31, 72), and where the request goes:
/// the address of block `blk` in a RAM disk, or a hardware device. Not in the original:
/// the blocks must lie on the device, so a negative block or a drive size from a damaged
/// boot block cannot reach other memory or other blocks.
unsafe fn ram_blks(cx: &Ctx, dv: *mut CDrv, blk: i64, cnt: i64, write: bool) -> Result<At, Throw> {
    // SAFETY: see the module; the result is inside the `max_blk+1` blocks of the disk.
    unsafe {
        let bd = blk_dev_chk((*drv_chk(dv)?).bd)?;
        blk_dev_init(cx, bd)?;
        let flags = (*bd).flags as i64;
        let lim = bound(cx, dv, bd)?;
        if write
            && (lim.is_some_and(|b| b.read_only)
                || flags & BDF_READ_ONLY != 0 && flags & BDF_READ_ONLY_OVERRIDE == 0)
        {
            return Err(Throw::BlkDev);
        }
        let end = blk.checked_add(cnt).ok_or(Throw::Drv)?;
        if lim.is_some_and(|b| blk < b.start || end > b.end) {
            return Err(Throw::Drv);
        }
        let (offset, size, max_blk) = ((*dv).drv_offset, (*dv).size, (*bd).max_blk);
        if offset != 0 && blk < offset || end > offset.wrapping_add(size) {
            return Err(Throw::Drv);
        }
        let hw = match ((*bd).r#type as i64, cx.hw) {
            (BDT_RAM, _) => None,
            (BDT_ATA, Some(hw)) => Some(hw),
            _ => return Err(Throw::BlkDev),
        };
        if hw.is_none() && (*bd).RAM_dsk.is_null() || blk < 0 || end > max_blk.wrapping_add(1) {
            return Err(Throw::Drv);
        }
        // A hardware device is served only through a bounded drive: a replacement device
        // in a freed slot, or a drive HolyC code built by hand, has no bound.
        if hw.is_some() && lim.is_none() {
            return Err(Throw::Drv);
        }
        Ok(match hw {
            Some(hw) => At::Hw(hw, bd),
            None => At::Ram((*bd).RAM_dsk.add((blk << BLK_SIZE_BITS) as usize)),
        })
    }
}

/// `BlkRead` (DskBlk.HC:31): `cnt` blocks from block `blk` of the drive's device to `buf`.
pub unsafe fn blk_read(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *mut u8,
    blk: i64,
    cnt: i64,
) -> Result<bool, Throw> {
    if cnt > 0 {
        // SAFETY: `buf` has room for `cnt` blocks; the source is checked by `ram_blks`.
        unsafe {
            match ram_blks(cx, dv, blk, cnt, false)? {
                At::Ram(src) => copy(buf, src, (cnt << BLK_SIZE_BITS) as usize),
                At::Hw(hw, bd) => hw(bd, Op::Read, blk, cnt, buf)?,
            }
        }
    }
    Ok(true)
}

/// `BlkWrite` (DskBlk.HC:72): `cnt` blocks from `buf` to block `blk`.
pub unsafe fn blk_write(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *const u8,
    blk: i64,
    cnt: i64,
) -> Result<bool, Throw> {
    if cnt > 0 {
        // SAFETY: `buf` holds `cnt` blocks; the destination is checked by `ram_blks`.
        unsafe {
            match ram_blks(cx, dv, blk, cnt, true)? {
                At::Ram(dst) => copy(dst, buf, (cnt << BLK_SIZE_BITS) as usize),
                // The original's writes were complete when `BlkWrite` returned, so a
                // hardware write is flushed before it returns (P7-Block-Readiness.md).
                At::Hw(hw, bd) => {
                    hw(bd, Op::Write, blk, cnt, buf.cast_mut())?;
                    hw(bd, Op::Flush, 0, 0, null_mut())?;
                }
            }
        }
    }
    Ok(true)
}

/// Mounts the RedSea partitions of a GPT device as drives, the way `BlkDevAdd` mounts MBR
/// partitions (Kernel/BlkDev/DskAddDev.HC:88-101): letters from `bd->first_drv_let`, offset
/// and size from the table, `RedSeaInit`. `drives` is what `blk::drives` found on this
/// device. Unlike the RAM case of `BlkDevInit` (DskBlkDev.HC:45-50) nothing is ever
/// formatted: a drive whose file system no longer fits its partition is not mounted. Each
/// drive gets a [`Bound`] with its partition's window and read-only state; a read-only
/// drive also shows as `BDF_READ_ONLY` on the device, for HolyC code to see. When the
/// letters of the device's type run out, the partitions left are not mounted and the count
/// so far is returned; only a device that gets no letter at all throws `'Drv'`.
pub unsafe fn gpt_drvs_add(
    cx: &Ctx,
    bd: *mut CBlkDev,
    drives: &[crate::blk::Drive],
) -> Result<i64, Throw> {
    let mut res = 0;
    // SAFETY: see the module; `bd` is checked and its drives are slots of `drvs`.
    unsafe {
        let bd = blk_dev_chk(bd)?;
        // Initialised now, so `BlkDevInit` never takes its format path for this device.
        (*bd).flags |= BDF_INITIALIZED as u32;
        if drives.iter().any(|d| d.read_only) {
            (*bd).flags |= BDF_READ_ONLY as u32;
        }
        let ty = let2blk_dev_type(cx, (*bd).first_drv_let)?;
        for d in drives.iter().filter(|d| d.fs == crate::blk::Fs::RedSea) {
            let end = d.offset.checked_add(d.size).ok_or(Throw::Drv)?;
            if d.offset < 1 || end > (*bd).max_blk.wrapping_add(1) {
                return Err(Throw::Drv);
            }
            // A free slot may still hold another live device's bound; taking it would leave
            // that device unbounded, so the search goes on past it, within the device's type.
            let next_let = || {
                let mut l = drv_next_free_let(cx, (*bd).first_drv_let + res as u8)?;
                while !matches!((*cx.bounds).get((l - b'A') as usize), Some(b) if b.bd.is_null() || b.bd == bd)
                {
                    if let2blk_dev_type(cx, l + 1)? != ty {
                        return Err(Throw::Drv);
                    }
                    l = drv_next_free_let(cx, l + 1)?;
                }
                // The search starts at `first_drv_let + res`, which can lie past the device's type.
                if let2blk_dev_type(cx, l)? != ty {
                    return Err(Throw::Drv);
                }
                Ok(l)
            };
            let l = match next_let() {
                Ok(l) => l,
                // Out of letters of the device's type: the drives already mounted stay, so a
                // tenth partition beside drive L does not cost the device drive C (#437).
                Err(Throw::Drv) if res > 0 => break,
                Err(e) => return Err(e),
            };
            let dv = drv_make_free_slot(cx, l)?;
            let i = drv_slot(cx, dv).ok_or(Throw::Drv)?;
            (*dv).bd = bd;
            (*dv).drv_offset = d.offset;
            (*dv).size = d.size;
            (*dv).prt_num = i64::from(d.index);
            (*dv).fs_type = FSt_REDSEA as u16;
            (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
            (*cx.bounds)[i] = Bound {
                bd,
                start: d.offset,
                end,
                read_only: d.read_only,
            };
            if res == 0 {
                // `BlkDevInit`, which every block request runs, finds the device through
                // its first letter; a skipped slot would leave that on another drive or none.
                (*bd).first_drv_let = l;
            }
            if red_sea_init(cx, dv).is_err() {
                // The bound stays, so the device keeps refusing unbounded drives.
                free((*dv).cur_fat_blk.cast());
                (*dv).cur_fat_blk = null_mut();
                (*dv).dv_signature = 0;
                continue;
            }
            res += 1;
        }
    }
    Ok(res)
}

/// `BlkDevNextFreeSlot` (DskBlkDev.HC:115).
pub unsafe fn blk_dev_next_free_slot(
    cx: &Ctx,
    first_drv_let: u8,
    r#type: i64,
) -> Result<*mut CBlkDev, Throw> {
    // SAFETY: `blkdevs` has `BLKDEVS_NUM` slots.
    unsafe {
        if let2blk_dev_type(cx, first_drv_let)? != r#type {
            return Err(Throw::BlkDev);
        }
        device_slot(cx, first_drv_let, r#type)
    }
}

/// Live Eve only. Keep the original letter check on the HolyC entry point above.
/// The caller must stop boot on failure, before any process can see a partial mount.
///
/// # Safety
/// The module's startup context with B mounted, C unused and no hardware attached.
pub unsafe fn live_drive(cx: &Ctx) -> Result<(), Throw> {
    const BYTES: i64 = 32 << 20;
    // SAFETY: startup owns the tables and the permanent allocation. Clear it before
    // BlkDevInit tests for an existing volume. Only whole backed blocks are exposed.
    unsafe {
        if drv_next_free_let(cx, b'C')? != b'C' {
            return Err(Throw::Drv);
        }
        let bd = device_slot(cx, b'C', BDT_RAM)?;
        let ram = cx.amalloc(BYTES)?;
        ram.write_bytes(0, BYTES as usize);
        (*bd).RAM_dsk = ram;
        (*bd).max_blk = BYTES / BLK_SIZE - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        let dv = drv_make_free_slot(cx, b'C')?;
        (*dv).bd = bd;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        blk_dev_init(cx, bd)?;
        Ok(())
    }
}

unsafe fn device_slot(cx: &Ctx, first_drv_let: u8, r#type: i64) -> Result<*mut CBlkDev, Throw> {
    // SAFETY: the caller supplies a valid letter and the module's device table.
    unsafe {
        for i in 0..BLKDEVS_NUM as usize {
            let res = (*cx.blkdev).blkdevs.add(i);
            if (*res).bd_signature as i64 != BD_SIGNATURE_VAL {
                res.write_bytes(0, 1);
                (*res).first_drv_let = first_drv_let;
                (*res).r#type = r#type as u32;
                (*res).blk_size = BLK_SIZE as u32;
                (*res).max_blk = 0xEFFF_FFFF;
                (*res).flags = match r#type {
                    BDT_RAM => 0,
                    BDT_ISO_FILE_READ => BDF_READ_CACHE | BDF_READ_ONLY,
                    BDT_ATAPI => {
                        (*res).blk_size = DVD_BLK_SIZE as u32;
                        BDF_READ_CACHE | BDF_REMOVABLE | BDF_READ_ONLY
                    }
                    _ => BDF_READ_CACHE,
                } as u32;
                return Ok(res);
            }
        }
    }
    Err(Throw::BlkDev)
}

/// The registered ATA and ATAPI block devices. `ATARep` reports this count: the kernel
/// has no ATA backend and probes no ports (decision I42).
pub unsafe fn ata_blk_dev_cnt(cx: &Ctx) -> i64 {
    // SAFETY: `blkdevs` has `BLKDEVS_NUM` slots.
    unsafe {
        (0..BLKDEVS_NUM as usize)
            .map(|i| (*cx.blkdev).blkdevs.add(i))
            .filter(|&bd| {
                (*bd).bd_signature as i64 == BD_SIGNATURE_VAL
                    && matches!((*bd).r#type as i64, BDT_ATA | BDT_ATAPI)
            })
            .count() as i64
    }
}

/// `DrvDel` (DskDrv.HC:76).
unsafe fn drv_del(dv: *mut CDrv) {
    // SAFETY: the drive's heap pointers are null or live.
    unsafe {
        if (*dv).fs_type as i64 == FSt_REDSEA && !(*dv).next_free.is_null() {
            red_sea_free_free_lst(dv);
        }
        free((*dv).cur_fat_blk.cast());
        free((*dv).fis.cast());
        dv.write_bytes(0, 1);
    }
}

/// `BlkDevDel` (DskBlkDev.HC:153), with `DrvBlkDevDel` (DskDrv.HC:85).
pub unsafe fn blk_dev_del(cx: &Ctx, bd: *mut CBlkDev) -> Result<(), Throw> {
    // SAFETY: `drvs` has `DRVS_NUM` slots; the device's heap pointers are null or live.
    unsafe {
        for i in 0..DRVS_NUM as usize {
            let dv = (*cx.blkdev).drvs.add(i);
            if (*dv).bd == bd {
                drv_del(dv);
            }
        }
        for b in (*cx.bounds).iter_mut().filter(|b| b.bd == bd) {
            *b = Bound::NONE;
        }
        fclose(cx, (*bd).file_dsk)?;
        free((*bd).file_dsk_name);
        free((*bd).dev_id_record.cast());
        bd.write_bytes(0, 1);
    }
    Ok(())
}

/// `Let2BlkDev` (DskBlkDev.HC:176) with `except=TRUE`.
pub unsafe fn let2blk_dev(cx: &Ctx, drv_let: u8) -> Result<*mut CBlkDev, Throw> {
    // SAFETY: `let2drv` returns a checked drive.
    unsafe { blk_dev_chk((*let2drv(cx, drv_let)?).bd) }
}

/// `Drv2Let` (DskDrv.HC:149): the letter of a drive, of the current one for null.
pub unsafe fn drv2let(cx: &Ctx, mut dv: *mut CDrv) -> Result<u8, Throw> {
    // SAFETY: see the module.
    unsafe {
        if dv.is_null() {
            dv = (*cx.fs).cur_dv;
        }
        Ok((*drv_chk(dv)?).drv_let)
    }
}

/// `Let2Let` (DskDrv.HC:158): 0 is the current drive, `:` the boot drive, `~` the home drive.
pub unsafe fn let2let(cx: &Ctx, drv_let: u8) -> Result<u8, Throw> {
    // SAFETY: see the module.
    let l = unsafe {
        match drv_let {
            0 => drv2let(cx, null_mut())?,
            b':' => (*cx.blkdev).boot_drv_let,
            b'~' => cx.home_dir().first().copied().unwrap_or(0),
            l => l,
        }
    };
    Ok(l.to_ascii_uppercase())
}

/// `Let2BlkDevType` (DskDrv.HC:170).
pub unsafe fn let2blk_dev_type(cx: &Ctx, drv_let: u8) -> Result<i64, Throw> {
    // SAFETY: see the module.
    Ok(match unsafe { let2let(cx, drv_let)? } {
        b'A'..=b'B' => BDT_RAM,
        b'C'..=b'L' => BDT_ATA,
        b'M'..=b'P' => BDT_ISO_FILE_READ,
        b'Q'..=b'S' => BDT_ISO_FILE_WRITE,
        b'T'..=b'Z' => BDT_ATAPI,
        _ => BDT_NULL,
    })
}

/// `Let2Drv` (DskDrv.HC:187) with `except=TRUE`.
pub unsafe fn let2drv(cx: &Ctx, drv_let: u8) -> Result<*mut CDrv, Throw> {
    // SAFETY: see the module; the letter is checked before it indexes the table.
    unsafe {
        if drv_let == 0 {
            return drv_chk((*cx.fs).cur_dv);
        }
        let l = let2let(cx, drv_let)?;
        if !l.is_ascii_uppercase() {
            return Err(Throw::Drv);
        }
        drv_chk((*cx.blkdev).let_to_drv[(l - b'A') as usize])
    }
}

/// `DrvIsWritable` (DskDrv.HC:206): the drive's device, or an error where the original
/// throws or returns null.
pub unsafe fn drv_is_writable(cx: &Ctx, drv_let: u8) -> Result<*mut CBlkDev, Throw> {
    // SAFETY: `let2blk_dev` returns a checked device.
    unsafe {
        let bd = let2blk_dev(cx, drv_let)?;
        if (*bd).flags as i64 & BDF_READ_ONLY != 0 {
            return Err(Throw::Drv);
        }
        Ok(bd)
    }
}

/// `DrvMakeFreeSlot` (DskDrv.HC:42).
pub unsafe fn drv_make_free_slot(cx: &Ctx, drv_let: u8) -> Result<*mut CDrv, Throw> {
    // SAFETY: `drvs` has `DRVS_NUM` slots and the index is checked.
    unsafe {
        let i = let2let(cx, drv_let)?.wrapping_sub(b'A');
        if i as i64 >= DRVS_NUM {
            return Err(Throw::Drv);
        }
        let res = (*cx.blkdev).drvs.add(i as usize);
        res.write_bytes(0, 1);
        // The slot's bound stays: only `blk_dev_del` ends it, so HolyC code cannot free a
        // partition drive here and rebuild it unbounded on the same device.
        (*res).drv_let = b'A' + i;
        Ok(res)
    }
}

/// `DrvNextFreeLet` (DskDrv.HC:55).
pub unsafe fn drv_next_free_let(cx: &Ctx, first_drv_let: u8) -> Result<u8, Throw> {
    // SAFETY: `drvs` has `DRVS_NUM` slots and the index is checked.
    unsafe {
        let first = let2let(cx, first_drv_let)?.wrapping_sub(b'A');
        let r#type = let2blk_dev_type(cx, first_drv_let)?;
        for i in first..DRVS_NUM as u8 {
            if (*(*cx.blkdev).drvs.add(i as usize)).dv_signature as i64 != DRV_SIGNATURE_VAL {
                if let2blk_dev_type(cx, i + b'A')? != r#type {
                    break;
                }
                return Ok(i + b'A');
            }
        }
    }
    Err(Throw::Drv)
}

/// `DrvTextAttrGet` (DskDrv.HC:307): the colours a drive letter is shown in.
pub unsafe fn drv_text_attr_get(cx: &Ctx, drv_let: u8) -> Result<u8, Throw> {
    const BLKDEV_TEXT_ATTR: [i64; 6] = [BLACK, LTCYAN, WHITE, LTGREEN, LTRED, LTBLUE];
    const DRV_TEXT_ATTR: [i64; 3] = [BLACK, BLUE, RED];
    // SAFETY: see the module.
    unsafe {
        let l = let2let(cx, drv_let)?;
        Ok(if l.is_ascii_uppercase() {
            BLKDEV_TEXT_ATTR[let2blk_dev_type(cx, l)? as usize] << 4 | DRV_TEXT_ATTR[l as usize % 3]
        } else {
            BLACK << 4 | WHITE
        } as u8)
    }
}

/// `DskChg` (DskDrv.HC:233): removable media are not ported, so this initialises the
/// device, changes to the drive and drops its list of free blocks.
pub unsafe fn dsk_chg(cx: &Ctx, drv_let: u8) -> Result<(), Throw> {
    // SAFETY: `let2drv` returns a checked drive.
    unsafe {
        let dv = let2drv(cx, drv_let)?;
        let bd = (*dv).bd;
        if !bd.is_null() && (*bd).flags as i64 & BDF_INITIALIZED == 0 {
            blk_dev_init(cx, bd)?;
        }
        drv(cx, drv_let)?;
        red_sea_free_free_lst(dv);
    }
    Ok(())
}

/// `Drv` (DskDrv.HC:259): changes the task to a drive and its root. False for a file
/// system that is not supported.
pub unsafe fn drv(cx: &Ctx, drv_let: u8) -> Result<bool, Throw> {
    // SAFETY: both pointers are checked before use.
    unsafe {
        let dv = let2drv(cx, drv_let)?;
        let bd = blk_dev_chk((*dv).bd)?;
        if dv != (*cx.fs).cur_dv {
            let flags = (*bd).flags as i64;
            if flags & BDF_REMOVABLE != 0 && flags & BDF_INITIALIZED == 0 {
                dsk_chg(cx, drv2let(cx, dv)?)?;
            }
            if (*bd).r#type as i64 == BDT_RAM {
                blk_dev_init(cx, bd)?;
            }
        }
        (*cx.fs).cur_dv = dv;
        cx.cur_dir_set(b"/")?;
        Ok((*dv).fs_type as i64 == FSt_REDSEA)
    }
}

/// The drive is a checked RedSea drive, the only file system ported.
unsafe fn redsea_drv(dv: *mut CDrv) -> Result<(), Throw> {
    // SAFETY: `drv_chk` returns a drive.
    if unsafe { (*drv_chk(dv)?).fs_type } as i64 != FSt_REDSEA {
        return Err(Throw::Drv);
    }
    Ok(())
}

/// `ClusNumNext` (DskClus.HC:1): the `cnt`th cluster after `c`.
pub unsafe fn clus_num_next(dv: *mut CDrv, c: i64, cnt: i64) -> Result<i64, Throw> {
    // SAFETY: see the module.
    unsafe { redsea_drv(dv)? };
    Ok(if cnt <= 0 { c } else { c.wrapping_add(cnt) })
}

/// `Clus2Blk` (DskClus.HC:31).
pub unsafe fn clus2blk(dv: *mut CDrv, c: i64) -> Result<i64, Throw> {
    // SAFETY: see the module.
    unsafe { redsea_drv(dv)? };
    Ok(c)
}

/// `ClusBlkRead` (DskClus.HC:44): `blks` blocks from cluster `c`; returns the next cluster.
pub unsafe fn clus_blk_read(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *mut u8,
    c: i64,
    blks: i64,
) -> Result<i64, Throw> {
    // SAFETY: as for `blk_read`.
    unsafe {
        redsea_drv(dv)?;
        blk_read(cx, dv, buf, c, blks)?;
    }
    Ok(if blks <= 0 { c } else { c.wrapping_add(blks) })
}

/// `ClusRead` (DskClus.HC:82).
pub unsafe fn clus_read(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *mut u8,
    c: i64,
    cnt: i64,
) -> Result<i64, Throw> {
    // SAFETY: as for `blk_read`; `drv_chk` returns a drive.
    unsafe { clus_blk_read(cx, dv, buf, c, cnt.wrapping_mul((*drv_chk(dv)?).spc)) }
}

/// `ClusBlkWrite` (DskClus.HC:87): returns 0 for RedSea.
pub unsafe fn clus_blk_write(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *const u8,
    c: i64,
    blks: i64,
) -> Result<i64, Throw> {
    // SAFETY: as for `blk_write`.
    unsafe {
        redsea_drv(dv)?;
        blk_write(cx, dv, buf, c, blks)?;
    }
    Ok(if blks <= 0 { c } else { 0 })
}

/// `ClusWrite` (DskClus.HC:123).
pub unsafe fn clus_write(
    cx: &Ctx,
    dv: *mut CDrv,
    buf: *const u8,
    c: i64,
    cnt: i64,
) -> Result<i64, Throw> {
    // SAFETY: as for `blk_write`; `drv_chk` returns a drive.
    unsafe { clus_blk_write(cx, dv, buf, c, cnt.wrapping_mul((*drv_chk(dv)?).spc)) }
}

/// `ClusAlloc` (DskClus.HC:128): `cnt` clusters; RedSea ignores `c` and `contiguous`.
pub unsafe fn clus_alloc(
    cx: &Ctx,
    dv: *mut CDrv,
    c: i64,
    cnt: i64,
    _contiguous: bool,
) -> Result<i64, Throw> {
    // SAFETY: see the module.
    unsafe {
        redsea_drv(dv)?;
        if cnt <= 0 {
            Ok(c)
        } else {
            red_sea_alloc_clus(cx, dv, cnt)
        }
    }
}
