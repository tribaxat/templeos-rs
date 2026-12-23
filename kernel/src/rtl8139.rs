//! AD24 (#644, docs/AD24-First-Driver.md): QEMU's RTL8139C+ granted to a driver process of the
//! modern profile, behind its own VT-d domain, as `hda::grant` grants HD Audio (AD22). The
//! kernel has no driver for this device: it only claims it, keeps BAR1 mapped to stop it,
//! gives it a domain on `iommu_probe`'s shared unit and owns a sentinel page. The driver logic
//! is `klib::rtl8139`, linked into the driver process. Debug builds with `KERNEL_NIC=qemu` and
//! `KERNEL_IOMMU=qemu` only (`rtl8139/off.rs` otherwise); `proc::device` decides who holds the
//! grant and owns its DMA pages.
use crate::hda::grant::Info;
use crate::iommu_probe::{self as vtd_unit, with as unit};
use crate::{dma, log, pci};
use klib::dma::Owner;
use klib::pci::{BarKind, Bdf, Layout};
use klib::rtl8139 as nic;
use klib::vtd;

type Result<T> = core::result::Result<T, &'static str>;

/// The requester 00:07.0, as `hda::grant::SID`.
pub const SID: u16 = DEVFN as u16;
const DEVFN: u8 = 7 << 3;
/// The reservation share a holder's buffers and the sentinel come from; `KERNEL_NET`, whose
/// share it is, stays off in this build (the shared unit refuses it).
pub const OWNER: Owner = Owner::Net;
const PAGE: u64 = 4096;

pub fn enabled() -> bool {
    option_env!("KERNEL_NIC") == Some("qemu") && option_env!("KERNEL_IOMMU") == Some("qemu")
}

/// BAR1, uncached, at the address `map_bar` returned.
struct Mmio(*mut u8);

impl nic::Regs for Mmio {
    fn reg(&mut self, off: u16, width: u8) -> u32 {
        if !inside(off, width) {
            return u32::MAX;
        }
        // SAFETY: `inside`: an aligned register of the 256-byte BAR1 this module mapped
        // uncached; the function is claimed, so nothing else drives it from the kernel.
        let p = unsafe { self.0.add(usize::from(off)) };
        match width {
            // SAFETY: as above.
            1 => u32::from(unsafe { p.read_volatile() }),
            // SAFETY: as above, two-byte aligned.
            2 => u32::from(unsafe { p.cast::<u16>().read_volatile() }),
            // SAFETY: as above, four-byte aligned.
            _ => unsafe { p.cast::<u32>().read_volatile() },
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "a 1- or 2-byte register takes the value's low bytes"
    )]
    fn set(&mut self, off: u16, width: u8, value: u32) {
        if !inside(off, width) {
            return;
        }
        // SAFETY: as in `reg`; only the stop and reset registers are written.
        let p = unsafe { self.0.add(usize::from(off)) };
        match width {
            // SAFETY: as above.
            1 => unsafe { p.write_volatile(value as u8) },
            // SAFETY: as above, two-byte aligned.
            2 => unsafe { p.cast::<u16>().write_volatile(value as u16) },
            // SAFETY: as above, four-byte aligned.
            _ => unsafe { p.cast::<u32>().write_volatile(value) },
        }
    }
}

fn inside(off: u16, width: u8) -> bool {
    matches!(width, 1 | 2 | 4)
        && off.is_multiple_of(u16::from(width))
        && u64::from(off) + u64::from(width) <= nic::BAR_BYTES
}

struct Granted {
    dev: pci::Device,
    regs: Mmio,
    domain: vtd::Domain,
    bar: u64,
    sentinel: dma::Region,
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

/// Claims QEMU's RTL8139C+ at 00:07.0 and the VT-d unit, resets the controller with bus
/// mastering off, turns translation on and gives the controller an empty domain over the
/// DMA reservation.
pub fn attach(boot: &crate::boot::BootInfo, top: u64) {
    if !enabled() {
        return;
    }
    let r = admit(boot, top);
    match &r {
        Ok(g) => log!(
            "nic grant: ready bar={:#x} domain={} tables={:#x} sentinel={:#x}",
            g.bar,
            g.domain.did(),
            g.domain.tables(),
            g.sentinel.phys()
        ),
        Err(e) => log!("nic grant: refused {e}"),
    }
    // SAFETY: boot CPU before any process exists; the only write.
    unsafe { (&raw mut GRANTED).write(Some(r)) };
}

/// The memory BAR bases and an enabled expansion ROM base of `f`, from its configuration
/// space (no sizing probe: these functions are not claimed).
fn memory_bases(f: &klib::pci::Function, mut each: impl FnMut(u64)) {
    let read = |off: u16| pci::config_dword(f.bdf, off).unwrap_or(0);
    let (count, rom) = match f.header.layout {
        Layout::Endpoint => (6, 0x30),
        Layout::Bridge => (2, 0x38),
        Layout::Other(_) => return,
    };
    let mut i = 0;
    while i < count {
        let lo = read(0x10 + 4 * i);
        i += 1;
        if lo & 1 != 0 {
            continue; // I/O
        }
        let mut base = u64::from(lo & !0xf);
        if lo >> 1 & 3 == 2 && i < count {
            base |= u64::from(read(0x10 + 4 * i)) << 32;
            i += 1;
        }
        each(base);
    }
    let r = read(rom);
    if r & 1 != 0 {
        each(u64::from(r & !0x7ff));
    }
}

fn admit(boot: &crate::boot::BootInfo, top: u64) -> Result<Granted> {
    // One grantable device per build: `proc::device` serves only one.
    if crate::hda::grant::enabled() {
        return Err("competing grantable device");
    }
    let functions = pci::scan().map_err(|_| "PCI scan")?;
    let bdf = Bdf::new(0, 7, 0).map_err(|_| "BDF")?;
    let f = functions
        .iter()
        .find(|f| f.bdf == bdf)
        .ok_or("absent controller")?;
    let h = &f.header;
    log!(
        "nic: found {:04x}:{:04x} rev {:02x} cmd={:#06x}",
        h.vendor,
        h.device,
        h.revision,
        h.command
    );
    let class = u32::from(h.class[0]) << 16 | u32::from(h.class[1]) << 8 | u32::from(h.class[2]);
    if (h.vendor, h.device, h.revision, class)
        != (nic::VENDOR, nic::DEVICE, nic::REVISION, nic::CLASS)
    {
        return Err("unsupported controller");
    }
    // 10ec:8139 is also a real chip; QEMU's subsystem 1af4:1100 is required before any claim.
    if pci::config_dword(bdf, 0x2c).ok() != Some(nic::SUBSYSTEM) {
        return Err("not QEMU's subsystem 1af4:1100");
    }
    // SAFETY: explicitly selected fresh QEMU fixture, started with `romfile=`: no option ROM
    // and no OVMF driver ever drove the controller, so no engine runs; bus mastering is
    // cleared next and the controller is reset before any page of ours is published.
    let mut dev = unsafe { pci::Device::claim(bdf) }.map_err(|_| "PCI claim")?;
    dev.disable_master().map_err(|_| "PCI master off")?;
    vtd_unit::share(boot, top, true, pci::last_requester())?;
    // SAFETY: same exclusive, quiescent development admission as claim.
    let bars = unsafe { dev.probe_bars() }.map_err(|_| "BAR probe")?;
    let bar = bars.iter().find(|b| b.index == 1).ok_or("BAR1 missing")?;
    if bar.kind != BarKind::Memory32 || bar.prefetchable || bar.size != nic::BAR_BYTES {
        return Err("BAR1 shape");
    }
    let base = bar.base;
    // The holder's window maps whole pages: refuse when another function's registers or
    // enabled ROM share BAR1's page.
    let mut shared = false;
    for g in &functions {
        memory_bases(g, |b| {
            let other = g.bdf != bdf || b != base;
            shared |= other && b != 0 && b / PAGE == base / PAGE;
        });
    }
    if shared {
        return Err("BAR1 shares its page with another function");
    }
    // SAFETY: QEMU PCI bus addresses are physical; the validated BAR belongs to this stopped
    // function. Called before any process exists.
    let regs = Mmio(unsafe { dev.map_bar(1, boot) }.map_err(|_| "BAR map")?);
    // SAFETY: mapped exclusive, stopped function; I/O decode and INTx stay off and the
    // controller's interrupts are masked by the reset below before bus mastering is enabled.
    unsafe { dev.enable_decode() }.map_err(|_| "PCI decode")?;
    let mut regs = regs;
    quiesce(&mut dev, &mut regs)?;
    let (lo, hi) = dma::range();
    let domain = unit(|u| {
        u.enable_root()?;
        u.add_domain(DEVFN.into(), lo, hi)
    })?;
    let sentinel = dma::alloc(OWNER, 1).map_err(|_| "sentinel allocation")?;
    poison(&sentinel);
    Ok(Granted {
        dev,
        regs,
        domain,
        bar: base,
        sentinel,
    })
}

/// Clears bus mastering and reads it back, then turns both engines and the C+ enables off,
/// resets the controller and checks they read back off.
fn quiesce(dev: &mut pci::Device, regs: &mut Mmio) -> Result<()> {
    dev.disable_master().map_err(|_| "disable master")?;
    let config = dev.config().map_err(|_| "PCI config")?;
    if config[4] & 4 != 0 {
        return Err("bus mastering still on");
    }
    nic::stop(regs)?;
    log!("nic grant: stopped bme=0 cr=0 cpcr=0 rst=0");
    Ok(())
}

/// The device if translation still enforces its domain; else why not.
pub fn isolation() -> Result<Info> {
    with(|g| {
        unit(|u| u.enforced())?;
        Ok(Info {
            bar: g.bar,
            bar_bytes: nic::BAR_BYTES,
            sentinel: g.sentinel.phys(),
        })
    })
}

/// Lets the reset controller master the bus: every request faults until `map` adds a leaf.
pub fn open() -> Result<()> {
    with(|g| {
        unit(|u| u.enforced())?;
        // SAFETY: `quiesce` reset the controller with both engines and the C+ enables off and
        // interrupts masked; INTx is disabled by enable_decode; the domain that translates
        // every request of this function has no leaf but the holder's.
        unsafe { g.dev.enable_master() }.map_err(|_| "PCI master")
    })
}

/// Maps `pages` pages from `iova` to themselves in the domain and makes them visible to the
/// unit before the holder learns of them; all or nothing.
pub fn map(iova: u64, pages: u64) -> Result<()> {
    with(|g| {
        let d = g.domain;
        unit(|u| {
            for i in 0..pages {
                if let Err(e) = u.set_leaf(&d, iova + i * PAGE, true) {
                    for j in 0..i {
                        let _ = u.set_leaf(&d, iova + j * PAGE, false);
                    }
                    u.commit(&d, false)?;
                    return Err(e);
                }
            }
            u.commit(&d, true)
        })
    })
}

/// Stops the controller (bus mastering first), clears the leaves of `bufs` (address, pages)
/// and invalidates the domain's IOTLB entries. `Ok` only when every step succeeded: only then
/// may the pages be reused. On failure the leaves are still cleared where possible.
pub fn close(bufs: &[(u64, u64)]) -> Result<()> {
    with(|g| {
        let stop = quiesce(&mut g.dev, &mut g.regs);
        let d = g.domain;
        let mut leaves = Ok(());
        let mut flush = Ok(());
        let shared = unit(|u| {
            for &(iova, pages) in bufs {
                for i in 0..pages {
                    leaves = leaves.and(u.set_leaf(&d, iova + i * PAGE, false));
                }
            }
            flush = u.commit(&d, false);
            Ok(())
        });
        let flush = shared.and(flush);
        log!(
            "nic grant: closed stop={stop:?} leaves={leaves:?} iotlb={flush:?} buffers={}",
            bufs.len()
        );
        stop.and(leaves).and(flush)
    })
}

/// Fills the sentinel with the poison pattern.
fn poison(region: &dma::Region) {
    // A region of the reservation always passes; a refusal leaves the page check to fail.
    let _ = vtd_unit::poison(region.phys(), region.bytes());
}
