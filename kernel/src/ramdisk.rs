//! The RAM disk (plan steps 4.4 and 4.5): the RedSea image that `boot` read from the EFI
//! partition, mounted as drive B, the boot drive. The block layer and the file system
//! are `klib::dsk`; this module owns `blkdev` and gives `klib` its surroundings.
//! Original: `BlkDevsInitAll` (`Kernel/BlkDev/DskAddDev.HC:154`), which mounts what the
//! boot loader left in memory the same way.
use crate::{cpu, mem, task};
use core::mem::zeroed;
use klib::dsk::{self, Ctx, Throw};
use klib::hc::*;

/// `blkdev`: the devices, the drives and the drive letters.
// SAFETY: all-zero bytes are a valid `CBlkDevGlbls`; `init` fills it.
pub static mut BLKDEV: CBlkDevGlbls = unsafe { zeroed() };
/// The Rust-owned windows of drives mounted from a partition table (`klib::dsk::Bound`).
// SAFETY: written only through `klib::dsk` with interrupts off; no HolyC structure points here.
static mut BOUNDS: dsk::Bounds = [dsk::Bound::NONE; DRVS_NUM as usize];
/// The memory of drive B, `TempleOS.IMG` as the running system changed it.
static mut IMAGE: (*const u8, usize) = (core::ptr::null(), 0);
/// The letter of a RAM drive (`DskDrv.HC:172`).
const LET: u8 = b'B';

fn now() -> i64 {
    crate::api::Now()
}

/// What `klib::dsk` takes from globals, for the running task.
pub fn cx() -> Ctx {
    cx_for(cpu::fs())
}

/// What `klib::dsk` takes, for task `fs`: the modern profile's file service names Adam's,
/// since its system calls run where `cpu::fs` names nothing (`ring3::init`).
pub fn cx_for(fs: *mut CTask) -> Ctx {
    Ctx {
        fs,
        adam: task::adam(),
        blkdev: &raw mut BLKDEV,
        now,
        bounds: &raw mut BOUNDS,
        hw: Some(hardware_io),
    }
}

/// `dsk::Hw`: through the device's journal when it has one (AD8), else straight to it.
///
/// # Safety
/// Same CPU0/interrupt-off and buffer contract as dsk::Hw.
unsafe fn hardware_io(
    bd: *mut CBlkDev,
    op: dsk::Op,
    blk: i64,
    cnt: i64,
    buf: *mut u8,
) -> Result<(), Throw> {
    // SAFETY: forwarded unchanged from the serialized dsk dispatch.
    unsafe {
        crate::journal::io(bd, op, blk, cnt, buf)
            .unwrap_or_else(|| device_io(bd, op, blk, cnt, buf))
    }
}

/// The NVMe or AHCI driver's I/O for `bd`.
///
/// # Safety
/// Same CPU0/interrupt-off and buffer contract as dsk::Hw.
pub unsafe fn device_io(
    bd: *mut CBlkDev,
    op: dsk::Op,
    blk: i64,
    cnt: i64,
    buf: *mut u8,
) -> Result<(), Throw> {
    // SAFETY: forwarded unchanged from the serialized dsk dispatch.
    unsafe {
        if crate::ahci::owns(bd) {
            crate::ahci::io(bd, op, blk, cnt, buf)
        } else {
            crate::nvme::io(bd, op, blk, cnt, buf)
        }
    }
}

/// Makes every drive of `bd` read-only for the rest of the boot, as a read-only bound and
/// `BDF_READ_ONLY` (a failed journal commit).
pub fn read_only(bd: *mut CBlkDev) {
    // SAFETY: under the disk lock with interrupts off; `bd` is the live device whose
    // drives these bounds serve.
    unsafe {
        let bounds = core::slice::from_raw_parts_mut(
            (&raw mut BOUNDS).cast::<dsk::Bound>(),
            DRVS_NUM as usize,
        );
        for b in bounds.iter_mut().filter(|b| b.bd == bd) {
            b.read_only = true;
        }
        (*bd).flags |= BDF_READ_ONLY as u32;
    }
}

/// The exception of a failed disk function, as the original throws it.
pub fn throw(t: Throw) -> ! {
    let ch: &[u8; 8] = match t {
        Throw::Drv => b"Drv\0\0\0\0\0",
        Throw::BlkDev => b"BlkDev\0\0",
        Throw::Fuf => b"FUF\0\0\0\0\0",
        Throw::File => b"File\0\0\0\0",
        Throw::Compress => b"Compress",
        Throw::OutMem => b"OutMem\0\0",
    };
    task::throw(u64::from_le_bytes(*ch))
}

/// Mounts `image` as the boot drive. The caller is Adam, before other tasks exist.
pub fn init(image: &'static mut [u8]) -> Result<(), Throw> {
    let adam = mem::adam_heaps().1;
    let slots = |n: i64, size: usize| mem::calloc(n * size as i64, adam);
    // SAFETY: runs once; every structure is zeroed and set up as `klib::dsk` asks: slots
    // for all devices and drives, and a disk of `max_blk+1` whole blocks.
    unsafe {
        let b = &raw mut BLKDEV;
        (*b).blkdevs = slots(BLKDEVS_NUM, size_of::<CBlkDev>()).cast();
        (*b).drvs = slots(DRVS_NUM, size_of::<CDrv>()).cast();
        for i in 0..DRVS_NUM as usize {
            (*b).let_to_drv[i] = (*b).drvs.add(i);
        }
        (*b).boot_drv_let = LET;
        (*b).first_hd_drv_let = b'C';
        (*b).first_dvd_drv_let = b'T';
        (*b).home_dir = klib::mem::str_new(b"B:/Home", adam);
        (*b).tmp_filename = klib::mem::str_new(b"~/Tmp.DD.Z", adam);
        let cx = cx();
        let bd = dsk::blk_dev_next_free_slot(&cx, LET, BDT_RAM)?;
        (&raw mut IMAGE).write((image.as_ptr(), image.len()));
        (*bd).RAM_dsk = image.as_mut_ptr();
        (*bd).max_blk = (image.len() / BLK_SIZE as usize) as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        let dv = dsk::drv_make_free_slot(&cx, LET)?;
        (*dv).bd = bd;
        (*dv).size = (*bd).max_blk + 1;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        (*dv).fs_type = FSt_REDSEA as u16;
        dsk::blk_dev_init(&cx, bd)?;
        dsk::drv(&cx, LET)?;
        dsk::cd(&cx, Some(b"/"), false)?;
    }
    Ok(())
}

/// The bytes of drive B. HolyC code can write them at any time: the caller holds the disk
/// lock (`api::dsk::locked`), which every file function takes.
pub fn image() -> &'static [u8] {
    // SAFETY: set once by `init` to loader pages that are never freed; empty before.
    unsafe {
        let (p, n) = (&raw const IMAGE).read();
        if p.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(p, n)
        }
    }
}

/// The whole of a file by its name, or `None` if it is not there or the drive is bad.
/// The compiler reads its source through this.
pub fn read(name: &[u8]) -> Option<alloc::vec::Vec<u8>> {
    let mut size = 0;
    // SAFETY: the drive is mounted; a result holds `size` bytes.
    unsafe {
        let p =
            crate::api::dsk::locked(|| dsk::file_read(&cx(), name, Some(&mut size), None)).ok()?;
        if p.is_null() {
            return None;
        }
        let v = core::slice::from_raw_parts(p, size.max(0) as usize).to_vec();
        mem::free(p);
        Some(v)
    }
}
