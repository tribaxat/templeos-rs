//! The NVMe driver (docs/P7-DMA-Integration.md, docs/P7-NVMe-Host-Logic.md): one
//! mounted controller (live installer targets stay unmounted), namespace 1,
//! one admin and one I/O queue pair per controller, polled completions, one
//! command at a time through a driver-owned bounce buffer. Its disk appears to HolyC as a
//! `BDT_ATA` device on letters C to L whose RedSea partitions `klib::dsk::gpt_drvs_add`
//! mounts; `klib::dsk` sends that device's blocks here through [`io`]. Namespace 2, when
//! present, is the read-only AD17 SDK volume, a second device mounted as drive `L`.
//!
//! Admission ("Admission" in P7-DMA-Integration.md): no route proves that a firmware
//! driver has stopped a controller, so a controller is refused before any unsafe PCI call,
//! except through the development route for QEMU's own NVMe model (1b36:0010) in a kernel
//! built with `KERNEL_NVME=qemu`. That route rests on QEMU's Controller Reset, which drains
//! and cancels every command before `CSTS.RDY` clears, and on OVMF leaving no command
//! outstanding at `ExitBootServices`. Hardware is always refused.
//!
//! Waits poll with an HPET deadline and a frozen-clock watchdog ([`wait`]) and do not
//! yield: `klib::dsk` runs with interrupts off and has no locks, so a yield in the
//! middle of a disk function would let another task into it. A failure takes the
//! controller offline for the boot, clears bus mastering, and keeps every page it could
//! reach owned, never reused: quarantine.
use crate::{dma, iommu_probe, log, pci, ramdisk, timer};
use core::sync::atomic::{AtomicBool, Ordering};
use klib::blk;
use klib::dma::Owner;
use klib::dsk::{self, Op, Throw};
use klib::hc::*;
use klib::journal::Io;
use klib::nvme::{self as n, Cap, Cqe, Ctrl, Ns, Queue, Sqe};
use klib::pci::{Bdf, Controller};

/// DMA pages: admin SQ and CQ, Identify, I/O SQ and CQ, PRP list, then the bounce buffer.
const PAGES: usize = Owner::Nvme.cap();
const ASQ: usize = 0;
const ACQ: usize = 1;
const IDENT: usize = 2;
const IOSQ: usize = 3;
const IOCQ: usize = 4;
const PRP: usize = 5;
const BOUNCE: usize = 6;
// Each controller needs its own queues and at least one bounce page.
const LIVE_TARGETS: usize = PAGES / (BOUNCE + 1);
/// QEMU's NVMe model: Red Hat's vendor ID and device 0x0010.
const QEMU_NVME: (u16, u16) = (0x1b36, 0x0010);

struct Nvme {
    dev: pci::Device,
    bdf: Bdf,
    regs: *mut u8,
    cap: Cap,
    mem: dma::Region,
    admin: Queue,
    io: Queue,
    ctrl: Ctrl,
    ns: Ns,
    /// Namespace [`SDK_NSID`], the AD17 SDK volume (docs/AD17-SDK.md), when present.
    sdk: Option<Ns>,
    offline: bool,
    /// Its own VT-d domain in a confined build (#760): the queue pages stay mapped, every
    /// other page only while its command runs.
    dma: Option<iommu_probe::Storage>,
}

/// A mapped controller between `attach` and `start`.
// SAFETY of the statics: CPU0 alone touches them, `attach` before any task runs, `start`
// at boot or on the live supervisor's load stack under the disk lock, and
// `io` inside `klib::dsk` calls with interrupts off.
type Mapping = (pci::Device, Bdf, *mut u8, usize, bool);
static mut ATTACHED: alloc::vec::Vec<Mapping> = alloc::vec::Vec::new();
// Live controllers never enter the mounted device or journal paths.
static mut TARGETS: alloc::vec::Vec<Nvme> = alloc::vec::Vec::new();
static mut NVME: Option<Nvme> = None;
/// The `BDT_ATA` device of the namespace: [`io`] serves this one only.
static mut BD: *mut CBlkDev = core::ptr::null_mut();
const DATA_NSID: u32 = 1;
/// The `BDT_ATA` device of the SDK namespace, read-only and without a journal.
static mut SDK_BD: *mut CBlkDev = core::ptr::null_mut();
/// The SDK volume is namespace 2 of the same controller, mounted as drive `L`, the last
/// letter of the ATA devices, so namespace 1 keeps `C` to `K`: nine RedSea partitions.
const SDK_NSID: u32 = 2;
pub const SDK_LET: u8 = b'L';

/// Finds the controller with the read-only scan and, when admitted, claims, probes and
/// maps BAR0 with memory decoding on and bus mastering off. Runs before the APs start:
/// a mapping changes the page tables, which only CPU0 may use then.
pub fn attach(boot: &crate::boot::BootInfo) {
    if boot.live && boot.install.efi.is_none() {
        log!("nvme: skipped for live session");
        return;
    }
    let functions = match pci::scan() {
        Ok(f) => f,
        Err(e) => {
            log!("nvme: PCI scan failed: {e:?}");
            return;
        }
    };
    let mut nvme = functions
        .iter()
        .filter(|f| f.header.controller() == Some(Controller::Nvme));
    let Some(f) = nvme.next() else {
        log!("nvme: none");
        return;
    };
    attach_one(boot, f);
    for (i, other) in nvme.enumerate() {
        if boot.live && i + 1 < LIVE_TARGETS {
            attach_one(boot, other);
        } else if boot.live {
            log!("nvme: live disk list full");
            break;
        } else {
            log!("nvme: ignored, one controller only bdf={:?}", other.bdf);
        }
    }
}

fn attach_one(boot: &crate::boot::BootInfo, f: &klib::pci::Function) {
    let qemu = (f.header.vendor, f.header.device) == QEMU_NVME;
    if option_env!("KERNEL_NVME") != Some("qemu") || !qemu {
        log!(
            "nvme: refused, firmware quiescence unproven bdf={:?} cmd={:#06x}",
            f.bdf,
            f.header.command
        );
        return;
    }
    log!(
        "nvme: admitted by the QEMU development route bdf={:?} cmd={:#06x}",
        f.bdf,
        f.header.command
    );
    // SAFETY: the development route above: QEMU's controller has no command outstanding
    // after `ExitBootServices`, nothing in this kernel has used it, and its reset in
    // `start` ends whatever the firmware left before any page of ours is published.
    let mapped = unsafe {
        pci::Device::claim(f.bdf).and_then(|mut dev| {
            let bar = *dev
                .probe_bars()?
                .iter()
                .find(|b| b.index == 0 && b.kind != klib::pci::BarKind::Io)
                .ok_or(pci::Error::Config(klib::pci::Error::InvalidBar))?;
            log!("nvme: BAR0 {:#x} size {:#x}", bar.base, bar.size);
            let regs = dev.map_bar(0, boot)?;
            dev.enable_decode()?;
            Ok((dev, regs, bar.size as usize))
        })
    };
    match mapped {
        Ok((dev, regs, len)) => {
            // SAFETY: see the statics.
            unsafe { (*(&raw mut ATTACHED)).push((dev, f.bdf, regs, len, boot.live)) };
        }
        Err(e) => log!("nvme: attach failed: {e:?}"),
    }
}

/// Consume pending mappings once. Live targets skip all partition and mount logic.
pub fn start() {
    // SAFETY: see the statics.
    let mappings = unsafe { (&raw mut ATTACHED).replace(alloc::vec::Vec::new()) };
    let pages = PAGES / mappings.len().max(1);
    for mapping in mappings {
        start_one(mapping, pages);
    }
}

fn start_one((dev, bdf, regs, len, live): Mapping, pages: usize) {
    let mut d = match init(dev, bdf, regs, len, pages) {
        Ok(d) => d,
        Err((mut dev, e)) => {
            log!("nvme: init failed: {e}; offline");
            if dev.disable_master().is_err() {
                let _ = dev.disable();
            }
            return;
        }
    };
    let (c, ns) = (&d.ctrl, d.ns);
    log!(
        "nvme: sn={} mn={} mdts max={} nn={} vwc={} ns1 blocks={} blk={}",
        c.serial,
        c.model,
        c.max_transfer,
        c.namespaces,
        u8::from(c.volatile_cache),
        ns.blocks,
        ns.blk_size
    );
    if live {
        // SAFETY: still single-threaded on CPU0. Never inspect partition metadata.
        unsafe { (*(&raw mut TARGETS)).push(d) };
        BLANK.store(true, Ordering::Relaxed);
        return;
    }
    let dev = ns.dev(false);
    // `CBlkDev.max_blk` is an I64.
    let found = if ns.blocks > i64::MAX as u64 {
        Err(blk::Error::Unsupported)
    } else {
        Ok(())
    }
    .and_then(|()| {
        blk::drives(&dev, |lba, buf| {
            d.rw(false, lba, buf.len() / ns.blk_size, buf.as_mut_ptr())
                .is_ok()
        })
    });
    let fail = d.offline;
    // SAFETY: see the statics.
    unsafe { (&raw mut NVME).write(Some(d)) };
    mount_sdk();
    let mut drives = match found {
        Ok(ds) => {
            for d in &ds {
                log!(
                    "nvme: partition {} at {} size {} {:?} read_only={}",
                    d.index,
                    d.offset,
                    d.size,
                    d.fs,
                    d.read_only
                );
            }
            ds
        }
        Err(e) => {
            log!("nvme: no drives: {e:?}");
            if !fail && e == blk::Error::Gpt(klib::gpt::Error::NoMbr) {
                // No MBR signature in LBA 0: a blank disk, kept online for the installer.
                log!("nvme: blank disk kept for the installer");
                BLANK.store(true, Ordering::Relaxed);
            } else if !fail && !sdk_mounted() {
                // Nothing can use the controller: stop it mastering.
                // SAFETY: see the statics.
                if let Some(d) = unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut) {
                    d.go_offline();
                }
            }
            return;
        }
    };
    let mounted = x86_64::instructions::interrupts::without_interrupts(|| {
        let cx = ramdisk::cx();
        // SAFETY: Adam's context with the mounted boot drive; the slot is set up as
        // `blk_dev_next_free_slot` leaves it, with the namespace's size.
        unsafe {
            let bd = dsk::blk_dev_next_free_slot(&cx, b'C', BDT_ATA)?;
            (*bd).max_blk = ns.blocks as i64 - 1;
            (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
            (&raw mut BD).write(bd);
            crate::journal::attach(bd, &mut drives);
            dsk::gpt_drvs_add(&cx, bd, &drives)
        }
    });
    match mounted {
        Ok(k) if k > 0 => {
            log!("nvme: {} of {} partitions mounted", k, drives.len());
            if let Some(f) = FAULT.filter(|f| !same(f, "sdkwrite")) {
                log!("nvme: fault {f} armed for the next I/O command");
                ARMED.store(true, Ordering::Relaxed);
            }
        }
        r => {
            log!("nvme: no drive mounted: {r:?}");
            // An unmountable device would stay in its slot with nothing to serve.
            // SAFETY: see the statics; BlkDevDel forgets it first.
            x86_64::instructions::interrupts::without_interrupts(|| unsafe {
                let bd = (&raw const BD).read();
                if !bd.is_null() {
                    crate::api::BlkDevDel(bd);
                }
            });
            // SAFETY: see the statics.
            if let Some(d) = unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut)
                && !sdk_mounted()
            {
                d.go_offline();
            }
        }
    }
}

/// Whether drive `L` serves the SDK namespace, which keeps the controller in use.
pub fn sdk_mounted() -> bool {
    // SAFETY: see the statics.
    !unsafe { (&raw const SDK_BD).read() }.is_null()
}

/// Firmware can restore a missing GPT copy from a survivor that omits
/// the journal. AD8 already used DATA_TYPE before AD19 added state and slots.
fn sdk_layout(gpt: &klib::gpt::Gpt) -> bool {
    use klib::{
        install::DATA_TYPE,
        journal::TYPE as JOURNAL_TYPE,
        update::{SLOT_TYPE, STATE_TYPE},
    };
    if gpt.degraded {
        log!("nvme: sdk: degraded GPT refused");
        return false;
    }
    let journals = gpt
        .parts
        .iter()
        .filter(|p| p.type_guid == JOURNAL_TYPE)
        .count();
    if journals > 1 {
        log!("nvme: sdk: multiple journals refused");
        return false;
    }
    if journals == 0
        && gpt
            .parts
            .iter()
            .any(|p| matches!(p.type_guid, DATA_TYPE | STATE_TYPE | SLOT_TYPE))
    {
        log!("nvme: sdk: installed volume missing journal");
        return false;
    }
    true
}

/// Mounts the SDK namespace from [`SDK_LET`] only after read-only journal admission.
/// A write is refused by the drives' bounds and again by `rw_ns`.
fn mount_sdk() {
    // SAFETY: see the statics.
    let Some(d) = unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut) else {
        return;
    };
    let Some(ns) = d.sdk.filter(|_| !d.offline) else {
        return;
    };
    log!(
        "nvme: ns{SDK_NSID} blocks={} blk={}",
        ns.blocks,
        ns.blk_size
    );
    let found = if ns.blocks > i64::MAX as u64 {
        Err(blk::Error::Unsupported)
    } else {
        blk::drives_if(
            &ns.dev(true),
            |lba, buf| {
                d.rw_ns(
                    SDK_NSID,
                    false,
                    lba,
                    buf.len() / ns.blk_size,
                    buf.as_mut_ptr(),
                )
                .is_ok()
            },
            sdk_layout,
        )
    };
    let mut drives = match found {
        Ok(ds) => ds,
        Err(e) => {
            log!("nvme: sdk: no drives: {e:?}");
            return;
        }
    };
    let mounted = x86_64::instructions::interrupts::without_interrupts(|| {
        let cx = ramdisk::cx();
        // SAFETY: as for namespace 1 in `start`.
        unsafe {
            let bd = dsk::blk_dev_next_free_slot(&cx, SDK_LET, BDT_ATA)?;
            (*bd).max_blk = ns.blocks as i64 - 1;
            (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
            (&raw mut SDK_BD).write(bd);
            // All partitions are now read-only, so admission cannot replay.
            crate::journal::attach(bd, &mut drives);
            dsk::gpt_drvs_add(&cx, bd, &drives)
        }
    });
    match mounted {
        Ok(k) if k > 0 => {
            log!(
                "nvme: sdk: {k} of {} partitions mounted read-only",
                drives.len()
            );
            if FAULT.is_some_and(|f| same(f, "sdkwrite")) {
                // Past every bound of `klib::dsk`: only `rw_ns` stands between this and LBA 0.
                let mut b = [0u8; 512];
                // SAFETY: reacquire after the mount's calls through device_io.
                let Some(d) = unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut) else {
                    return;
                };
                let r = d.rw_ns(SDK_NSID, true, 0, 1, b.as_mut_ptr());
                log!("nvme: sdk: injected write of lba 0: {r:?}");
            }
        }
        r => {
            log!("nvme: sdk: no drive mounted: {r:?}");
            // SAFETY: see the statics; BlkDevDel forgets it first.
            x86_64::instructions::interrupts::without_interrupts(|| unsafe {
                let bd = (&raw const SDK_BD).read();
                if !bd.is_null() {
                    crate::api::BlkDevDel(bd);
                }
            });
        }
    }
}

/// A `KERNEL_NVME=qemu` build: the only one that admits a controller, so the only one
/// with an installer (docs/P7-Install.md).
pub const INSTALL: bool = match option_env!("KERNEL_NVME") {
    Some(v) => same(v, "qemu"),
    None => false,
};

/// One attempt per boot on unmounted targets. Always reread LBA 0 before writing.
static BLANK: AtomicBool = AtomicBool::new(false);

/// The model string of QEMU's NVMe device (`hw/nvme/ctrl.c`).
const QEMU_MODEL: &str = "QEMU NVMe Ctrl";

/// The blocks of the blank disk the installer may write: QEMU's model with 512-byte
/// blocks, online, LBA 0 all zero. The caller holds the disk lock on CPU0 with interrupts off.
pub fn blank(index: usize) -> Result<u64, &'static str> {
    if !BLANK.load(Ordering::Relaxed) {
        return Err("no blank NVMe disk admitted by the QEMU development route");
    }
    target(index, check_blank).ok_or("no blank NVMe disk admitted by the QEMU development route")?
}

fn target<T>(index: usize, f: impl FnOnce(&mut Nvme) -> T) -> Option<T> {
    // SAFETY: CPU0 under the disk lock. No reference escapes the operation.
    unsafe {
        let live = &mut *(&raw mut TARGETS);
        if live.is_empty() && index == 0 {
            (*(&raw mut NVME)).as_mut().map(f)
        } else {
            live.get_mut(index).map(f)
        }
    }
}

pub fn describe(index: usize) -> Option<alloc::string::String> {
    target(index, |d| {
        let status = match check_blank(d) {
            Ok(_) => "blank",
            Err("LBA 0 is not all zero") => "not blank",
            Err(_) => "unavailable",
        };
        alloc::format!(
            "{}  {}  {} MiB  {}",
            index + 1,
            d.ctrl.model.replace('$', "?"),
            d.ns.blocks.saturating_mul(d.ns.blk_size as u64) >> 20,
            status
        )
    })
}

fn check_blank(d: &mut Nvme) -> Result<u64, &'static str> {
    if !d.offline {
        let mut lba0 = [0u8; 512];
        if !d.ctrl.model.starts_with(QEMU_MODEL) {
            Err("the disk is not QEMU's NVMe model")
        } else if d.ns.blk_size != 512 {
            Err("the disk's blocks are not 512 bytes")
        } else if d.rw(false, 0, 1, lba0.as_mut_ptr()).is_err() {
            Err("LBA 0 cannot be read")
        } else if lba0.iter().any(|&b| b != 0) {
            // Even a partial MBR without a signature makes the disk occupied.
            Err("LBA 0 is not all zero")
        } else {
            Ok(d.ns.blocks)
        }
    } else {
        Err("no blank NVMe disk admitted by the QEMU development route")
    }
}

/// Ends the blank state: one install attempt a boot.
pub fn take_blank() -> bool {
    BLANK.swap(false, Ordering::Relaxed)
}

/// Writes whole blocks to the disk [`blank`] admitted, then, with `flush`, flushes. Same
/// caller contract as [`blank`]; a failure is handled as for any other command.
pub fn install_write(index: usize, lba: u64, buf: &[u8], flush: bool) -> Result<(), &'static str> {
    target(index, |d| {
        if !buf.is_empty() {
            // `rw` only reads `buf` for a write.
            d.rw(true, lba, buf.len() / 512, buf.as_ptr().cast_mut())
                .map_err(|_| "write failed")?;
        }
        if flush {
            d.flush().map_err(|_| "flush failed")?;
        }
        Ok(())
    })
    .ok_or("no NVMe controller")?
}

/// AD19 (docs/AD19-Update.md "Hand-over to the kernel"): runs `f` with block I/O on the
/// disk when it is QEMU's model with 512-byte blocks, its GPT's disk GUID is `disk` and it has
/// exactly the layout. Writes outside the boot-state partition and, when `slot` names one, that
/// slot's partition are refused. Same caller contract as [`blank`]; only a `KERNEL_NVME=qemu`
/// build admits a controller at all (D16).
pub fn update_io<T>(
    disk: &[u8; 16],
    slot: Option<u8>,
    f: impl FnOnce(&mut dyn FnMut(Io) -> Result<(), ()>) -> T,
) -> Result<T, &'static str> {
    use klib::install::STATE_START;
    use klib::update::{SLOT_BLKS, SLOTS, STATE_BLKS, within};
    // SAFETY: see the statics.
    let d = unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut);
    let Some(d) = d.filter(|d| !d.offline) else {
        return Err("no NVMe disk is online");
    };
    if !d.ctrl.model.starts_with(QEMU_MODEL) || d.ns.blk_size != 512 {
        return Err("the NVMe disk is not QEMU's model with 512-byte blocks");
    }
    let last = d.ns.blocks.checked_sub(1).ok_or("the NVMe disk is empty")?;
    let g = klib::gpt::parse(512, last, |l, b| {
        d.rw(false, l, b.len() / 512, b.as_mut_ptr()).is_ok()
    })
    .map_err(|_| "the NVMe disk has no valid GPT")?;
    if g.disk_guid != *disk {
        return Err("the NVMe disk is not the hand-over's disk");
    }
    klib::update::layout_ok(&g, last)?;
    let slot = slot.and_then(|s| SLOTS.get(usize::from(s))).copied();
    let mut io = |r: Io| match r {
        // A partial block would be read short, leaving the tail of `b` as it was.
        Io::Read(_, b) if !b.len().is_multiple_of(512) => Err(()),
        Io::Read(l, b) => d
            .rw(false, l, b.len() / 512, b.as_mut_ptr())
            .map_err(|_| ()),
        Io::Write(l, b)
            if within(l, b.len(), STATE_START, STATE_BLKS)
                || slot.is_some_and(|a| within(l, b.len(), a, SLOT_BLKS)) =>
        {
            // `rw` only reads `b` for a write.
            d.rw(true, l, b.len() / 512, b.as_ptr().cast_mut())
                .map_err(|_| ())
        }
        Io::Flush => d.flush().map_err(|_| ()),
        Io::Write(..) => Err(()),
    };
    Ok(f(&mut io))
}

/// Check C against the firmware choice before the AD19 read-only layout check.
///
/// # Safety
/// CPU0 holds the disk lock, with no outstanding controller references.
/// The caller keeps that lock through the settings transaction.
pub unsafe fn display_target(
    admitted: Option<desktop::display::DisplayDisk>,
    drive_c: *mut CBlkDev,
) -> Result<(), Throw> {
    // SAFETY: the lock excludes mounting, detaching and concurrent I/O.
    // No controller reference crosses update_io. Reject a missing or SDK binding.
    let mounted = unsafe {
        let bd = (&raw const BD).read();
        let d = (&raw const NVME).as_ref().and_then(Option::as_ref);
        d.filter(|d| !d.offline && !bd.is_null() && bd != (&raw const SDK_BD).read())
            .map(|d| {
                (
                    desktop::display::Namespace {
                        controller: d.bdf,
                        nsid: DATA_NSID,
                    },
                    bd,
                )
            })
    };
    let guid = desktop::display::save_guid(admitted, mounted, drive_c).ok_or(Throw::Drv)?;
    update_io(&guid, None, |_| ()).map_err(|_| Throw::Drv)
}

/// Called by `BlkDevDel`: a deleted device is no longer the NVMe disk, so a later device
/// in the same slot is never served.
pub fn forget(bd: *mut CBlkDev) {
    // SAFETY: see the statics; a pointer compare and a write on CPU0.
    unsafe {
        for p in [&raw mut BD, &raw mut SDK_BD] {
            if !bd.is_null() && p.read() == bd {
                p.write(core::ptr::null_mut());
            }
        }
    }
}

/// Development fault injection (`KERNEL_NVME_FAULT`, read at build time, debug builds
/// only): the first I/O command after the drives are mounted gets one fault, so a boot
/// can show each failure path. `timeout` and `frozen` never ring the doorbell, `frozen`
/// also freezes the clock the wait reads; `slow` rings it only in the second wait, so the
/// command completes late (I99); `cid` alters the completion's command
/// identifier; `status` names a namespace that does not exist, so the device answers
/// with an error status; `offline` takes the controller offline before the command.
/// `sdkwrite` arms nothing: once the SDK namespace is mounted, it writes block 0 of it
/// through `rw_ns` directly, which must refuse (docs/AD17-SDK.md).
const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_NVME_FAULT")
} else {
    None
};
const FAULTS: [&str; 8] = [
    "timeout", "frozen", "slow", "cid", "status", "offline", "sdkwrite", "forge",
];

pub const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && a.len() == b.len() && a[i] == b[i] {
        i += 1;
    }
    a.len() == b.len() && i == a.len()
}

// An unknown `KERNEL_NVME_FAULT` fails a debug build instead of injecting nothing.
const _: () = if let Some(f) = FAULT {
    let mut i = 0;
    while i < FAULTS.len() && !same(f, FAULTS[i]) {
        i += 1;
    }
    assert!(i < FAULTS.len(), "unknown KERNEL_NVME_FAULT");
};

/// Set once the drives are mounted; the next I/O command takes [`FAULT`].
static ARMED: AtomicBool = AtomicBool::new(false);
/// Set while an injected `frozen` fault makes `wait` read a stopped clock.
static FREEZE: AtomicBool = AtomicBool::new(false);

/// The fault for this command, once. `forge` waits for a read, so no forged write reaches
/// the disk.
fn fault(admin: bool, read: bool) -> Option<&'static str> {
    // Constant-folded away without a fault, so release builds never touch ARMED.
    let f = FAULT?;
    (!admin && (read || !same(f, "forge")) && ARMED.swap(false, Ordering::Relaxed)).then_some(f)
}

/// The error of a completion with a non-success status: the queues stay consistent.
const STATUS: &str = "command failed";

/// A failed start: the claimed function and the reason. Its pages, if any, are quarantined.
type Fail = (pci::Device, &'static str);

fn r32(regs: *mut u8, off: usize) -> u32 {
    // SAFETY: `off` is a register below 0x1000 or a doorbell that `Cap::doorbell` checked
    // against the BAR, which `map_bar` mapped strong UC.
    unsafe { regs.add(off).cast::<u32>().read_volatile() }
}

fn w32(regs: *mut u8, off: usize, v: u32) {
    // SAFETY: as `r32`.
    unsafe { regs.add(off).cast::<u32>().write_volatile(v) }
}

/// A 64-bit register as two 32-bit halves, low then high.
fn r64(regs: *mut u8, off: usize) -> u64 {
    u64::from(r32(regs, off)) | u64::from(r32(regs, off + 4)) << 32
}

fn w64(regs: *mut u8, off: usize, v: u64) {
    w32(regs, off, v as u32);
    w32(regs, off + 4, (v >> 32) as u32);
}

/// Consecutive identical HPET readings that mean a stopped clock. The HPET runs at 10 MHz
/// or more (HPET 1.0a, 2.3.9.1), so two polls, each with an HPET read, see the same value
/// only within one tick of at most 100 ns; a million in a row cannot happen on a running
/// counter, so this never shortens a deadline.
const FROZEN: u32 = 1_000_000;

/// The error of a wait that reached its deadline.
const TIMED_OUT: &str = "command timed out";

/// Polls `ready` until it is true, for up to `us` of HPET time. A frozen clock fails the
/// wait instead of making it last forever.
fn wait(us: u32, mut ready: impl FnMut() -> bool) -> Result<(), &'static str> {
    let end = timer::hpet_after(i64::from(us));
    let (mut last, mut same) = (timer::hpet(), 0);
    loop {
        if ready() {
            return Ok(());
        }
        let now = if FREEZE.load(Ordering::Relaxed) {
            last
        } else {
            timer::hpet()
        };
        if now >= end {
            return Err(TIMED_OUT);
        }
        if now != last {
            (last, same) = (now, 0);
        } else if same == FROZEN {
            log!("nvme: the HPET is frozen");
            return Err("the HPET is frozen");
        } else {
            same += 1;
        }
        core::hint::spin_loop();
    }
}

/// Waits up to `ms` for `ready(CSTS)` to read `rdy`. A fatal status, a vanished
/// function, a frozen clock or the deadline fails.
fn wait_rdy(regs: *mut u8, rdy: bool, ms: u32) -> Result<(), &'static str> {
    let mut seen = Ok(false);
    let ok = wait(ms.saturating_mul(1000), || {
        seen = n::ready(r32(regs, n::REG_CSTS));
        seen != Ok(!rdy)
    })
    .is_ok();
    match seen {
        Ok(r) if ok && r == rdy => Ok(()),
        Err(n::Error::Fault) => Err("CSTS.CFS"),
        Err(_) => Err("register reads all ones"),
        _ => Err("CSTS.RDY wait timed out"),
    }
}

/// The controller up to an enabled admin queue, Identify and the I/O queue pair. The
/// state table and stop proof are those of P7-DMA-Integration.md.
fn init(dev: pci::Device, bdf: Bdf, regs: *mut u8, len: usize, pages: usize) -> Result<Nvme, Fail> {
    let mut dev = dev;
    let fail = |dev, e| Err((dev, e));
    let cap = match Cap::decode(r64(regs, n::REG_CAP)) {
        Ok(c) if c.doorbell(1, true, len).is_ok() => c,
        Ok(_) => return fail(dev, "BAR0 too small for the I/O doorbells"),
        Err(_) => return fail(dev, "CAP refused"),
    };
    if n::version(r32(regs, n::REG_VS)).is_err() {
        return fail(dev, "VS refused");
    }
    let (cc, csts) = (r32(regs, n::REG_CC), r32(regs, n::REG_CSTS));
    log!(
        "nvme: cap={:#x} cc={cc:#x} csts={csts:#x}",
        r64(regs, n::REG_CAP)
    );
    if csts == u32::MAX || (csts >> 2) & 3 != 0 {
        return fail(dev, "shutdown state or all ones");
    }
    // Bring the controller to EN=0, RDY=0. Clearing EN while EN=1 and RDY=0 is undefined
    // (NVMe 2.0a Figure 46), so an enable in progress is waited out first.
    let ms = cap.ready_ms();
    let stop = if cc & 1 != 0 {
        wait_rdy(regs, true, ms).and_then(|()| {
            w32(regs, n::REG_CC, cc & !1);
            wait_rdy(regs, false, ms)
        })
    } else {
        wait_rdy(regs, false, ms)
    };
    if let Err(e) = stop {
        return fail(dev, e);
    }
    let Ok(entries) = cap.entries(n::MAX_ENTRIES) else {
        return fail(dev, "MQES refused");
    };
    let Ok(aqa) = n::aqa(entries, entries) else {
        return fail(dev, "AQA refused");
    };
    let Ok(mem) = dma::alloc(Owner::Nvme, pages) else {
        return fail(dev, "no DMA memory");
    };
    let base = mem.phys();
    let page = move |i: usize| base + (i * n::PAGE) as u64;
    // #760: the controller's own domain, holding only the queues, before it may master.
    let confined = iommu_probe::Storage::attach("nvme", bdf).and_then(|c| {
        if let Some(c) = &c {
            c.map(&[page(ASQ), page(ACQ), page(IOSQ), page(IOCQ)])?;
        }
        Ok(c)
    });
    let dma = match confined {
        Ok(c) => c,
        Err(e) => {
            log!("nvme: refused without its IOMMU domain: {e}");
            return fail(dev, "storage unconfined");
        }
    };
    w32(regs, n::REG_AQA, aqa);
    w64(regs, n::REG_ASQ, page(ASQ));
    w64(regs, n::REG_ACQ, page(ACQ));
    // SAFETY: decoding is on, the admin queue registers hold owned, zeroed DMA pages, and
    // the controller is disabled; every address it is given later lies in `mem`.
    if let Err(e) = unsafe { dev.enable_master() } {
        log!("nvme: enable_master: {e:?}");
        return fail(dev, "bus mastering refused");
    }
    w32(regs, n::REG_CC, n::CC_ENABLE);
    // From here a failure drops `mem`, which quarantines it: EN=1 with RDY=0 has no legal
    // stop, and no stop is attempted after a later failure either.
    if let Err(e) = wait_rdy(regs, true, ms) {
        return fail(dev, e);
    }
    let (Ok(admin), Ok(io)) = (Queue::new(0, entries), Queue::new(1, entries)) else {
        return fail(dev, "queue size refused");
    };
    let mut d = Nvme {
        dev,
        bdf,
        regs,
        cap,
        mem,
        admin,
        io,
        ctrl: Ctrl {
            serial: Default::default(),
            model: Default::default(),
            firmware: Default::default(),
            max_transfer: n::PAGE,
            namespaces: 0,
            volatile_cache: false,
        },
        ns: Ns {
            blocks: 0,
            blk_size: 512,
        },
        sdk: None,
        offline: false,
        dma,
    };
    let ident = page(IDENT);
    let steps = (|| {
        d.cmd(true, false, &[ident], |cid| {
            Sqe::identify(cid, 0, n::CNS_CONTROLLER, ident)
        })?;
        d.ctrl =
            n::identify_ctrl(d.page_bytes(IDENT)).map_err(|_| "Identify Controller refused")?;
        if d.ctrl.namespaces >= SDK_NSID {
            // An inactive namespace reads as zeros, which `identify_ns` refuses.
            match d.cmd(true, false, &[ident], |cid| {
                Sqe::identify(cid, SDK_NSID, n::CNS_NAMESPACE, ident)
            }) {
                Ok(_) => d.sdk = n::identify_ns(d.page_bytes(IDENT)).ok(),
                Err(STATUS) => {}
                Err(e) => return Err(e),
            }
        }
        d.cmd(true, false, &[ident], |cid| {
            Sqe::identify(cid, DATA_NSID, n::CNS_NAMESPACE, ident)
        })?;
        d.ns = n::identify_ns(d.page_bytes(IDENT)).map_err(|_| "Identify Namespace refused")?;
        let (cq, sq) = (page(IOCQ), page(IOSQ));
        d.cmd(true, false, &[], |cid| Sqe::create_cq(cid, 1, entries, cq))?;
        d.cmd(true, false, &[], |cid| {
            Sqe::create_sq(cid, 1, entries, 1, sq)
        })?;
        Ok(())
    })();
    match steps {
        Ok(()) => Ok(d),
        Err(e) => Err((d.dev, e)),
    }
}

impl Nvme {
    fn page(&self, i: usize) -> *mut u8 {
        (self.mem.phys() + (i * n::PAGE) as u64) as *mut u8
    }

    fn page_bytes(&self, i: usize) -> &[u8] {
        // SAFETY: page `i` of the owned region; the command that filled it has completed.
        unsafe { core::slice::from_raw_parts(self.page(i), n::PAGE) }
    }

    /// Runs one command to completion. A timeout or a protocol failure takes the controller
    /// offline; an error status leaves it consistent and only fails the command. In a
    /// confined build (#760) `pages`, every page the command names besides the queues, are
    /// mapped before the doorbell and cleared and invalidated after the completion, or after
    /// bus mastering went off; a fault of the controller in between fails the command.
    fn cmd(
        &mut self,
        admin: bool,
        read: bool,
        pages: &[u64],
        sqe: impl FnOnce(u16) -> Result<Sqe, n::Error>,
    ) -> Result<Cqe, &'static str> {
        if self.offline {
            return Err("offline");
        }
        let fault = fault(admin, read);
        if let Some(f) = fault {
            log!("nvme: injecting fault {f}");
        }
        if fault == Some("offline") {
            self.go_offline();
            return Err("offline");
        }
        if let Some(Err(e)) = self.dma.as_ref().map(|c| c.map(pages)) {
            log!("nvme: IOMMU map: {e}");
            self.go_offline();
            return Err(e);
        }
        // `forge`: the read's first PRP names the Identify page, which no command maps now.
        let forged = (fault == Some("forge")).then(|| self.page(IDENT) as u64);
        if let Some(p) = forged {
            let _ = iommu_probe::poison(p, n::PAGE); // a refusal shows in the check below
        }
        let r = self.cmd_once(admin, sqe, fault, forged);
        if r.is_err_and(|e| e != STATUS) {
            self.go_offline(); // bus mastering off before the leaves go
        }
        let r = match self.dma.as_ref().map(|c| c.release(pages)) {
            None | Some(Ok(())) => r,
            Some(Err(iommu_probe::FAULTED)) => r.and(Err(iommu_probe::FAULTED)),
            Some(Err(e)) => {
                log!("nvme: IOMMU release: {e}");
                self.go_offline();
                Err(e)
            }
        };
        if let Some(p) = forged {
            match iommu_probe::page_intact(p) {
                Ok(()) => log!("nvme: forged page unchanged bytes=4096 page={p:#x}"),
                Err(e) => log!("nvme: forged page {p:#x}: {e}"),
            }
        }
        r
    }

    fn cmd_once(
        &mut self,
        admin: bool,
        sqe: impl FnOnce(u16) -> Result<Sqe, n::Error>,
        fault: Option<&str>,
        forged: Option<u64>,
    ) -> Result<Cqe, &'static str> {
        let (q, sqp, cqp, qid) = if admin {
            (&mut self.admin, ASQ, ACQ, 0)
        } else {
            (&mut self.io, IOSQ, IOCQ, 1)
        };
        let s = q.submit().map_err(|_| "queue full")?;
        let mut sqe = sqe(s.cid).map_err(|_| "command refused")?;
        if fault == Some("status") {
            sqe.0[1] = 0xFFFF; // a namespace ID the controller does not have
        }
        if let Some(p) = forged {
            // PRP1, dwords 6 and 7: after the driver mapped the pages it named.
            let b = p.to_le_bytes();
            sqe.0[6] = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            sqe.0[7] = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        }
        let sq = (self.mem.phys() + (sqp * n::PAGE) as u64) as *mut u32;
        let cq = (self.mem.phys() + (cqp * n::PAGE) as u64) as *const u32;
        // SAFETY: the slot and the completion entry lie in owned queue pages: slots are
        // below the queue size, which is at most 64 entries of 64 and 16 bytes.
        unsafe {
            for (i, w) in sqe.0.iter().enumerate() {
                sq.add(usize::from(s.slot) * 16 + i).write_volatile(*w);
            }
        }
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
        let db = |cq: bool| self.cap.doorbell(qid, cq, usize::MAX).unwrap_or(0x1000);
        if !matches!(fault, Some("timeout" | "frozen" | "slow")) {
            w32(self.regs, db(false), u32::from(s.tail));
        }
        FREEZE.store(fault == Some("frozen"), Ordering::Relaxed);
        let mut got: Result<Option<(Cqe, u16)>, &'static str> = Ok(None);
        let slot = usize::from(q.cq_slot()) * 4;
        let ms = n::wait_ms(&sqe, admin);
        let mut poll = || {
            // SAFETY: the completion slot lies in the owned CQ page; dword 3 first, for
            // the phase tag, then the rest after an acquire fence.
            let b = unsafe {
                let dw3 = cq.add(slot + 3).read_volatile();
                core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Acquire);
                let w = [
                    cq.add(slot).read_volatile(),
                    cq.add(slot + 1).read_volatile(),
                    cq.add(slot + 2).read_volatile(),
                    dw3,
                ];
                let mut b = [0u8; 16];
                for (c, w) in b.as_chunks_mut::<4>().0.iter_mut().zip(w) {
                    c.copy_from_slice(&w.to_le_bytes());
                }
                b
            };
            let mut c = Cqe::decode(&b);
            if let (Ok(c), Some("cid")) = (&mut c, fault) {
                c.cid = c.cid.wrapping_add(1);
            }
            got = match c {
                Ok(c) => match q.complete(&c) {
                    Ok(None) => Ok(None),
                    Ok(Some(head)) => Ok(Some((c, head))),
                    Err(_) => Err("completion refused"),
                },
                Err(_) => Err("completion refused"),
            };
            got != Ok(None)
        };
        // A wait that reaches its deadline gets one more (I99). The command stays the same
        // submission, so a late completion is still its own, matched by `Queue::complete`;
        // the doorbell is written again with the same tail, which adds no command.
        let mut waited = wait(ms * 1000, &mut poll);
        for _ in 1..n::WAITS {
            if waited != Err(TIMED_OUT) {
                break;
            }
            log!(
                "nvme: {} opcode {:#x} cid {}: no completion in {ms} ms; waiting once more",
                if admin { "admin" } else { "I/O" },
                sqe.0[0] as u8,
                s.cid
            );
            if fault != Some("timeout") {
                w32(self.regs, db(false), u32::from(s.tail));
            }
            waited = wait(ms * 1000, &mut poll);
        }
        FREEZE.store(false, Ordering::Relaxed);
        let (c, head) = match got? {
            Some(done) => done,
            None => return Err(waited.err().unwrap_or(TIMED_OUT)),
        };
        w32(self.regs, db(true), u32::from(head));
        if c.cid != s.cid {
            return Err("completion for another command");
        }
        if !c.status.ok() {
            log!(
                "nvme: status sct={} sc={:#x} dnr={}",
                c.status.sct,
                c.status.sc,
                c.status.dnr
            );
            return Err(STATUS);
        }
        Ok(c)
    }

    fn go_offline(&mut self) {
        if !self.offline {
            self.offline = true;
            FREEZE.store(false, Ordering::Relaxed);
            if self.dev.disable_master().is_err() {
                let _ = self.dev.disable();
            }
            log!("nvme: offline; its pages stay quarantined");
        }
    }

    /// `cnt` blocks from `lba` to or from `buf`, in commands of at most `MAX_TRANSFER`
    /// bytes through the bounce buffer. Stops at the first failure.
    fn rw(&mut self, write: bool, lba: u64, cnt: usize, buf: *mut u8) -> Result<(), Throw> {
        self.rw_ns(DATA_NSID, write, lba, cnt, buf)
    }

    /// As [`Self::rw`] on namespace `nsid`: 1, or the SDK's, which refuses every write.
    fn rw_ns(
        &mut self,
        nsid: u32,
        write: bool,
        lba: u64,
        cnt: usize,
        buf: *mut u8,
    ) -> Result<(), Throw> {
        if self.offline {
            return Err(Throw::BlkDev);
        }
        let (ns, read_only) = match nsid {
            SDK_NSID => (self.sdk.ok_or(Throw::BlkDev)?, true),
            _ => (self.ns, false),
        };
        let bs = ns.blk_size;
        let total = ns
            .dev(read_only)
            .check(lba, cnt as u64, cnt.saturating_mul(bs), write)?;
        let bounce = self.page(BOUNCE);
        let (bounce_phys, prp_page) = (bounce as u64, self.page(PRP) as u64);
        let mut done = 0;
        let capacity = (self.mem.bytes() - BOUNCE * n::PAGE) / bs;
        if capacity == 0 {
            return Err(Throw::BlkDev);
        }
        let max = ns.max_blocks(&self.ctrl).min(capacity as u32);
        for (at, k) in n::chunks(lba, cnt as u64, max) {
            let bytes = k as usize * bs;
            // SAFETY: `buf` holds the request's `total` bytes as its caller says;
            // `chunks` bounds both the request offset and this controller's bounce space.
            let user = unsafe { buf.add(done) };
            if write {
                crate::api::MemCpy(bounce, user, bytes as i64);
            }
            let p = n::prp(bounce_phys, bytes, prp_page).map_err(|_| Throw::BlkDev)?;
            for (i, e) in p.list.iter().enumerate() {
                // SAFETY: at most PAGE / 8 entries, in the owned PRP list page.
                unsafe { (prp_page as *mut u64).add(i).write_volatile(*e) };
            }
            self.cmd(false, !write, &p.pages(), |cid| {
                Sqe::rw(write, cid, nsid, at, k, &p)
            })
            .map_err(|e| {
                log!(
                    "nvme: {} lba {at} x{k}: {e}",
                    if write { "write" } else { "read" }
                );
                Throw::BlkDev
            })?;
            if !write {
                crate::api::MemCpy(user, bounce, bytes as i64);
            }
            done += bytes;
        }
        debug_assert_eq!(done, total);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Throw> {
        if self.ctrl.volatile_cache {
            self.cmd(false, false, &[], |cid| Ok(Sqe::flush(cid, 1)))
                .map_err(|e| {
                    log!("nvme: flush: {e}");
                    Throw::BlkDev
                })?;
        }
        Ok(())
    }
}

/// `klib::dsk`'s hardware I/O (`dsk::Hw`) for the NVMe device.
///
/// # Safety
/// Called by `klib::dsk` with interrupts off, after its drive and range checks; `buf`
/// holds `cnt` blocks.
pub unsafe fn io(bd: *mut CBlkDev, op: Op, blk: i64, cnt: i64, buf: *mut u8) -> Result<(), Throw> {
    // SAFETY: see the statics.
    let (d, ours, sdk) = unsafe {
        (
            (&raw mut NVME).as_mut().and_then(Option::as_mut),
            (&raw const BD).read(),
            (&raw const SDK_BD).read(),
        )
    };
    let Some(d) = d.filter(|_| !bd.is_null() && (bd == ours || bd == sdk)) else {
        return Err(Throw::BlkDev);
    };
    let nsid = if bd == sdk { SDK_NSID } else { DATA_NSID };
    match op {
        // Nothing reaches the SDK's media to flush.
        Op::Flush if nsid == SDK_NSID => Ok(()),
        Op::Flush => d.flush(),
        _ if blk < 0 || cnt < 0 => Err(Throw::Drv),
        _ => d.rw_ns(nsid, op == Op::Write, blk as u64, cnt as usize, buf),
    }
}
