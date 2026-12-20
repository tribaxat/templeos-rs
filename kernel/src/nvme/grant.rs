//! #767 (docs/AD22-Driver-Agent.md "NVMe driver process"): QEMU's NVMe controller granted to
//! the modern profile's driver process, behind the controller's own VT-d domain on the shared
//! unit (#760's `iommu_probe::Storage`). The kernel keeps BAR0's mapping only to stop the
//! controller, the domain and a sentinel page; the controller logic, `klib::nvmedrv`, runs in
//! the driver. `proc::device` decides who holds the grant and owns its DMA pages. Debug builds
//! with `KERNEL_NVME=qemu` and `KERNEL_IOMMU=qemu` only (`nvme_driver`, set by `build.rs`).
use super::{Bar, Mapping};
use crate::hda::grant::Info;
use crate::iommu_probe::{self, COMMAND_PAGES, FAULTED, Storage};
use crate::{dma, log, pci};
use klib::dma::Owner;
use klib::nvmedrv as drv;

type Result<T> = core::result::Result<T, &'static str>;

/// The requester 00:04.0, where the DMAR fixture places QEMU's NVMe controller.
pub const SID: u16 = iommu_probe::NVME_DEVFN as u16;
/// The reservation share the holder's buffer and the sentinel come from: the kernel driver,
/// whose share it is, does not start in this mode.
pub const OWNER: Owner = Owner::Nvme;
const PAGE: u64 = 4096;

/// A modern-profile build whose NVMe driver is a process: `build.rs` built the driver image.
pub const fn enabled() -> bool {
    cfg!(nvme_driver)
}

struct Granted {
    dev: pci::Device,
    regs: *mut u8,
    len: usize,
    bar: u64,
    domain: Storage,
    sentinel: dma::Region,
}

/// Set once at boot, before the driver process exists: the device, or why there is none.
static mut GRANTED: Option<Result<Granted>> = None;

fn with<T>(f: impl FnOnce(&mut Granted) -> Result<T>) -> Result<T> {
    // SAFETY: the modern profile runs one core and only system calls, the scheduler and the
    // boot reach this, never an interrupt handler; no reference outlives `f`.
    match unsafe { (&raw mut GRANTED).as_mut_unchecked() } {
        Some(Ok(g)) => f(g),
        Some(Err(e)) => Err(e),
        None => Err("no grantable device in this build"),
    }
}

/// Takes the attached controller for grants: bus mastering off, its own empty domain, the
/// controller reset, a poisoned sentinel. Called once, before the driver process starts.
pub fn admit(m: Mapping) {
    let r = admit_one(m);
    match &r {
        Ok(g) => log!(
            "nvme grant: ready bar={:#x} bytes={:#x} sentinel={:#x}",
            g.bar,
            g.len,
            g.sentinel.phys()
        ),
        Err(e) => log!("nvme grant: refused {e}"),
    }
    // SAFETY: boot CPU before the driver process exists; the only write.
    unsafe { (&raw mut GRANTED).write(Some(r)) };
}

fn admit_one((mut dev, bdf, regs, len, bar, _): Mapping) -> Result<Granted> {
    // One grantable device per build: `proc::device` serves only one.
    if crate::hda::grant::enabled() || crate::rtl8139::enabled() {
        return Err("competing grantable device");
    }
    // A BAR is aligned to its size, so one of whole pages shares none with another function.
    if (len as u64) < PAGE
        || !(len as u64).is_multiple_of(PAGE)
        || len as u64 > klib::grant::BAR_MAX
    {
        return Err("BAR0 shape");
    }
    dev.disable_master().map_err(|_| "PCI master off")?;
    let domain = Storage::attach("nvme", bdf)?.ok_or("storage unconfined")?;
    drv::stop(&mut Bar(regs), len)?;
    let sentinel = dma::alloc(OWNER, 1).map_err(|_| "sentinel allocation")?;
    let _ = iommu_probe::poison(sentinel.phys(), sentinel.bytes()); // a refusal fails the check
    Ok(Granted {
        dev,
        regs,
        len,
        bar,
        domain,
        sentinel,
    })
}

/// Clears bus mastering and reads it back, then resets the controller to EN=0 and RDY=0.
fn quiesce(g: &mut Granted) -> Result<()> {
    g.dev.disable_master().map_err(|_| "disable master")?;
    let config = g.dev.config().map_err(|_| "PCI config")?;
    if config[4] & 4 != 0 {
        return Err("bus mastering still on");
    }
    drv::stop(&mut Bar(g.regs), g.len)?;
    log!("nvme grant: stopped bme=0 en=0 rdy=0");
    Ok(())
}

/// The device if translation still enforces its domain; else why not.
pub fn isolation() -> Result<Info> {
    with(|g| {
        iommu_probe::with(|u| u.enforced())?;
        Ok(Info {
            bar: g.bar,
            bar_bytes: g.len as u64,
            sentinel: g.sentinel.phys(),
        })
    })
}

/// Resets the controller with bus mastering off, then lets it master the bus: every request
/// faults until `map` adds a leaf.
pub fn open() -> Result<()> {
    with(|g| {
        iommu_probe::with(|u| u.enforced())?;
        quiesce(g)?;
        // SAFETY: the controller was just reset (EN=0, RDY=0) with bus mastering off, so it
        // runs no command and holds no queue address; the domain translating its every request
        // has no leaf but the holder's.
        unsafe { g.dev.enable_master() }.map_err(|_| "PCI master")
    })
}

/// The page addresses `iova..iova + pages * 4 KiB`, at most one command's worth.
fn pages_of(iova: u64, pages: u64, out: &mut [u64; COMMAND_PAGES]) -> Result<usize> {
    let n = usize::try_from(pages)
        .ok()
        .filter(|&n| n <= COMMAND_PAGES)
        .ok_or("too many pages")?;
    for (i, p) in out[..n].iter_mut().enumerate() {
        *p = iova + i as u64 * PAGE;
    }
    Ok(n)
}

/// Maps `pages` pages from `iova` to themselves in the domain and makes them visible to the
/// unit before the holder learns of them; all or nothing.
pub fn map(iova: u64, pages: u64) -> Result<()> {
    with(|g| {
        let mut list = [0; COMMAND_PAGES];
        let n = pages_of(iova, pages, &mut list)?;
        g.domain.map(&list[..n])
    })
}

/// Stops the controller (bus mastering first, read back, then the reset), clears the leaves
/// of `bufs` (address, pages) and invalidates the domain. `Ok` only when every step succeeded:
/// only then may the pages be reused. A fault of the controller is no failure here: the leaves
/// were cleared and invalidated before it was read, and the scheduler's poll reports it.
pub fn close(bufs: &[(u64, u64)]) -> Result<()> {
    with(|g| {
        let stop = quiesce(g);
        let mut leaves = Ok(());
        for &(iova, pages) in bufs {
            let mut list = [0; COMMAND_PAGES];
            leaves = leaves.and(pages_of(iova, pages, &mut list).and_then(|n| {
                match g.domain.release(&list[..n]) {
                    Err(FAULTED) => Ok(()),
                    r => r,
                }
            }));
        }
        log!(
            "nvme grant: closed stop={stop:?} leaves={leaves:?} buffers={}",
            bufs.len()
        );
        stop.and(leaves)
    })
}
