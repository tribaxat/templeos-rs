//! PCI configuration space through ports 0xCF8 and 0xCFC, which every PC chipset decodes,
//! instead of the 32-bit PCI BIOS the original calls (`Kernel/PCIBIOS.HC`). Only this
//! module touches the two ports.
// shortcut: registers 0x100 and up (PCI Express extended space) are out of reach; TempleOS
// reads none. Use ECAM from the MCFG table if a driver needs them.
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use klib::pci::{self, Bar, Bdf, CommandMode, ConfigOp, Function, Header};
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::instructions::port::Port;

static CONFIG_LOCK: AtomicBool = AtomicBool::new(false);
// Claims intentionally survive a dropped Device. Releasing one requires a
// future proven-stop/reset protocol; dropping a Rust value never stops DMA.
static CLAIMS: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // Error details will be consumed by the controller drivers.
pub enum Error {
    Config(pci::Error),
    Busy,
    Claimed,
    NoSlots,
    Offline,
    Mmio(&'static str),
    Command(pci::CommandFailure),
}

struct Config;
struct Unlock;
impl Drop for Unlock {
    fn drop(&mut self) {
        CONFIG_LOCK.store(false, Ordering::Release);
    }
}

fn with_config<T>(f: impl FnOnce(&mut Config) -> Result<T, Error>) -> Result<T, Error> {
    without_interrupts(|| {
        CONFIG_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| Error::Busy)?;
        let _unlock = Unlock;
        f(&mut Config)
    })
}

impl Config {
    fn access(&mut self, bdf: Bdf, op: ConfigOp) -> Result<u32, pci::Error> {
        op.validate()?;
        match op {
            ConfigOp::Read(offset) => Ok(self.read(bdf.config_address(offset)?)),
            ConfigOp::Write(offset, value) => {
                self.write(bdf.config_address(offset)?, offset, value, 4);
                Ok(0)
            }
            ConfigOp::Command(value) => {
                self.write(bdf.config_address(4)?, 4, u32::from(value), 2);
                Ok(0)
            }
        }
    }

    fn read(&mut self, selector: u32) -> u32 {
        // SAFETY: Config is private and constructed only while CONFIG_LOCK is
        // held with interrupts off; every CF8/CFC access uses this same lock.
        unsafe {
            Port::<u32>::new(0xCF8).write(selector);
            Port::<u32>::new(0xCFC).read()
        }
    }

    fn write(&mut self, selector: u32, offset: u16, value: u32, bytes: u32) {
        // SAFETY: same serialized configuration transaction as read. Command
        // callers use bytes=2, so W1C Status is never written by a probe.
        unsafe {
            Port::<u32>::new(0xCF8).write(selector);
            let port = 0xCFC + (offset & 3);
            match bytes {
                1 => Port::<u8>::new(port).write(value as u8),
                2 => Port::<u16>::new(port).write(value as u16),
                _ => Port::<u32>::new(port).write(value),
            }
        }
    }

    fn header(&mut self, bdf: Bdf) -> Result<[u8; 64], Error> {
        let mut bytes = [0; 64];
        for (i, word) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let selector = bdf.config_address(i as u16 * 4).map_err(Error::Config)?;
            word.copy_from_slice(&self.read(selector).to_le_bytes());
        }
        Ok(bytes)
    }
}

fn claimed(selector: u32) -> bool {
    CLAIMS
        .iter()
        .any(|c| c.load(Ordering::Relaxed) == selector & !0xff)
}

fn addr(bus: i64, dev: i64, fun: i64, rg: i64) -> u32 {
    0x8000_0000 | ((bus & 0xFF) << 16 | (dev & 0x1F) << 11 | (fun & 7) << 8 | rg & 0xFC) as u32
}

/// The 32-bit register that holds byte `rg`, shifted so that byte is the lowest.
pub fn read(bus: i64, dev: i64, fun: i64, rg: i64) -> u32 {
    // Legacy ABI has no contention error channel. Fail as an absent function;
    // never spin in an interrupt or expose another CPU's temporary BAR probe.
    with_config(|cfg| Ok(cfg.read(addr(bus, dev, fun, rg)) >> ((rg & 3) * 8))).unwrap_or(u32::MAX)
}

/// One configuration dword of `bdf`, read-only, before any claim.
pub fn config_dword(bdf: Bdf, offset: u16) -> Result<u32, Error> {
    with_config(|cfg| Ok(cfg.read(bdf.config_address(offset).map_err(Error::Config)?)))
}

/// Writes the low `bytes` bytes of `val` at register byte `rg`.
pub fn write(bus: i64, dev: i64, fun: i64, rg: i64, val: i64, bytes: u32) {
    // Owned functions cannot be reprogrammed through the compatibility ABI.
    let _ = with_config(|cfg| {
        let selector = addr(bus, dev, fun, rg);
        if claimed(selector) {
            return Err(Error::Claimed);
        }
        cfg.write(selector, (rg & 3) as u16, val as u32, bytes);
        Ok(())
    });
}

/// Read-only discovery. Each 64-byte snapshot holds the config lock briefly;
/// no callbacks, yields, retries or allocations run while it is held.
pub fn scan() -> Result<Vec<Function>, Error> {
    // Preserve contention separately from an inaccessible function.
    let mut failure = None;
    let result = pci::scan(|bdf| {
        with_config(|cfg| cfg.header(bdf)).map_err(|e| {
            failure = Some(e);
            pci::Error::Access
        })
    });
    result.map_err(|e| failure.unwrap_or(Error::Config(e)))
}

/// The highest requester ID a function answers on; the last one of bus 0 when the scan fails.
pub fn last_requester() -> u16 {
    let ids = scan().map(|fs| fs.iter().map(|f| f.bdf.requester()).max());
    ids.ok().flatten().unwrap_or(0xff)
}

/// `sys_pci_busses` in place of the PCI BIOS's last bus plus one (KStart16.HC:147-156):
/// the last bus a function answers on, plus one. Stays 256, as the original's fallback,
/// when the scan fails.
pub fn set_bus_count() {
    match scan() {
        Ok(fs) => {
            let n = fs
                .iter()
                .map(|f| u16::from(f.bdf.bus()) + 1)
                .max()
                .unwrap_or(1);
            // SAFETY: called once at boot, before any HolyC task reads the global.
            unsafe { crate::api::sys_pci_busses = n };
        }
        Err(e) => crate::log!("pci: scan failed, sys_pci_busses stays 256: {e:?}"),
    }
}

/// Exclusive function authority. Fields are private and it is neither Clone nor
/// Copy. Legacy PCI writes are refused for every claimed BDF, even after drop.
#[allow(dead_code)]
pub struct Device {
    bdf: Bdf,
    header: Header,
    offline: bool,
    bars: Vec<Bar>,
    mapped_memory: bool,
}

#[allow(dead_code)]
impl Device {
    pub fn bdf(&self) -> Bdf {
        self.bdf
    }

    /// # Safety
    /// The caller has quiesced the function, its firmware owner and all users,
    /// has proven no DMA is in flight, and may safely restore the saved Command
    /// state after a probe. A disabled bus-master bit alone is not such proof.
    pub unsafe fn claim(bdf: Bdf) -> Result<Self, Error> {
        with_config(|cfg| {
            let key = bdf.config_address(0).map_err(Error::Config)?;
            if claimed(key) {
                return Err(Error::Claimed);
            }
            let header = Header::decode(&cfg.header(bdf)?)
                .map_err(Error::Config)?
                .ok_or(Error::Offline)?;
            if header.layout.bar_count() == 0 {
                return Err(Error::Config(pci::Error::Unsupported));
            }
            let slot = CLAIMS
                .iter()
                .find(|c| c.load(Ordering::Relaxed) == 0)
                .ok_or(Error::NoSlots)?;
            slot.store(key, Ordering::Relaxed);
            Ok(Self {
                bdf,
                header,
                offline: false,
                bars: Vec::new(),
                mapped_memory: false,
            })
        })
    }

    /// # Safety
    /// Quiesce the device and all users again before EACH probe, including after
    /// a previously mapped BAR was used. All claim safety conditions still hold.
    pub unsafe fn probe_bars(&mut self) -> Result<&[Bar], Error> {
        if self.offline {
            return Err(Error::Offline);
        }
        let result = with_config(|cfg| {
            pci::probe_bars(self.header.layout, |op| {
                pci::checked_access(self.identity(), op, |request| cfg.access(self.bdf, request))
            })
            .map_err(Error::Config)
        });
        match result {
            Ok(bars) => {
                self.bars = bars;
                self.mapped_memory = false;
                Ok(&self.bars)
            }
            Err(Error::Busy) => Err(Error::Busy),
            Err(e) => {
                self.bars.clear();
                self.mapped_memory = false;
                if matches!(
                    e,
                    Error::Config(pci::Error::RestoreFailed | pci::Error::Access)
                ) {
                    self.offline = true;
                }
                Err(e)
            }
        }
    }

    /// Read-only copy of the whole conventional configuration space, for a driver
    /// that walks its capability list (virtio-net). One lock hold, no callbacks.
    pub fn config(&self) -> Result<[u8; 256], Error> {
        with_config(|cfg| {
            let mut bytes = [0; 256];
            for (i, word) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let selector = self
                    .bdf
                    .config_address(i as u16 * 4)
                    .map_err(Error::Config)?;
                word.copy_from_slice(&cfg.read(selector).to_le_bytes());
            }
            Ok(bytes)
        })
    }

    fn identity(&self) -> u32 {
        u32::from(self.header.vendor) | (u32::from(self.header.device) << 16)
    }

    fn command_mode(&mut self, mode: CommandMode) -> Result<u16, Error> {
        if matches!(mode, CommandMode::EnableDecode | CommandMode::EnableMaster) {
            if self.offline {
                return Err(Error::Offline);
            }
            if self.header.layout != pci::Layout::Endpoint {
                return Err(Error::Config(pci::Error::Unsupported));
            }
            if !self.mapped_memory {
                return Err(Error::Config(pci::Error::InvalidBar));
            }
        }
        let identity = self.identity();
        // Busy is returned BEFORE this closure runs: no register or offline
        // state changes on transient contention. All hardware failures below
        // retain the claim and make offline sticky in the production policy.
        with_config(|cfg| {
            pci::set_command(mode, &mut self.offline, identity, |op| {
                cfg.access(self.bdf, op)
            })
            .map_err(Error::Command)
        })
    }

    /// Enable memory decode with bus mastering and legacy INTx disabled.
    /// # Safety
    /// Before EACH call the caller has independently established firmware/device
    /// quiescence, exclusive ownership and drained prior DMA, and has validated
    /// and mapped this function's registers with the required cache attributes.
    /// Interrupt/service policy (including MSI/MSI-X masking) is established.
    /// This is not firmware takeover or a way to establish initial quiescence.
    pub unsafe fn enable_decode(&mut self) -> Result<(), Error> {
        self.command_mode(CommandMode::EnableDecode).map(|_| ())
    }

    /// Enable ONLY bus mastering after enable_decode; preserve all other bits.
    /// # Safety
    /// All enable_decode preconditions still hold, including MSE=1, I/O=0 and
    /// INTx disabled from that stage. DMA registers are correctly
    /// programmed with validated, pinned, controller-owned buffers obeying all
    /// alignment/address limits. Keep those allocations alive through completion
    /// or separately proven stop/reset, including every error/containment path.
    /// The interrupt/service policy is ready before hardware can initiate DMA.
    pub unsafe fn enable_master(&mut self) -> Result<(), Error> {
        self.command_mode(CommandMode::EnableMaster).map(|_| ())
    }

    /// Clear ONLY bus mastering, preserving memory decode for controller stop
    /// registers and all other Command bits. Not proof of drained DMA; never
    /// releases memory/claim or clears offline. Failure attempts full disable.
    pub fn disable_master(&mut self) -> Result<(), Error> {
        self.command_mode(CommandMode::DisableMaster).map(|_| ())
    }

    /// Clear I/O/memory decode and mastering and request INTx masking. The returned
    /// word reports actual INTx-disable support (bit 10 may remain zero on legacy
    /// functions). Never proves DMA has drained and
    /// never releases allocations or the claim. May run while offline; success
    /// does not bring the Device online. MSI/MSI-X masking is not performed here.
    pub fn disable(&mut self) -> Result<u16, Error> {
        self.command_mode(CommandMode::Disabled)
    }

    /// # Safety
    /// See paging::map_mmio. In particular, the BAR's PCI bus address must be its
    /// physical address, the function must be quiescent, and only CPU0 may be
    /// using the page tables (there is no cross-core TLB shootdown yet).
    pub unsafe fn map_bar(
        &mut self,
        index: u8,
        boot: &crate::boot::BootInfo,
    ) -> Result<*mut u8, Error> {
        if self.offline {
            return Err(Error::Offline);
        }
        let bar = self
            .bars
            .iter()
            .find(|b| b.index == index)
            .ok_or(Error::Config(pci::Error::InvalidBar))?;
        if bar.kind == pci::BarKind::Io {
            return Err(Error::Config(pci::Error::Unsupported));
        }
        // SAFETY: the caller upholds the documented paging/ownership contract;
        // this BAR came from a successful probe of the exclusively claimed BDF.
        let address =
            unsafe { crate::paging::map_mmio(bar.base, bar.size, boot) }.map_err(Error::Mmio)?;
        self.mapped_memory = true;
        Ok(address)
    }
}
