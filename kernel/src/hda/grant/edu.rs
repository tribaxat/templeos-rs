//! AD22.1 (#759): QEMU's `edu` device (1234:11e8) at 00:08.0 as a second DMA function in its
//! own VT-d domain beside the HD Audio grant. The kernel drives it from the scheduler's fault
//! poll, one step at a time and never waiting: its engine reads the sentinel page, which only
//! this domain maps, writes that copy to its own page, then writes a page the HD Audio holder
//! was granted, which must fault with requester 0040 while the holder keeps running, and once
//! that holder released its grant writes its own page again. Debug builds with
//! `KERNEL_IOMMU_EDU=qemu` and the HD Audio grant only. The device stays for the boot.
use super::Result;
use crate::iommu_probe::SharedUnit;
use crate::{boot::BootInfo, dma, log, pci};
use klib::dma::Owner;
use klib::pci::{BarKind, Bdf};

/// 00:08.0, so requester 0040.
const DEVFN: u8 = 8 << 3;
const BAR_BYTES: u64 = 1 << 20;
/// The engine's registers and its 4 KiB buffer at device address 0x40000.
const SRC: usize = 0x80;
const DST: usize = 0x88;
const CNT: usize = 0x90;
const CMD: usize = 0x98;
const BUF: u64 = 0x4_0000;
/// CMD: start (clear again when done) and direction (set: buffer to RAM).
const RUN: u64 = 1;
const TO_RAM: u64 = 2;

pub fn enabled() -> bool {
    option_env!("KERNEL_IOMMU_EDU") == Some("qemu") && super::enabled()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Reading the sentinel into the buffer.
    Read,
    /// Writing the buffer to its own page.
    Own,
    /// Waiting for a page the HD Audio holder holds.
    Cross,
    /// Writing that page, whose bytes must not become the sentinel's.
    Check(u64),
    /// Waiting for the holder's release.
    Release,
    /// Writing its own page again after the release.
    Again,
    Done,
}

pub struct Edu {
    dev: pci::Device,
    regs: *mut u8,
    sentinel: u64,
    own: dma::Region,
    stage: Stage,
}

/// Claims the device, gives it a domain whose only leaves are `sentinel` and a page of its
/// own, lets it master the bus and starts the first read.
pub fn attach(boot: &BootInfo, unit: &mut SharedUnit, sentinel: u64) -> Result<Edu> {
    let bdf = Bdf::new(0, 8, 0).map_err(|_| "edu BDF")?;
    let functions = pci::scan().map_err(|_| "PCI scan")?;
    let f = functions
        .iter()
        .find(|f| f.bdf == bdf)
        .ok_or("absent edu")?;
    if (f.header.vendor, f.header.device) != (0x1234, 0x11e8) {
        return Err("not QEMU's edu at 00:08.0");
    }
    // SAFETY: the fresh QEMU fixture's edu, which no firmware driver uses and whose engine
    // runs only when started; bus mastering is cleared next. CPU0 alone owns the page
    // tables here. Debug builds only.
    let mut dev = unsafe { pci::Device::claim(bdf) }.map_err(|_| "edu claim")?;
    dev.disable_master().map_err(|_| "edu master off")?;
    // SAFETY: the same exclusive, quiescent admission.
    let bars = unsafe { dev.probe_bars() }.map_err(|_| "edu BAR probe")?;
    let bar = bars
        .iter()
        .find(|b| b.index == 0)
        .ok_or("edu BAR0 missing")?;
    if bar.kind != BarKind::Memory32 || bar.prefetchable || bar.size != BAR_BYTES {
        return Err("edu BAR0 shape");
    }
    // SAFETY: the validated BAR of this stopped, claimed function, mapped before APs exist.
    let regs = unsafe { dev.map_bar(0, boot) }.map_err(|_| "edu BAR map")?;
    // SAFETY: mapped, exclusive, stopped function; edu raises no interrupt unless asked.
    unsafe { dev.enable_decode() }.map_err(|_| "edu decode")?;
    let (base, end) = dma::range();
    let domain = unit.add_domain(DEVFN.into(), base, end)?;
    let own = dma::alloc(Owner::Hda, 1).map_err(|_| "edu allocation")?;
    unit.set_leaf(&domain, sentinel, true)?;
    unit.set_leaf(&domain, own.phys(), true)?;
    unit.commit(&domain, true)?;
    let mut e = Edu {
        dev,
        regs,
        sentinel,
        own,
        stage: Stage::Read,
    };
    if e.id() & 0xff != 0xed {
        return Err("edu identification");
    }
    // SAFETY: the engine is idle; the domain that translates every request of this function
    // maps only the sentinel and the page it owns.
    unsafe { e.dev.enable_master() }.map_err(|_| "edu master")?;
    e.start(sentinel, BUF);
    log!(
        "edu: domain={} sid={:04x} sentinel={sentinel:#x} own={:#x}",
        domain.did(),
        domain.sid(),
        e.own.phys()
    );
    Ok(e)
}

impl Edu {
    /// The identification register: 0x010000ed for version 1.0. QEMU answers only 4-byte
    /// reads below 0x80.
    fn id(&self) -> u32 {
        // SAFETY: the aligned first register of the mapped 1 MiB BAR0.
        unsafe { self.regs.cast::<u32>().read_volatile() }
    }

    fn read(&self, off: usize) -> u64 {
        assert!((SRC..=CMD).contains(&off) && off.is_multiple_of(8));
        // SAFETY: an aligned register of the mapped 1 MiB BAR0.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().read_volatile() }
    }

    fn write(&self, off: usize, v: u64) {
        assert!((SRC..=CMD).contains(&off) && off.is_multiple_of(8));
        // SAFETY: an aligned engine register of the mapped BAR0; written only while idle.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().write_volatile(v) }
    }

    /// Copies 4 KiB from `src` to `dst`: from RAM to the buffer when `dst` is `BUF`, else
    /// from the buffer to RAM. QEMU's engine stops the VM on a range outside its buffer.
    fn start(&self, src: u64, dst: u64) {
        self.write(SRC, src);
        self.write(DST, dst);
        self.write(CNT, 4096);
        self.write(CMD, RUN | if dst == BUF { 0 } else { TO_RAM });
    }

    /// Whether the reservation page `page` holds the sentinel's bytes, which the engine's
    /// buffer holds.
    fn copied_to(&self, page: u64) -> bool {
        let (own, sentinel) = (page as *const u8, self.sentinel as *const u8);
        (0..4096).all(|i| {
            // SAFETY: an identity-mapped reservation page that this module or the HD Audio
            // holder holds; a racing device write changes only the value read.
            let a = unsafe { own.wrapping_add(i).read_volatile() };
            // SAFETY: the grant's sentinel page, identity-mapped; only the engine reads it.
            let b = unsafe { sentinel.wrapping_add(i).read_volatile() };
            a == b
        })
    }

    /// One step, when the engine is idle. `granted` is a page the HD Audio holder holds now.
    pub fn step(&mut self, granted: Option<u64>) {
        if self.read(CMD) & RUN != 0 {
            return;
        }
        self.stage = match self.stage {
            Stage::Read => {
                self.start(BUF, self.own.phys());
                Stage::Own
            }
            Stage::Own | Stage::Again => {
                let ok = self.copied_to(self.own.phys());
                let when = if self.stage == Stage::Own {
                    ""
                } else {
                    " after release"
                };
                log!(
                    "edu: own page{when} {} page={:#x}",
                    if ok { "written" } else { "differs" },
                    self.own.phys()
                );
                match (ok, self.stage) {
                    (true, Stage::Own) => Stage::Cross,
                    _ => Stage::Done,
                }
            }
            Stage::Cross => match granted {
                Some(page) => {
                    log!("edu: write to granted page={page:#x}");
                    self.start(BUF, page);
                    Stage::Check(page)
                }
                None => Stage::Cross,
            },
            Stage::Check(page) => {
                // Freed pages carry the sentinel's pattern too, so only a held page is checked.
                let verdict = if granted != Some(page) {
                    "released before check"
                } else if self.copied_to(page) {
                    "overwritten"
                } else {
                    "kept"
                };
                log!("edu: granted page {verdict} page={page:#x}");
                Stage::Release
            }
            Stage::Release if granted.is_none() => {
                // SAFETY: its own reservation page; the engine is idle.
                unsafe { (self.own.phys() as *mut u8).write_bytes(0, 4096) };
                self.start(BUF, self.own.phys());
                Stage::Again
            }
            s => s,
        };
    }
}
