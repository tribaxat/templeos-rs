//! AD22 device grants (#642, docs/AD22-Driver-Agent.md): `device_grant`, `dma_alloc`, the
//! teardown when a grant's handle is released for any reason, and the scheduler's IOMMU fault
//! poll. The device side (stop, domain leaves, invalidation) is the build's grantable device's:
//! `hda::grant` (AD22) or `rtl8139` (AD24).
use super::*;
use crate::dma;
use core::sync::atomic::{AtomicU32, Ordering};
use klib::grant::{BAR_MAX, Buf, Holder, WINDOW};

pub(super) type DeviceGrant = klib::grant::Grant<dma::Region>;

/// The build's one grantable device: QEMU's RTL8139C+ with `KERNEL_NIC=qemu` (AD24), QEMU's
/// NVMe controller for the driver process of a `KERNEL_NVME=qemu KERNEL_IOMMU=qemu` build
/// (#767), else HD Audio, which refuses every grant unless `KERNEL_HDA=qemu` (AD22).
/// `rtl8139` and `nvme::grant` refuse a build that enables two.
mod dev {
    use crate::{dma, hda::grant as hda, nvme::grant as nvme, rtl8139 as nic};
    pub use hda::Info;
    type Result<T> = core::result::Result<T, &'static str>;

    fn nic() -> bool {
        nic::enabled()
    }

    /// The NVMe driver process's build (#767); `nvme::grant` refuses a competing device.
    pub fn nvme() -> bool {
        nvme::enabled()
    }

    pub fn sid() -> u16 {
        if nic() {
            nic::SID
        } else if nvme() {
            nvme::SID
        } else {
            hda::SID
        }
    }

    pub fn owner() -> klib::dma::Owner {
        if nic() {
            nic::OWNER
        } else if nvme() {
            nvme::OWNER
        } else {
            klib::dma::Owner::Hda
        }
    }

    pub fn isolation() -> Result<Info> {
        if nic() {
            nic::isolation()
        } else if nvme() {
            nvme::isolation()
        } else {
            hda::isolation()
        }
    }

    pub fn open() -> Result<()> {
        if nic() {
            nic::open()
        } else if nvme() {
            nvme::open()
        } else {
            hda::open()
        }
    }

    pub fn map(iova: u64, pages: u64) -> Result<()> {
        if nic() {
            nic::map(iova, pages)
        } else if nvme() {
            nvme::map(iova, pages)
        } else {
            hda::map(iova, pages)
        }
    }

    pub fn close(bufs: &[(u64, u64)]) -> Result<()> {
        if nic() {
            nic::close(bufs)
        } else if nvme() {
            nvme::close(bufs)
        } else {
            hda::close(bufs)
        }
    }

    /// The edu fixture's next step (HD Audio builds only).
    pub fn step() {
        if !nic() {
            hda::step();
        }
    }

    /// The poison pattern and its check are the shared unit's, whatever the device.
    pub fn poison(region: &dma::Region) {
        hda::poison(region);
    }

    pub fn page_intact(page: u64) -> Result<()> {
        hda::page_intact(page)
    }
}

/// `device_grant(bdf, out)`: the build's grantable function (HD Audio 00:06.0 or the NIC
/// 00:07.0) to a process the supervisor granted `GRANT_DEVICE`, only while VT-d enforces its
/// domain and nobody else holds it. The BAR's first byte is at `WINDOW` plus its offset in its
/// page: the NIC's 256-byte BAR need not start a page.
pub(super) fn device_grant(bdf: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 24)?;
    let driver = super::storage::is_driver(k, k.current);
    let p = cur(k);
    let pid = p.pid;
    if let Err(e) = klib::grant::may_ask(p.may_drive, p.confine.is_some()) {
        log!("proc {pid} device grant refused: no GRANT_DEVICE right or confined");
        return Err(e);
    }
    let sid = dev::sid();
    if bdf != u64::from(sid) {
        return Err(E_NOENT);
    }
    // The NVMe controller serves the boot disk: only the kernel's driver instance takes it.
    if dev::nvme() && !driver {
        log!("proc {pid} device grant refused: the NVMe controller is the driver's");
        return Err(E_RIGHTS);
    }
    if p.handles.free() == 0 {
        return Err(E_LIMIT);
    }
    let info = dev::isolation();
    let isolated = info.as_ref().map(|_| ()).map_err(|e| *e);
    let holder = Holder {
        slot: k.current,
        pid,
    };
    let token = match k.grant.grant(holder, isolated) {
        Ok(t) => t,
        Err(r) => {
            log!("proc {pid} device grant refused: {r:?}");
            return Err(r.code());
        }
    };
    let Ok(info) = info else {
        return Err(E_NOENT); // `grant` refused it above
    };
    // `isolation` admitted only a BAR alone in its pages and at most `BAR_MAX` long.
    let first = info.bar & !(PAGE - 1);
    let span = (info.bar - first + info.bar_bytes).next_multiple_of(PAGE);
    let mapped = cur(k).space.as_mut().ok_or(E_INVAL).and_then(|s| {
        for off in (0..span.min(BAR_MAX)).step_by(4096) {
            s.map_borrowed(WINDOW + off, first + off, true)?;
        }
        Ok(())
    });
    let opened = mapped.and_then(|()| {
        dev::open().map_err(|e| {
            log!("proc {pid} device grant refused: {e}");
            E_IO
        })
    });
    let entry = Entry {
        kind: Kind::Device,
        rights: handle::READ | handle::WRITE,
        obj: token,
    };
    let h = match opened.and_then(|()| cur(k).handles.insert(entry)) {
        Ok(h) => h,
        Err(e) => {
            release_grant(k, token);
            return Err(e);
        }
    };
    let bar = WINDOW + (info.bar - first);
    log!(
        "proc {pid} device grant {:02x}:{:02x}.{} token {token} bar {bar:#x}",
        sid >> 8,
        sid >> 3 & 31,
        sid & 7
    );
    if let Err(e) = copy_out(out, &words(&[bar, info.bar_bytes, info.sentinel])) {
        if let Ok(e) = cur(k).handles.close(h) {
            release_grant(k, e.obj);
        }
        return Err(e);
    }
    i64::try_from(h).map_err(|_| E_LIMIT)
}

/// `pci_list(out, max)` (AD23): the address and identity words of at most `max` PCI functions,
/// for a process that may ask for a device grant. Returns how many functions the scan found.
pub(super) fn pci_list(out: u64, max: u64) -> Result<i64, i64> {
    let k = state();
    let p = cur(k);
    klib::grant::may_ask(p.may_drive, p.confine.is_some())?;
    let max = usize::try_from(max.min(256)).map_err(|_| E_INVAL)?;
    writable(k, out, (max * 16) as u64)?;
    let found = crate::pci::scan().map_err(|_| E_IO)?;
    let w: Vec<u64> = found.iter().take(max).flat_map(|f| f.words()).collect();
    copy_out(out, &words(&w))?;
    i64::try_from(found.len()).map_err(|_| E_LIMIT)
}

/// `dma_alloc(handle, pages, out)`: zeroed pages the holder maps at the next address of its
/// window and the device reaches at their identity address, nothing else.
pub(super) fn dma_alloc(h: u64, pages: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 16)?;
    let token = cur(k).handles.get(h, Kind::Device, handle::WRITE)?.obj;
    let va = k.grant.next_va(token, pages)?;
    let n = usize::try_from(pages).map_err(|_| E_LIMIT)?;
    let region = dma::alloc(dev::owner(), n).map_err(|_| E_LIMIT)?;
    let iova = region.phys();
    let Some(space) = cur(k).space.as_mut() else {
        return Err(E_INVAL);
    };
    for i in 0..pages {
        if let Err(e) = space.map_borrowed(va + i * PAGE, iova + i * PAGE, false) {
            for j in 0..i {
                space.unmap(va + j * PAGE);
            }
            // SAFETY: no leaf of the domain and no other space ever mapped these pages.
            unsafe { region.free() };
            return Err(e);
        }
    }
    if let Err(e) = dev::map(iova, pages) {
        for i in 0..pages {
            space.unmap(va + i * PAGE);
        }
        log!("dma_alloc: {e}; {n} pages quarantined");
        region.quarantine(); // a leaf may still be cached
        return Err(E_IO);
    }
    let buf = Buf {
        va,
        iova,
        pages,
        region,
    };
    if let Err((e, buf)) = k.grant.add(token, buf) {
        // Cannot fail: `next_va` admitted this address and size and nothing ran since.
        // Handled anyway: kept unreachable from the holder.
        if let Some(space) = cur(k).space.as_mut() {
            for i in 0..pages {
                space.unmap(va + i * PAGE);
            }
        }
        buf.region.quarantine();
        return Err(e);
    }
    copy_out(out, &words(&[va, iova]))?;
    Ok(0)
}

/// Ends the grant `token` names, whatever released its handle: the holder loses its window,
/// the controller stops with bus mastering off, the domain loses every leaf and the IOTLB is
/// invalidated. Only after all of that are the pages reused; a failure quarantines them and
/// the device for the rest of the boot.
pub(super) fn release_grant(k: &mut Kernel, token: u32) {
    let Ok((h, bufs)) = k.grant.revoke(token) else {
        return;
    };
    let holder = k.procs[h.slot].as_deref_mut().filter(|p| p.pid == h.pid);
    if let Some(space) = holder.and_then(|p| p.space.as_mut()) {
        for va in (WINDOW..WINDOW + BAR_MAX).step_by(4096) {
            space.unmap(va);
        }
        for b in bufs.iter().flatten() {
            for i in 0..b.pages {
                space.unmap(b.va + i * PAGE);
            }
        }
    }
    let mut list = [(0, 0); klib::grant::BUFS];
    let mut n = 0;
    for b in bufs.iter().flatten() {
        list[n] = (b.iova, b.pages);
        n += 1;
    }
    let stopped = dev::close(&list[..n]);
    // The device is stopped: a fault it left in the unit's log is this holder's, and must not
    // end the next one.
    crate::iommu_probe::take_faults_of(dev::sid(), |f| log_fault(&f));
    k.grant.finish(stopped.is_ok());
    let pages: u64 = bufs.iter().flatten().map(|b| b.pages).sum();
    for b in bufs.into_iter().flatten() {
        if stopped.is_ok() {
            dev::poison(&b.region); // a stale write to a freed page then shows
            // SAFETY: `close` cleared bus mastering, stopped every engine with positions
            // stable, reset the controller, cleared each leaf and completed an IOTLB
            // invalidation; the holder's window no longer maps the pages.
            unsafe { b.region.free() };
        } else {
            b.region.quarantine();
        }
    }
    match stopped {
        Ok(()) => log!("proc {} device grant released: {pages} pages freed", h.pid),
        Err(e) => log!(
            "proc {} device grant quarantined: {e}; {pages} pages kept",
            h.pid
        ),
    }
}

/// Fault lines logged per boot; a device that keeps faulting must not flood the log.
static FAULT_LINES: AtomicU32 = AtomicU32::new(0);
const FAULT_LINES_MAX: u32 = 64;

/// Between slices: the next fault drained from the shared VT-d unit goes to the grant of its
/// requester. A fault of the granted function ends its holder, whose release stops the
/// device; the faulted page is then checked for the poison pattern. A kernel storage driver
/// (#760) has no holder: it takes its own faults after each command, so one left here is
/// late and only logged. Returns whether a fault was drained.
pub(super) fn poll(k: &mut Kernel) -> bool {
    dev::step();
    let Some(f) = crate::iommu_probe::next_fault() else {
        return false;
    };
    log_fault(&f);
    if crate::usb::dma_fault(&f) {
        return true;
    }
    let Some((_, h)) = k.grant.current() else {
        return true;
    };
    if !f.pending() || f.sid() != dev::sid() {
        return true;
    }
    let live = k.procs[h.slot]
        .as_deref()
        .is_some_and(|p| p.pid == h.pid && p.state != State::Ended);
    if !live {
        return true;
    }
    // As `force_end`: no process is on the CPU, and `terminate` must spare none.
    let ran = core::mem::replace(&mut k.current, usize::MAX);
    terminate(
        k,
        h.slot,
        Cause::Device {
            reason: f.reason(),
            page: f.page(),
        },
    );
    k.current = ran;
    free_space(k, h.slot);
    if k.procs[h.slot].as_deref().is_some_and(|p| p.refs == 0) {
        k.procs[h.slot] = None;
    }
    // QEMU's AMD unit reports no address; the page a bad request aims at in the fixtures is
    // the sentinel.
    if cfg!(amd_iommu) && f.page() == 0 {
        let intact = dev::isolation().and_then(|i| dev::page_intact(i.sentinel));
        log!("iommu: fault without an address, sentinel intact={intact:?}");
        return true;
    }
    match dev::page_intact(f.page()) {
        Ok(()) => log!(
            "iommu: faulted page unchanged bytes=4096 page={:#x}",
            f.page()
        ),
        Err(e) => log!("iommu: faulted page {:#x}: {e}", f.page()),
    }
    true
}

fn log_fault(f: &klib::vtd::Fault) {
    let lines = FAULT_LINES
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1);
    if lines > FAULT_LINES_MAX {
        if lines == FAULT_LINES_MAX + 1 {
            log!("iommu: further faults not logged");
        }
        return;
    }
    let line = format!(
        "iommu: fault sid={:04x} reason={} {} page={:#x} record={:#x}/{:#x}",
        f.sid(),
        f.reason(),
        if f.write() { "write" } else { "read" },
        f.page(),
        f.high,
        f.low
    );
    log!("{line}");
}
