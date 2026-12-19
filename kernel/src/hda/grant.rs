//! AD22 (#642, docs/AD22-Driver-Agent.md): QEMU's controller granted to a driver process of
//! the modern profile, behind the VT-d domain. The kernel keeps BAR0 mapped only to stop the
//! controller, gives it its own VT-d domain on the unit's shared root, owns a sentinel page and
//! never runs an engine itself. With `KERNEL_IOMMU_EDU=qemu` QEMU's edu device holds a second
//! domain whose leaves include the sentinel (#759). Debug builds with `KERNEL_HDA=qemu` and
//! `KERNEL_IOMMU=qemu` only (`grant_off.rs` otherwise); `proc::device` decides who holds the
//! grant and owns its DMA pages.
mod edu;

use super::{Hda, Result};
use crate::iommu_probe::Unit;
use crate::{dma, log, timer};
use alloc::collections::VecDeque;
use klib::dma::Owner;
use klib::vtd::{self, Fault};

/// The requester 00:06.0: the VT-d source id, the context entry's devfn and `device_grant`'s
/// argument (bus << 8 | device << 3 | function).
pub const SID: u16 = DEVFN as u16;
const DEVFN: u8 = 6 << 3;
/// Bytes of BAR0.
const BAR_BYTES: u64 = 0x4000;
/// How long positions must stay unchanged after every engine stopped.
const STABLE_US: i64 = 20_000;

pub fn enabled() -> bool {
    option_env!("KERNEL_HDA") == Some("qemu") && option_env!("KERNEL_IOMMU") == Some("qemu")
}

/// What a holder is told: BAR0's physical address and size, and the sentinel page.
pub struct Info {
    pub bar: u64,
    pub bar_bytes: u64,
    pub sentinel: u64,
}

struct Granted {
    hda: Hda,
    unit: Unit,
    domain: vtd::Domain,
    bar: u64,
    sentinel: dma::Region,
    /// A page the holder holds, for the edu fixture's cross-domain write.
    granted: Option<u64>,
    edu: Option<edu::Edu>,
    /// Faults drained from the unit and not yet handed to the scheduler's poll.
    faults: VecDeque<Fault>,
}

/// Set once at boot, before any process exists: the device, or why there is none.
static mut GRANTED: Option<core::result::Result<Granted, &'static str>> = None;

fn with<T>(f: impl FnOnce(&mut Granted) -> Result<T>) -> Result<T> {
    // SAFETY: the modern profile runs one core and only system calls and the scheduler reach
    // this, never an interrupt handler; no reference outlives `f`.
    match unsafe { (&raw mut GRANTED).as_mut_unchecked() } {
        Some(Ok(g)) => f(g),
        Some(Err(e)) => Err(e),
        None => Err("no grantable device in this build"),
    }
}

/// Claims the controller and the VT-d unit, resets the controller with bus mastering off,
/// turns translation on with an empty root and gives the controller an empty domain over the
/// DMA reservation.
pub fn attach(boot: &crate::boot::BootInfo, top: u64) {
    if !enabled() {
        return;
    }
    let r = admit(boot, top);
    match &r {
        Ok(g) => log!(
            "hda grant: ready bar={:#x} domain={} tables={:#x} sentinel={:#x}",
            g.bar,
            g.domain.did(),
            g.domain.tables(),
            g.sentinel.phys()
        ),
        Err(e) => log!("hda grant: refused {e}"),
    }
    // SAFETY: boot CPU before any process exists; the only write.
    unsafe { (&raw mut GRANTED).write(Some(r)) };
}

fn admit(boot: &crate::boot::BootInfo, top: u64) -> Result<Granted> {
    let (mut hda, bar) = super::admit(boot, top, true)?;
    let mut unit = hda.probe.take().ok_or("no VT-d unit")?;
    hda.quiesce()?;
    let (base, end) = dma::range();
    unit.enable_root()?;
    let domain = unit.add_domain(DEVFN, base, end)?;
    let sentinel = dma::alloc(Owner::Hda, 1).map_err(|_| "sentinel allocation")?;
    poison(&sentinel);
    let edu = if edu::enabled() {
        Some(edu::attach(boot, &mut unit, sentinel.phys())?)
    } else {
        None
    };
    Ok(Granted {
        hda,
        unit,
        domain,
        bar,
        sentinel,
        granted: None,
        edu,
        faults: VecDeque::new(),
    })
}

/// The device if translation still enforces its domain; else why not.
pub fn isolation() -> Result<Info> {
    with(|g| {
        g.unit.enforced()?;
        Ok(Info {
            bar: g.bar,
            bar_bytes: BAR_BYTES,
            sentinel: g.sentinel.phys(),
        })
    })
}

/// Lets the reset controller master the bus: every request faults until `map` adds a leaf.
pub fn open() -> Result<()> {
    with(|g| {
        g.unit.enforced()?;
        // SAFETY: `quiesce` reset the controller with every engine stopped and BAR0 mapped
        // uncached; MSI is off in the fixture and INTx disabled by enable_decode; the domain
        // that translates every request of this function has no leaf but the holder's.
        unsafe { g.hda.dev.enable_master() }.map_err(|_| "PCI master")
    })
}

/// Maps `pages` pages from `iova` to themselves in the domain and makes them visible to the
/// unit before the holder learns of them; all or nothing.
pub fn map(iova: u64, pages: u64) -> Result<()> {
    with(|g| {
        for i in 0..pages {
            if let Err(e) = g.unit.set_leaf(&g.domain, iova + i * 4096, true) {
                for j in 0..i {
                    let _ = g.unit.set_leaf(&g.domain, iova + j * 4096, false);
                }
                g.unit.commit(&g.domain, false)?;
                return Err(e);
            }
        }
        g.unit.commit(&g.domain, true)?;
        g.granted = Some(iova);
        Ok(())
    })
}

/// Stops the controller (bus mastering first), clears the leaves of `bufs` (address, pages)
/// and invalidates the domain's IOTLB entries. `Ok` only when every step succeeded: only then may the pages
/// be reused. On failure the leaves are still cleared where possible.
pub fn close(bufs: &[(u64, u64)]) -> Result<()> {
    with(|g| {
        // `KERNEL_GRANT_FAULT=stop`: the stop proof of every release that holds buffers fails,
        // so the first such release quarantines its pages and the device (that branch's test).
        let stop = if option_env!("KERNEL_GRANT_FAULT") == Some("stop") && !bufs.is_empty() {
            let _ = g.hda.dev.disable_master();
            Err("injected stop failure")
        } else {
            g.hda.quiesce()
        };
        // `KERNEL_GRANT_FAULT=wait`: the invalidation of every release that holds buffers
        // never completes, so the first such release quarantines (edge case 5 of #759).
        if option_env!("KERNEL_GRANT_FAULT") == Some("wait") && !bufs.is_empty() {
            g.unit.drop_next_wait();
        }
        g.granted = None;
        let mut leaves = Ok(());
        for &(iova, pages) in bufs {
            for i in 0..pages {
                leaves = leaves.and(g.unit.set_leaf(&g.domain, iova + i * 4096, false));
            }
        }
        let flush = g.unit.commit(&g.domain, false);
        log!(
            "hda grant: closed stop={stop:?} leaves={leaves:?} iotlb={flush:?} buffers={}",
            bufs.len()
        );
        stop.and(leaves).and(flush)
    })
}

/// The next pending IOMMU fault. Once the last one drained is handed out, every record the
/// unit holds is read and cleared at once, and an overflow is logged. The edu fixture takes
/// its next step here too, since the scheduler calls this between slices.
pub fn fault() -> Option<Fault> {
    with(|g| {
        if let Some(e) = g.edu.as_mut() {
            e.step(g.granted);
        }
        if g.faults.is_empty() {
            let q = &mut g.faults;
            if g.unit.take_faults(|f| q.push_back(f)) {
                log!("iommu: fault overflow: records were lost");
            }
        }
        Ok(g.faults.pop_front())
    })
    .ok()
    .flatten()
}

/// The pattern of the sentinel page and of every page a release frees: a write the domain
/// should have refused shows up as a changed byte.
const POISON: u8 = 0xa5;

/// Fills a region no leaf and no address space maps (the sentinel, or pages after a
/// successful `close`) with `POISON`.
pub fn poison(region: &dma::Region) {
    // SAFETY: the region's own identity-mapped reservation pages, which only this owner
    // writes; neither the device nor a process reaches them, so the CPU write races nothing.
    unsafe { (region.phys() as *mut u8).write_bytes(POISON, region.bytes()) };
}

/// Whether every byte of the reservation page `page` (the sentinel, or a page a release
/// freed) still holds `POISON`. Only the fixture's grant uses the reservation in this build.
pub fn page_intact(page: u64) -> Result<()> {
    let (base, end) = dma::range();
    if !page.is_multiple_of(4096) || page < base || page >= end {
        return Err("page outside the reservation");
    }
    let p = page as *const u8;
    for i in 0..4096 {
        // SAFETY: within an identity-mapped page of the reservation, which the dma module
        // keeps out of every heap; a read has no effect on its owner.
        if unsafe { p.wrapping_add(i).read_volatile() } != POISON {
            return Err("page changed");
        }
    }
    Ok(())
}

impl Hda {
    /// A bounded wait without yielding: the modern profile has no compatibility task to yield to.
    fn settle(&self, off: usize, bytes: usize, mask: u32, want: u32) -> Result<()> {
        let end = timer::hpet_after(50_000);
        loop {
            if self.read(off, bytes)? & mask == want {
                return Ok(());
            }
            if timer::hpet() >= end {
                return Err("stop timeout");
            }
            core::hint::spin_loop();
        }
    }

    fn positions(&self) -> Result<[u32; 10]> {
        let mut p = [0; 10];
        for (i, v) in p.iter_mut().take(8).enumerate() {
            *v = self.read(0x84 + 0x20 * i, 4)?;
        }
        p[8] = self.read(0x4a, 2)?;
        p[9] = self.read(0x58, 2)?;
        Ok(p)
    }

    /// Clears bus mastering, stops all eight streams and both rings, turns off the position
    /// buffer, proves every position unchanged for `STABLE_US` and resets the controller.
    fn quiesce(&mut self) -> Result<()> {
        self.dev.disable_master().map_err(|_| "disable master")?;
        // Read back: the step every later guarantee rests on.
        let config = self.dev.config().map_err(|_| "PCI config")?;
        if config[4] & 4 != 0 {
            return Err("bus mastering still on");
        }
        self.write(0x20, 4, 0)?;
        for i in 0..8 {
            // Byte 0 of SDnCTL: SRST, RUN and the three interrupt enables.
            self.write(0x80 + 0x20 * i, 1, 0)?;
        }
        for i in 0..8 {
            self.settle(0x80 + 0x20 * i, 1, 2, 0)?;
        }
        self.write(0x4c, 1, 0)?;
        self.settle(0x4c, 1, 2, 0)?;
        self.write(0x5c, 1, 0)?;
        self.settle(0x5c, 1, 2, 0)?;
        self.write(0x70, 4, 0)?;
        self.write(0x74, 4, 0)?;
        let before = self.positions()?;
        let end = timer::hpet_after(STABLE_US);
        while timer::hpet() < end {
            core::hint::spin_loop();
        }
        if self.positions()? != before {
            return Err("DMA progressed after stop");
        }
        self.write(8, 4, 0)?;
        self.settle(8, 4, 1, 0)?;
        log!("hda grant: stopped bme=0 run=0 corb=0 rirb=0 stable=20ms crst=0");
        Ok(())
    }
}
