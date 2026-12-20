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
//! The controller logic is `klib::nvmedrv`'s, which the modern profile's driver process
//! shares (#767); this module gives it the registers, the DMA region, the HPET and the
//! VT-d domain. Waits poll with an HPET deadline and a frozen-clock watchdog and do not
//! yield: `klib::dsk` runs with interrupts off and has no locks, so a yield in the
//! middle of a disk function would let another task into it. A failure takes the
//! controller offline for the boot, clears bus mastering, and keeps every page it could
//! reach owned, never reused: quarantine.
use crate::{dma, iommu_probe, log, pci, ramdisk, timer};
use core::sync::atomic::{AtomicBool, Ordering};
use klib::blk;
use klib::blkchan::{Hello, Req};
use klib::dma::Owner;
use klib::dsk::{self, Op, Throw};
use klib::hc::*;
use klib::journal::Io;
use klib::nvme::{self as n, Ns};
use klib::nvmedrv::{self as drv, BOUNCE, Ctl, DATA_NSID, Fault, SDK_NSID};
use klib::pci::{Bdf, Controller};

#[cfg_attr(not(debug_assertions), path = "nvme/grant_off.rs")]
pub mod grant;

/// DMA pages: admin SQ and CQ, Identify, I/O SQ and CQ, PRP list, then the bounce buffer.
const PAGES: usize = Owner::Nvme.cap();
// Each controller needs its own queues and at least one bounce page.
const LIVE_TARGETS: usize = PAGES / (BOUNCE + 1);
/// QEMU's NVMe model: Red Hat's vendor ID and device 0x0010.
const QEMU_NVME: (u16, u16) = (0x1b36, 0x0010);

struct Nvme {
    dev: pci::Device,
    bdf: Bdf,
    regs: *mut u8,
    mem: dma::Region,
    /// Its own VT-d domain in a confined build (#760): the queue pages stay mapped, every
    /// other page only while its command runs.
    dma: Option<iommu_probe::Storage>,
    ctl: Ctl,
}

/// The disk of the modern profile's driver process (#767): what its hello offered. The
/// grant admitted only QEMU's model (`attach_one`).
struct Served {
    bdf: Bdf,
    ns: Ns,
    sdk: Option<Ns>,
    max: u32,
}

/// What serves the mounted disk: the kernel driver, or the driver process (`proc::storage`).
#[allow(
    clippy::large_enum_variant,
    reason = "one static disk and a few live targets, never moved after the boot"
)]
enum Disk {
    Own(Nvme),
    Proc(Served),
}

impl Disk {
    fn ns(&self) -> Ns {
        match self {
            Disk::Own(d) => d.ctl.ns,
            Disk::Proc(s) => s.ns,
        }
    }

    fn sdk(&self) -> Option<Ns> {
        match self {
            Disk::Own(d) => d.ctl.sdk,
            Disk::Proc(s) => s.sdk,
        }
    }

    fn offline(&self) -> bool {
        match self {
            Disk::Own(d) => d.ctl.offline,
            Disk::Proc(_) => false,
        }
    }

    fn model(&self) -> &str {
        match self {
            Disk::Own(d) => &d.ctl.ctrl.model,
            Disk::Proc(_) => QEMU_MODEL,
        }
    }

    fn bdf(&self) -> Bdf {
        match self {
            Disk::Own(d) => d.bdf,
            Disk::Proc(s) => s.bdf,
        }
    }

    /// Nothing can use the disk: the kernel driver stops the controller mastering; the driver
    /// process idles until the profile ends.
    fn go_offline(&mut self) {
        if let Disk::Own(d) = self {
            d.go_offline();
        }
    }

    fn rw(&mut self, write: bool, lba: u64, cnt: usize, buf: *mut u8) -> Result<(), Throw> {
        self.rw_ns(DATA_NSID, write, lba, cnt, buf)
    }

    fn rw_ns(
        &mut self,
        nsid: u32,
        write: bool,
        lba: u64,
        cnt: usize,
        buf: *mut u8,
    ) -> Result<(), Throw> {
        match self {
            Disk::Own(d) => d.rw_ns(nsid, write, lba, cnt, buf),
            Disk::Proc(s) => s.rw_ns(nsid, write, lba, cnt, buf),
        }
    }

    fn flush(&mut self) -> Result<(), Throw> {
        match self {
            Disk::Own(d) => d.flush(),
            Disk::Proc(_) => {
                let req = Req::Flush { nsid: 1 }; // DATA_NSID
                // SAFETY: as `Served::rw_ns`; a flush moves no data.
                unsafe { serve(req, core::ptr::null_mut(), 0) }
            }
        }
    }
}

impl Served {
    /// As [`Nvme::rw_ns`], through the driver process in requests of at most its `max` blocks.
    /// The bounds and the SDK's read-only rule are checked here, not left to the driver.
    fn rw_ns(
        &mut self,
        nsid: u32,
        write: bool,
        lba: u64,
        cnt: usize,
        buf: *mut u8,
    ) -> Result<(), Throw> {
        let (ns, read_only) = match nsid {
            DATA_NSID => (self.ns, false),
            SDK_NSID => (self.sdk.ok_or(Throw::BlkDev)?, true),
            _ => return Err(Throw::BlkDev),
        };
        let bs = ns.blk_size;
        let total =
            blk_dev(&ns, read_only).check(lba, cnt as u64, cnt.saturating_mul(bs), write)?;
        let mut done = 0;
        let nsid = u8::try_from(nsid).map_err(|_| Throw::BlkDev)?;
        for (at, k) in n::chunks(lba, cnt as u64, self.max) {
            let bytes = k as usize * bs;
            let (lba, blocks) = (at, k);
            let req = if write {
                Req::Write { nsid, lba, blocks }
            } else {
                Req::Read { nsid, lba, blocks }
            };
            // `chunks` keeps `done + bytes` within the request's `total` bytes.
            let at = buf.wrapping_add(done);
            // SAFETY: `buf` holds `total` bytes as its caller says, so `at` holds `bytes`;
            // `klib::dsk`'s contract holds for the upcall.
            unsafe { serve(req, at, bytes) }?;
            done += bytes;
        }
        debug_assert_eq!(done, total);
        Ok(())
    }
}

/// The block layer's view of a namespace.
fn blk_dev(ns: &Ns, read_only: bool) -> blk::Dev {
    blk::Dev {
        blk_size: ns.blk_size,
        blocks: ns.blocks,
        read_only,
    }
}

/// BAR0 of a claimed controller, before it has DMA memory.
struct Bar(*mut u8);

impl drv::Regs for Bar {
    fn r32(&mut self, off: usize) -> u32 {
        // SAFETY: `off` is a register below 0x1000 or a doorbell that `Cap::doorbell`
        // checked against the BAR, which `map_bar` mapped strong UC.
        unsafe { self.0.add(off).cast::<u32>().read_volatile() }
    }

    fn w32(&mut self, off: usize, v: u32) {
        // SAFETY: as `r32`.
        unsafe { self.0.add(off).cast::<u32>().write_volatile(v) }
    }

    fn now_us(&mut self) -> u64 {
        timer::us_since(0) as u64
    }

    fn log(&mut self, line: core::fmt::Arguments) {
        log!("{line}");
    }
}

/// The controller as `klib::nvmedrv` reaches it: BAR0, the owned DMA region, the function's
/// bus mastering and, in a confined build, its domain.
struct Hw<'a> {
    bar: Bar,
    dev: &'a mut pci::Device,
    mem: &'a dma::Region,
    dma: Option<&'a iommu_probe::Storage>,
}

impl Hw<'_> {
    /// The region's address of byte `at` when `len` bytes from it lie in the region.
    fn at(&self, at: usize, len: usize) -> Option<*mut u8> {
        (at.checked_add(len)? <= self.mem.bytes()).then(|| (self.mem.phys() + at as u64) as *mut u8)
    }
}

impl drv::Regs for Hw<'_> {
    fn r32(&mut self, off: usize) -> u32 {
        self.bar.r32(off)
    }

    fn w32(&mut self, off: usize, v: u32) {
        self.bar.w32(off, v)
    }

    fn now_us(&mut self) -> u64 {
        self.bar.now_us()
    }

    fn log(&mut self, line: core::fmt::Arguments) {
        self.bar.log(line)
    }
}

impl drv::Hw for Hw<'_> {
    fn base(&self) -> u64 {
        self.mem.phys()
    }

    fn pages(&self) -> usize {
        self.mem.bytes() / n::PAGE
    }

    fn mem32(&mut self, at: usize) -> u32 {
        // SAFETY: four bytes of the owned, identity-mapped region.
        self.at(at, 4)
            .map_or(u32::MAX, |p| unsafe { p.cast::<u32>().read_volatile() })
    }

    fn set_mem32(&mut self, at: usize, v: u32) {
        if let Some(p) = self.at(at, 4) {
            // SAFETY: as `mem32`.
            unsafe { p.cast::<u32>().write_volatile(v) }
        }
    }

    fn mem(&mut self, at: usize, out: &mut [u8]) {
        if let Some(p) = self.at(at, out.len()) {
            // SAFETY: as `mem32`; the command that filled the bytes has completed.
            unsafe { core::ptr::copy_nonoverlapping(p, out.as_mut_ptr(), out.len()) }
        }
    }

    fn enable_master(&mut self) -> Result<(), &'static str> {
        // SAFETY: decoding is on, the admin queue registers hold owned, zeroed DMA pages, and
        // the controller is disabled; every address it is given later lies in `mem`.
        unsafe { self.dev.enable_master() }.map_err(|e| {
            log!("nvme: enable_master: {e:?}");
            "bus mastering refused"
        })
    }

    fn disable_master(&mut self) {
        if self.dev.disable_master().is_err() {
            let _ = self.dev.disable();
        }
    }

    fn map(&mut self, pages: &[u64]) -> Result<(), &'static str> {
        self.dma.map_or(Ok(()), |c| c.map(pages))
    }

    fn release(&mut self, pages: &[u64]) -> Result<(), &'static str> {
        self.dma.map_or(Ok(()), |c| c.release(pages))
    }

    fn forge(&mut self, page: u64) {
        let _ = iommu_probe::poison(page, n::PAGE); // a refusal shows in `forged`
    }

    fn forged(&mut self, page: u64) {
        match iommu_probe::page_intact(page) {
            Ok(()) => log!("nvme: forged page unchanged bytes=4096 page={page:#x}"),
            Err(e) => log!("nvme: forged page {page:#x}: {e}"),
        }
    }
}

/// A mapped controller between `attach` and `start`.
// SAFETY of the statics: CPU0 alone touches them, `attach` before any task runs, `start`
// at boot or on the live supervisor's load stack under the disk lock, and
// `io` inside `klib::dsk` calls with interrupts off.
/// The function, its BAR0 mapping, length and bus address, and whether it is a live target.
type Mapping = (pci::Device, Bdf, *mut u8, usize, u64, bool);
static mut ATTACHED: alloc::vec::Vec<Mapping> = alloc::vec::Vec::new();
// Live controllers never enter the mounted device or journal paths.
static mut TARGETS: alloc::vec::Vec<Disk> = alloc::vec::Vec::new();
static mut NVME: Option<Disk> = None;
/// The driver process's controller (#767) between `admit_driver` and `mount_served`.
static mut DRIVER_BDF: Option<Bdf> = None;

/// The driver process's request path, which `proc` registers with [`mount_served`]: the
/// block layer lies below `proc` (docs/Architecture.md "Kernel layers").
pub type Serve = unsafe fn(Req, *mut u8, usize) -> Result<(), Throw>;
static mut SERVE: Option<Serve> = None;

/// One request to the driver process; `Throw::BlkDev` before one is registered.
///
/// # Safety
/// `klib::dsk`'s caller contract: interrupts off, the disk lock held, `data` valid for
/// `bytes` bytes.
unsafe fn serve(req: Req, data: *mut u8, bytes: usize) -> Result<(), Throw> {
    // SAFETY: see the statics; written once at the boot before any request.
    match unsafe { (&raw const SERVE).read() } {
        // SAFETY: as the caller promises.
        Some(f) => unsafe { f(req, data, bytes) },
        None => Err(Throw::BlkDev),
    }
}
/// The `BDT_ATA` device of the namespace: [`io`] serves this one only.
static mut BD: *mut CBlkDev = core::ptr::null_mut();
/// The `BDT_ATA` device of the SDK namespace, read-only and without a journal.
static mut SDK_BD: *mut CBlkDev = core::ptr::null_mut();
/// The SDK volume is namespace 2 of the same controller, mounted as drive `L`, the last
/// letter of the ATA devices, so namespace 1 keeps `C` to `K`: nine RedSea partitions.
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
            Ok((dev, regs, bar.size as usize, bar.base))
        })
    };
    match mapped {
        Ok((dev, regs, len, base)) => {
            // SAFETY: see the statics.
            unsafe { (*(&raw mut ATTACHED)).push((dev, f.bdf, regs, len, base, boot.live)) };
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

/// The modern profile's driver process build (#767): hands the attached controller to
/// `grant`, which admits it for the process or says why not. False without a controller.
pub fn admit_driver() -> bool {
    // SAFETY: see the statics; the boot, before any process.
    let mappings = unsafe { (&raw mut ATTACHED).replace(alloc::vec::Vec::new()) };
    let Some(m) = mappings.into_iter().next() else {
        return false;
    };
    // SAFETY: as above.
    unsafe { (&raw mut DRIVER_BDF).write(Some(m.1)) };
    grant::admit(m);
    true
}

/// Mounts the disk the driver process's hello offered, as `start` mounts the kernel driver's;
/// `f` serves its requests.
pub fn mount_served(h: Hello, f: Serve) {
    // SAFETY: see the statics; the boot, after `admit_driver`.
    let Some(bdf) = (unsafe { (&raw const DRIVER_BDF).read() }) else {
        return;
    };
    // SAFETY: as above; the only write, before any request.
    unsafe { (&raw mut SERVE).write(Some(f)) };
    let size = |blocks| Ns {
        blocks,
        blk_size: h.blk_size as usize,
    };
    log!(
        "nvme: served by the driver process ns1 blocks={} blk={} max={}",
        h.blocks,
        h.blk_size,
        h.max_blocks
    );
    let s = Served {
        bdf,
        ns: size(h.blocks),
        sdk: (h.sdk_blocks > 0).then(|| size(h.sdk_blocks)),
        max: h.max_blocks,
    };
    // SAFETY: see the statics.
    unsafe { (&raw mut NVME).write(Some(Disk::Proc(s))) };
    mount();
}

fn start_one((dev, bdf, regs, len, _, live): Mapping, pages: usize) {
    let d = match init(dev, bdf, regs, len, pages) {
        Ok(d) => d,
        Err((mut dev, e)) => {
            log!("nvme: init failed: {e}; offline");
            if dev.disable_master().is_err() {
                let _ = dev.disable();
            }
            return;
        }
    };
    let (c, ns) = (&d.ctl.ctrl, d.ctl.ns);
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
        unsafe { (*(&raw mut TARGETS)).push(Disk::Own(d)) };
        BLANK.store(true, Ordering::Relaxed);
        return;
    }
    // SAFETY: see the statics.
    unsafe { (&raw mut NVME).write(Some(Disk::Own(d))) };
    mount();
}

/// The mounted disk, whoever serves it.
fn disk() -> Option<&'static mut Disk> {
    // SAFETY: see the statics; callers keep no reference across another call of this.
    unsafe { (&raw mut NVME).as_mut() }.and_then(Option::as_mut)
}

/// Mounts namespace 1's RedSea partitions from drive C on and the SDK namespace as drive L.
fn mount() {
    let Some(d) = disk() else { return };
    let ns = d.ns();
    let dev = blk_dev(&ns, false);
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
    let fail = d.offline();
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
                if let Some(d) = disk() {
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
            if let Some(f) = FAULT.filter(|f| !same(f, "sdkwrite"))
                && let Some(Disk::Own(d)) = disk()
            {
                log!("nvme: fault {f} armed for the next I/O command");
                d.ctl.armed = true;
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
            if let Some(d) = disk()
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
    let Some(d) = disk() else {
        return;
    };
    let Some(ns) = d.sdk().filter(|_| !d.offline()) else {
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
            &blk_dev(&ns, true),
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
                // Reacquired after the mount's calls through device_io.
                let Some(d) = disk() else {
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

fn target<T>(index: usize, f: impl FnOnce(&mut Disk) -> T) -> Option<T> {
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
            d.model().replace('$', "?"),
            d.ns().blocks.saturating_mul(d.ns().blk_size as u64) >> 20,
            status
        )
    })
}

fn check_blank(d: &mut Disk) -> Result<u64, &'static str> {
    if !d.offline() {
        let mut lba0 = [0u8; 512];
        if !d.model().starts_with(QEMU_MODEL) {
            Err("the disk is not QEMU's NVMe model")
        } else if d.ns().blk_size != 512 {
            Err("the disk's blocks are not 512 bytes")
        } else if d.rw(false, 0, 1, lba0.as_mut_ptr()).is_err() {
            Err("LBA 0 cannot be read")
        } else if lba0.iter().any(|&b| b != 0) {
            // Even a partial MBR without a signature makes the disk occupied.
            Err("LBA 0 is not all zero")
        } else {
            Ok(d.ns().blocks)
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
    let Some(d) = self::disk().filter(|d| !d.offline()) else {
        return Err("no NVMe disk is online");
    };
    if !d.model().starts_with(QEMU_MODEL) || d.ns().blk_size != 512 {
        return Err("the NVMe disk is not QEMU's model with 512-byte blocks");
    }
    let last = d
        .ns()
        .blocks
        .checked_sub(1)
        .ok_or("the NVMe disk is empty")?;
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
        d.filter(|d| !d.offline() && !bd.is_null() && bd != (&raw const SDK_BD).read())
            .map(|d| {
                (
                    desktop::display::Namespace {
                        controller: d.bdf(),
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
/// can show each failure path ([`Fault`]). `sdkwrite` arms nothing: once the SDK namespace
/// is mounted, it writes block 0 of it through `rw_ns` directly, which must refuse
/// (docs/AD17-SDK.md).
const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_NVME_FAULT")
} else {
    None
};
// `crash` and `hang` are the driver process's (#767): `proc::storage::fixture`; `crash-data`
// and `crash-home` arm the instance that serves the processes (`proc::storage::arm`).
const FAULTS: [&str; 12] = [
    "timeout",
    "frozen",
    "slow",
    "cid",
    "status",
    "offline",
    "sdkwrite",
    "forge",
    "crash",
    "hang",
    "crash-data",
    "crash-home",
];

/// The development fault of this build, for the driver process's fixture.
pub const fn fault() -> Option<&'static str> {
    FAULT
}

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

/// A failed start: the claimed function and the reason. Its pages, if any, are quarantined.
type Fail = (pci::Device, &'static str);

/// The controller up to an enabled admin queue, Identify and the I/O queue pair. The
/// state table and stop proof are those of P7-DMA-Integration.md.
fn init(dev: pci::Device, bdf: Bdf, regs: *mut u8, len: usize, pages: usize) -> Result<Nvme, Fail> {
    let mut dev = dev;
    let stopped = match drv::stop(&mut Bar(regs), len) {
        Ok(s) => s,
        Err(e) => return Err((dev, e)),
    };
    let Ok(mem) = dma::alloc(Owner::Nvme, pages) else {
        return Err((dev, "no DMA memory"));
    };
    let base = mem.phys();
    let page = move |i: usize| base + (i * n::PAGE) as u64;
    // #760: the controller's own domain, holding only the queues, before it may master.
    let confined = iommu_probe::Storage::attach("nvme", bdf).and_then(|c| {
        if let Some(c) = &c {
            c.map(&[
                page(drv::ASQ),
                page(drv::ACQ),
                page(drv::IOSQ),
                page(drv::IOCQ),
            ])?;
        }
        Ok(c)
    });
    let dma = match confined {
        Ok(c) => c,
        Err(e) => {
            log!("nvme: refused without its IOMMU domain: {e}");
            return Err((dev, "storage unconfined"));
        }
    };
    let mut hw = Hw {
        bar: Bar(regs),
        dev: &mut dev,
        mem: &mem,
        dma: dma.as_ref(),
    };
    // From the enable on a failure drops `mem`, which quarantines it: EN=1 with RDY=0 has
    // no legal stop, and no stop is attempted after a later failure either.
    match Ctl::start(&mut hw, stopped) {
        Ok(mut ctl) => {
            ctl.inject = FAULT.and_then(Fault::parse);
            Ok(Nvme {
                dev,
                bdf,
                regs,
                mem,
                dma,
                ctl,
            })
        }
        Err(e) => Err((dev, e)),
    }
}

impl Nvme {
    /// The controller logic and what it reaches.
    fn parts(&mut self) -> (&mut Ctl, Hw<'_>) {
        (
            &mut self.ctl,
            Hw {
                bar: Bar(self.regs),
                dev: &mut self.dev,
                mem: &self.mem,
                dma: self.dma.as_ref(),
            },
        )
    }

    fn go_offline(&mut self) {
        let (ctl, mut hw) = self.parts();
        ctl.go_offline(&mut hw);
    }

    /// `cnt` blocks of namespace `nsid` (1, or the SDK's, which refuses every write) from
    /// `lba` to or from `buf`, in commands of at most `MAX_TRANSFER` bytes through the bounce
    /// buffer. Stops at the first failure.
    fn rw_ns(
        &mut self,
        nsid: u32,
        write: bool,
        lba: u64,
        cnt: usize,
        buf: *mut u8,
    ) -> Result<(), Throw> {
        if self.ctl.offline {
            return Err(Throw::BlkDev);
        }
        let (ns, read_only) = self.ctl.namespace(nsid).ok_or(Throw::BlkDev)?;
        let bs = ns.blk_size;
        let total =
            blk_dev(&ns, read_only).check(lba, cnt as u64, cnt.saturating_mul(bs), write)?;
        let bounce = (self.mem.phys() + (BOUNCE * n::PAGE) as u64) as *mut u8;
        let mut done = 0;
        let (ctl, mut hw) = self.parts();
        let max = ctl.max_blocks(&hw, &ns);
        if max == 0 {
            return Err(Throw::BlkDev);
        }
        for (at, k) in n::chunks(lba, cnt as u64, max) {
            let bytes = k as usize * bs;
            // SAFETY: `buf` holds the request's `total` bytes as its caller says;
            // `chunks` bounds both the request offset and this controller's bounce space.
            let user = unsafe { buf.add(done) };
            if write {
                crate::api::MemCpy(bounce, user, bytes as i64);
            }
            ctl.transfer(&mut hw, nsid, write, at, k).map_err(|e| {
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
        let (ctl, mut hw) = self.parts();
        ctl.flush(&mut hw).map_err(|e| {
            log!("nvme: flush: {e}");
            Throw::BlkDev
        })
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
