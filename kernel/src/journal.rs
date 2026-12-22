//! Durable writes for drive C (AD8, docs/AD8-Durability.md, decision I59): a hardware
//! disk with a journal partition and one RedSea drive gets `klib::journal`. [`attach`]
//! replays it before the drive is mounted; [`io`] holds every block a disk call writes,
//! and [`commit`] makes them durable as one transaction when the call ends.
//!
//! Everything here runs on CPU0 with interrupts off: the mount paths before other disk
//! users, and the rest under `api::dsk::locked`, never re-entered.
use crate::{log, ramdisk};
use core::ptr::null_mut;
use klib::blk::{Drive, Fs};
use klib::dsk::{Op, Throw};
use klib::hc::*;
use klib::journal::{self, BLK, Io, Journal};

/// The journaled devices: the NVMe disk and the AHCI disk.
static mut DEVS: [Option<(*mut CBlkDev, Journal)>; 2] = [None, None];

fn devs() -> &'static mut [Option<(*mut CBlkDev, Journal)>] {
    // SAFETY: see the module: one caller at a time, and no caller keeps the reference.
    unsafe { core::slice::from_raw_parts_mut((&raw mut DEVS).cast(), 2) }
}

/// Development fault injection (`KERNEL_JOURNAL_FAULT`, debug builds only): the first commit
/// stops QEMU as a power cut would, after the journal data is flushed (`data`), after the
/// commit header is flushed (`commit`), or after the first run of home blocks is written
/// and flushed (`home`); or its first write request fails as a device error would, before
/// anything reaches the disk, and the machine keeps running (`io`).
pub(crate) const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_JOURNAL_FAULT")
} else {
    None
};
const FAULTS: [&str; 9] = [
    "data",
    "commit",
    "home",
    "io",
    "shot-read",
    "shot-home",
    "shot-replay",
    "files-root",
    "files-ram",
];

/// Set by the first screenshot save once it holds its reservation: `shot-read` must not hit
/// an install, which reserves the journal too.
#[cfg(debug_assertions)]
pub(crate) static SHOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

// An unknown `KERNEL_JOURNAL_FAULT` fails a debug build instead of injecting nothing.
const _: () = if let Some(f) = FAULT {
    let mut i = 0;
    while i < FAULTS.len() && !crate::nvme::same(f, FAULTS[i]) {
        i += 1;
    }
    assert!(i < FAULTS.len(), "unknown KERNEL_JOURNAL_FAULT");
};

/// The device's own I/O for the journal's requests on `bd`.
fn dev_io(bd: *mut CBlkDev) -> impl FnMut(Io) -> Result<(), Throw> {
    move |r| {
        let (op, lba, buf, len) = match r {
            Io::Read(lba, b) => (Op::Read, lba, b.as_mut_ptr(), b.len()),
            Io::Write(lba, b) => (Op::Write, lba, b.as_ptr().cast_mut(), b.len()),
            Io::Flush => (Op::Flush, 0, null_mut(), 0),
        };
        // SAFETY: `buf` holds `len` bytes of whole blocks the journal owns, and `lba` lies
        // on the device: in its journal partition or its drive, both inside the device and
        // below `i64::MAX` (`blk::drives`).
        unsafe { ramdisk::device_io(bd, op, lba as i64, (len / BLK) as i64, buf) }
    }
}

/// [`dev_io`] that stops at the [`FAULT`] point, once a boot. Without a fault, a release
/// build among them, it is `dev_io`: the rest is behind the constant `FAULT`.
fn commit_io(bd: *mut CBlkDev) -> impl FnMut(Io) -> Result<(), Throw> {
    static ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);
    let mut io = dev_io(bd);
    let (mut fault, mut flushes) = (None, 0);
    let mut pixels = false;
    move |r| {
        let Some(armed) = FAULT else {
            return io(r);
        };
        if armed == "shot-home" {
            // The AD12 fixture writes metadata before the PPM. Apply and flush
            // its first pixel chunk, then fail the following home request.
            if flushes == 2
                && let Io::Write(_, data) = &r
            {
                if pixels {
                    io(Io::Flush)?;
                    log!("journal: fault shot-home after first pixel chunk");
                    return Err(Throw::BlkDev);
                }
                pixels = data
                    .chunks_exact(BLK)
                    .any(|b| b.starts_with(b"P6\n1280 800\n255\n"));
            }
            flushes += usize::from(matches!(r, Io::Flush));
            return io(r);
        }
        if flushes == 0 && fault.is_none() {
            // Taken at a commit's first request, not when a write merely holds a block.
            fault = ARMED
                .swap(false, core::sync::atomic::Ordering::Relaxed)
                .then_some(armed);
        }
        let (write, flush) = (matches!(r, Io::Write(..)), matches!(r, Io::Flush));
        if write && fault == Some("io") {
            log!("journal: fault io fails a write");
            return Err(Throw::BlkDev);
        }
        io(r)?;
        flushes += usize::from(flush);
        let stop = match fault {
            Some("data") => flushes == 1,
            Some("commit") => flushes == 2,
            Some("home") if write && flushes == 2 => {
                io(Io::Flush)?;
                true
            }
            _ => false,
        };
        if stop {
            log!("journal: fault {} stops the machine", fault.unwrap_or(""));
            crate::serial::qemu_exit();
            loop {
                x86_64::instructions::hlt();
            }
        }
        Ok(())
    }
}

/// Replays the journal of `bd`'s RedSea drive, if the device has one, and keeps it for the
/// drive's writes. Only expose home blocks after successful recovery.
pub fn attach(bd: *mut CBlkDev, drives: &mut [Drive]) {
    let Some(jp) = drives.iter().find(|d| d.fs == Fs::Journal).copied() else {
        return;
    };
    let mut data = drives.iter_mut().filter(|d| d.fs == Fs::RedSea);
    let (Some(d), None) = (data.next(), data.next()) else {
        log!("journal: not exactly one RedSea drive beside it; drives unavailable");
        for drive in drives.iter_mut().filter(|d| d.fs == Fs::RedSea) {
            drive.fs = Fs::Unknown;
        }
        return;
    };
    // gpt_drvs_add mounts only RedSea entries. A read-only mount could
    // disclose a partially applied transaction on any early return below.
    d.fs = Fs::Unknown;
    let Some(slot) = devs().iter_mut().find(|s| s.is_none()) else {
        log!("journal: no slot for another journaled disk; drive unavailable");
        return;
    };
    let read_only = d.read_only || jp.read_only;
    // `blk::drives` checked that both partitions lie on the device, inside i64.
    let home = (d.offset as u64, (d.offset + d.size) as u64);
    // The volume's id: `unique_id` of its RedSea boot block (`CRedSeaBoot`, KernelA.HH:2335).
    let mut boot = [0u8; BLK];
    if let Err(e) = dev_io(bd)(Io::Read(home.0, &mut boot)) {
        log!("journal: boot block unreadable: {e:?}; drive unavailable");
        return;
    }
    let mut id = [0; 8];
    id.copy_from_slice(&boot[40..48]);
    match Journal::open(
        jp.offset as u64,
        jp.size as u64,
        home,
        u64::from_le_bytes(id),
        |request| {
            if read_only {
                // Only a cleared header proves no replay is needed. Even a
                // torn header is indeterminate on media we cannot recover.
                let Io::Read(lba, buf) = request else {
                    return Err(Throw::BlkDev);
                };
                dev_io(bd)(Io::Read(lba, buf))?;
                if lba == jp.offset as u64 && buf.iter().any(|&byte| byte != 0) {
                    log!("journal: read-only volume needs a cleared header");
                    return Err(Throw::BlkDev);
                }
                return Ok(());
            }
            if FAULT == Some("shot-replay") && matches!(request, Io::Write(..)) {
                log!("journal: fault shot-replay before home write");
                return Err(Throw::BlkDev);
            }
            dev_io(bd)(request)
        },
    ) {
        Ok((j, n)) => {
            log!(
                "journal: partition {} at {} for drive at {}, replayed {} blocks",
                jp.index,
                jp.offset,
                d.offset,
                n
            );
            d.fs = Fs::RedSea;
            d.read_only = read_only;
            if !read_only {
                *slot = Some((bd, j));
            }
        }
        Err(e) => {
            log!("journal: recovery refused: {e:?}; drive unavailable");
        }
    }
}

/// The exception of a journal error, after which the device's drives are read-only for
/// the boot: what reached the media is decided at the next mount.
fn fail(bd: *mut CBlkDev, e: journal::Error<Throw>, pending: bool) -> Throw {
    if pending {
        log!("journal: {e:?}; drive unavailable pending recovery");
    } else {
        log!("journal: {e:?}; drive read-only for this boot");
    }
    ramdisk::read_only(bd);
    match e {
        journal::Error::Io(t) => t,
        journal::Error::Outside => Throw::Drv,
        _ => Throw::BlkDev,
    }
}

/// The request through `bd`'s journal, or `None` for a device without one. A write is
/// held, a read sees what is held, a flush waits for [`commit`].
///
/// # Safety
/// `dsk::Hw`'s contract: `buf` holds `cnt` blocks.
pub unsafe fn io(
    bd: *mut CBlkDev,
    op: Op,
    blk: i64,
    cnt: i64,
    buf: *mut u8,
) -> Option<Result<(), Throw>> {
    let slot = devs()
        .iter_mut()
        .find(|s| s.as_ref().is_some_and(|(b, _)| *b == bd))?;
    let (_, j) = slot.as_mut()?;
    // A durable header may cover only partly applied home blocks. Keep this
    // device in dispatch until deletion so reads cannot fall through to them.
    if j.recovery_pending() {
        if FAULT == Some("shot-home") && matches!(op, Op::Read) {
            log!("journal: read blocked pending replay");
        }
        return Some(Err(Throw::BlkDev));
    }
    if blk < 0 || cnt < 0 {
        return Some(Err(Throw::Drv));
    }
    let r = match op {
        Op::Flush => Ok(()),
        Op::Read => {
            #[cfg(debug_assertions)]
            if FAULT == Some("shot-read")
                && SHOT.load(core::sync::atomic::Ordering::Relaxed)
                && j.reserved()
                && j.is_empty()
            {
                static ARMED: core::sync::atomic::AtomicBool =
                    core::sync::atomic::AtomicBool::new(true);
                if ARMED.swap(false, core::sync::atomic::Ordering::Relaxed) {
                    log!("journal: fault shot-read before staging");
                    return Some(Err(Throw::BlkDev));
                }
            }
            // SAFETY: the caller's contract, forwarded.
            if let Err(t) = unsafe { ramdisk::device_io(bd, op, blk, cnt, buf) } {
                return Some(Err(t));
            }
            for (i, b) in j.staged(blk as u64, cnt as u64) {
                crate::api::MemCpy(buf.wrapping_add(i * BLK), b.as_ptr().cast_mut(), BLK as i64);
            }
            Ok(())
        }
        Op::Write => (0..cnt as u64).try_for_each(|i| {
            let mut b = [0; BLK];
            let src = buf.wrapping_add(i as usize * BLK);
            crate::api::MemCpy(b.as_mut_ptr(), src, BLK as i64);
            j.write(blk as u64 + i, &b, commit_io(bd))
        }),
    };
    let pending = j.recovery_pending();
    Some(r.map_err(|e| match e {
        // A block outside the drive: blocks of this request before it may be held; they
        // stay, with the journal, and are committed or not with the rest of the call.
        journal::Error::Outside => Throw::Drv,
        e => {
            if !pending {
                *slot = None;
            }
            fail(bd, e, pending)
        }
    }))
}

/// Makes what the disk call wrote durable on every journaled device. Called at the end of
/// every disk call; the first failure is returned after all devices were tried.
pub fn commit() -> Result<(), Throw> {
    let mut res = Ok(());
    for slot in devs().iter_mut() {
        let Some((bd, j)) = slot else { continue };
        let bd = *bd;
        if !j.recovery_pending()
            && let Err(e) = j.commit(commit_io(bd))
        {
            let pending = j.recovery_pending();
            if !pending {
                *slot = None;
            }
            res = res.and(Err(fail(bd, e, pending)));
        }
    }
    res
}

/// A local install and its checkpoint must fit one journal transaction.
pub fn begin_install(bd: *mut CBlkDev, required: usize) -> bool {
    reserve_files(bd, required) == Some(true)
}

/// Call 40 also works on live RAM, where there is no journal to reserve.
pub(crate) fn reserve_files(bd: *mut CBlkDev, required: usize) -> Option<bool> {
    devs()
        .iter_mut()
        .flatten()
        .find(|(d, _)| *d == bd)
        .map(|(_, j)| j.begin_single(required))
}

pub enum Install {
    Expired,
    Published,
    RecoveryPending,
}

pub fn commit_install(bd: *mut CBlkDev, valid: impl FnOnce() -> bool) -> Result<Install, Throw> {
    let slot = devs()
        .iter_mut()
        .find(|s| s.as_ref().is_some_and(|(d, _)| *d == bd))
        .ok_or(Throw::Drv)?;
    let (_, j) = slot.as_mut().ok_or(Throw::Drv)?;
    let io = commit_io(bd);
    #[cfg(x4_publication_test)]
    let io = {
        // The first home write fails after the durable header. No further
        // device writes are allowed until the normal kernel replays it.
        let mut io = io;
        let mut flushes = 0;
        move |r: Io<'_>| {
            if flushes == 2 && matches!(r, Io::Write(..)) {
                log!("test: install home write failed after header flush");
                return Err(Throw::BlkDev);
            }
            flushes += usize::from(matches!(r, Io::Flush));
            io(r)
        }
    };
    match j.commit_if(io, valid) {
        Ok(false) => Ok(Install::Expired),
        Ok(true) => Ok(Install::Published),
        Err(e) => {
            let pending = j.recovery_pending();
            if !pending {
                *slot = None;
            }
            let error = fail(bd, e, pending);
            if pending {
                Ok(Install::RecoveryPending)
            } else {
                Err(error)
            }
        }
    }
}

/// Discards, instead of committing, what a failed disk call of the modern file service wrote
/// (AD7), and makes each such device's drives read-only for the boot: the disk keeps its state
/// from before the call, and the in-memory RedSea structures, which may hold the call's
/// half-made changes, write nothing more. The next mount decides from the disk alone.
pub fn abandon() {
    for slot in devs().iter_mut() {
        if let Some((bd, j)) = slot
            && !j.recovery_pending()
            && !j.abort_empty()
        {
            log!("journal: a failed call's writes are discarded; drive read-only for this boot");
            ramdisk::read_only(*bd);
            *slot = None;
        }
    }
}

/// Commits what `bd`'s journal still holds, then drops it: the device is being deleted.
pub fn forget(bd: *mut CBlkDev) {
    for slot in devs().iter_mut() {
        if let Some((b, j)) = slot
            && *b == bd
        {
            if !j.recovery_pending()
                && let Err(e) = j.commit(commit_io(bd))
            {
                log!("journal: {e:?} at device deletion; the next mount decides");
            }
            *slot = None;
        }
    }
}
