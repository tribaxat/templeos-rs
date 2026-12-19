//! QEMU-only AHCI disk: one SATA port, slot zero, polled DMA with a 128 KiB bounce.
//! The development admission assumptions match the NVMe route: firmware has no
//! command outstanding at ExitBootServices, and the emulated HBA reset stops its
//! engines before we publish memory. This is NOT a physical-hardware takeover.
use crate::{dma, iommu_probe, log, pci, ramdisk, timer};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering, compiler_fence};
use klib::ahci::{self as a, Hba, Operation, Port, PortDma, Region, TaskFile};
use klib::blk;
use klib::dma::Owner;
use klib::dsk::{self, Op, Throw};
use klib::hc::*;
use klib::pci::{Bar, Bdf, Controller};

const TRANSFER: usize = 128 * 1024;
const POLLS: u32 = 10_000_000;
const ERROR_IS: u32 = (1 << 30) | (1 << 29) | (1 << 28) | (1 << 27) | (1 << 26) | (1 << 24);
type Result<T> = core::result::Result<T, &'static str>;
type Attached = (pci::Device, *mut u8, Bar, Bdf);

// SAFETY: attach is on CPU0 before AP startup; start is on Adam before other disk
// users. Subsequent I/O/forget is CPU0 only, with interrupts off and without yielding,
// as required by the existing klib::dsk dispatch and its lack of drive locks.
static mut ATTACHED: Vec<Attached> = Vec::new();
static mut DISK: Option<Ahci> = None;
static mut BD: *mut CBlkDev = core::ptr::null_mut();
static ARMED: AtomicBool = AtomicBool::new(false);
// First completed flush is logged once, as evidence that FLUSH CACHE EXT is issued.
static FLUSHED: AtomicBool = AtomicBool::new(false);
const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_AHCI_FAULT")
} else {
    None
};

struct Ahci {
    pci: pci::Device,
    regs: *mut u8,
    bar: Bar,
    port: usize,
    hba: Hba,
    mem: dma::Region,
    layout: PortDma,
    dev: blk::Dev,
    offline: bool,
    /// Its own VT-d domain in a confined build (#760): the page of the command list, the
    /// received FIS and the command table stays mapped, bounce pages only while their
    /// command runs.
    dma: Option<iommu_probe::Storage>,
    /// Bounce pages mapped by the largest command so far: whether `forge` aims at a page an
    /// earlier command had mapped.
    widest: usize,
}

/// Map admitted emulated controllers before page tables are shared with APs.
pub fn attach(boot: &crate::boot::BootInfo) {
    if FAULT.is_some_and(|f| {
        !matches!(
            f,
            "timeout" | "frozen" | "status" | "short" | "offline" | "flush" | "forge"
        )
    }) {
        log!("ahci: refused unknown development fault");
        return;
    }
    let Ok(functions) = pci::scan() else {
        log!("ahci: PCI scan failed");
        return;
    };
    for f in functions
        .iter()
        .filter(|f| f.header.controller() == Some(Controller::Ahci))
        .take(8)
    {
        if option_env!("KERNEL_AHCI") != Some("qemu")
            || (f.header.vendor, f.header.device) != (0x8086, 0x2922)
        {
            log!(
                "ahci: refused, firmware quiescence unproven bdf={:?}",
                f.bdf
            );
            continue;
        }
        // 8086:2922 is also real ICH9 silicon. QEMU gives it its default subsystem
        // 1af4:1100 (Red Hat / QEMU); anything else is refused before any claim or write.
        let subsystem = pci::config_dword(f.bdf, 0x2c);
        if subsystem.as_ref().ok() != Some(&0x1100_1af4) {
            log!(
                "ahci: refused, subsystem {subsystem:x?} is not QEMU's bdf={:?}",
                f.bdf
            );
            continue;
        }
        // SAFETY: explicit QEMU-only development admission above; OVMF's synchronous
        // disk requests have finished. No kernel driver owns this function. Reset
        // in initialize stops all ports before our DMA addresses are installed.
        let mapped = unsafe {
            pci::Device::claim(f.bdf).and_then(|mut dev| {
                let bar = *dev
                    .probe_bars()?
                    .iter()
                    .find(|b| b.index == 5)
                    .ok_or(pci::Error::Config(klib::pci::Error::InvalidBar))?;
                if bar.kind != klib::pci::BarKind::Memory32 || bar.prefetchable || bar.size < 0x180
                {
                    return Err(pci::Error::Config(klib::pci::Error::InvalidBar));
                }
                let regs = dev.map_bar(5, boot)?;
                dev.enable_decode()?;
                Ok((dev, regs, bar, f.bdf))
            })
        };
        match mapped {
            Ok(mapped) => {
                log!("ahci: admitted QEMU bdf={:?}", f.bdf);
                // SAFETY: boot CPU before task execution.
                unsafe {
                    if let Some(v) = (&raw mut ATTACHED).as_mut() {
                        v.push(mapped);
                    }
                }
            }
            Err(e) => log!("ahci: attach failed {e:?}"),
        }
    }
}

fn read(regs: *mut u8, bar: Bar, off: usize) -> Result<u32> {
    if off & 3 != 0 || off.checked_add(4).is_none_or(|e| e as u64 > bar.size) {
        return Err("MMIO range");
    }
    // SAFETY: mapped strong-UC BAR, aligned range checked above.
    let value = unsafe { regs.add(off).cast::<u32>().read_volatile() };
    if value == u32::MAX {
        Err("MMIO all ones")
    } else {
        Ok(value)
    }
}
fn write(regs: *mut u8, bar: Bar, off: usize, value: u32) -> Result<()> {
    if off & 3 != 0 || off.checked_add(4).is_none_or(|e| e as u64 > bar.size) {
        return Err("MMIO range");
    }
    // SAFETY: exclusive mapped BAR and checked aligned register.
    unsafe {
        regs.add(off).cast::<u32>().write_volatile(value);
    }
    Ok(())
}

/// HPET deadline plus finite poll and frozen-clock bounds. No yield inside dsk.
fn wait(mut step: impl FnMut() -> Result<bool>, frozen: bool) -> Result<()> {
    let end = timer::hpet_after(1_000_000);
    let mut last = timer::hpet();
    let mut same = 0u32;
    for _ in 0..POLLS {
        if step()? {
            return Ok(());
        }
        let now = if frozen { last } else { timer::hpet() };
        if now >= end {
            return Err("timeout");
        }
        if now == last {
            same += 1;
            if same == 1_000_000 {
                return Err("frozen clock");
            }
        } else {
            last = now;
            same = 0;
        }
        core::hint::spin_loop();
    }
    Err("poll budget")
}

fn initialize(
    mut pci: pci::Device,
    regs: *mut u8,
    bar: Bar,
    bdf: Bdf,
) -> core::result::Result<Ahci, (pci::Device, &'static str)> {
    let setup = (|| {
        let hba = Hba::decode(
            read(regs, bar, 0)?,
            read(regs, bar, 4)?,
            read(regs, bar, 12)?,
            read(regs, bar, 16)?,
        )
        .map_err(|_| "HBA registers")?;
        for port in 0..32 {
            if hba.ports & (1 << port) != 0 {
                hba.port_registers(&bar, port).map_err(|_| "ABAR extent")?;
            }
        }
        // Choose using firmware's completed signature. Reset makes PxSIG
        // undefined until a D2H FIS is received with FRE set.
        for port in 0..32 {
            if hba.ports & (1 << port) == 0 {
                continue;
            }
            let base = 0x100 + port as usize * 0x80;
            let ssts = read(regs, bar, base + 0x28)?;
            if ssts & 15 != 3 || read(regs, bar, base + 0x24)? != 0x101 {
                continue;
            }
            write(regs, bar, 4, 0x8000_0001)?;
            wait(|| Ok(read(regs, bar, 4)? & 1 == 0), false)?;
            write(regs, bar, 4, 0x8000_0000)?;
            return Ok((hba, base));
        }
        Err("no SATA disk")
    })();
    let (hba, port) = match setup {
        Ok(v) => v,
        Err(e) => return Err((pci, e)),
    };
    let allocation = (|| {
        let pages = PortDma::pages(TRANSFER).map_err(|_| "DMA budget")?;
        let mem = dma::alloc(Owner::Ahci, pages).map_err(|_| "no DMA memory")?;
        let (base, _) = dma::range();
        let first = mem.phys().checked_sub(base).ok_or("DMA base")? / 4096;
        let layout = PortDma::new(base, first as usize, TRANSFER, hba.address64)
            .map_err(|_| "DMA layout")?;
        if mem.bytes() != pages * 4096
            || layout.command_list.address != mem.phys()
            || layout.bounce.address.checked_add(TRANSFER as u64)
                != mem.phys().checked_add(mem.bytes() as u64)
        {
            return Err("DMA backing");
        }
        Ok((mem, layout))
    })();
    let (mem, layout) = match allocation {
        Ok(v) => v,
        Err(e) => return Err((pci, e)),
    };
    // #760: the controller's own domain, holding only the port's metadata page, before the
    // HBA may master.
    let confined = iommu_probe::Storage::attach("ahci", bdf).and_then(|c| {
        if let Some(c) = &c {
            c.map(&[layout.command_list.address])?;
        }
        Ok(c)
    });
    let dma = match confined {
        Ok(c) => c,
        Err(e) => {
            log!("ahci: refused without its IOMMU domain: {e}");
            return Err((pci, "storage unconfined"));
        }
    };
    let program = (|| {
        // Reset must leave both engines stopped before CLB/FB writes.
        if read(regs, bar, port + 0x18)? & 0xc011 != 0 {
            return Err("engines not stopped");
        }
        for (off, address) in [
            (0, layout.command_list.address),
            (8, layout.received_fis.address),
        ] {
            write(regs, bar, port + off, address as u32)?;
            write(regs, bar, port + off + 4, (address >> 32) as u32)?;
        }
        write(regs, bar, port + 0x14, 0)?;
        write(regs, bar, port + 0x10, u32::MAX)?;
        write(regs, bar, port + 0x30, u32::MAX)?;
        // SAFETY: reset finished, engines stopped, owned zero-filled pinned DMA
        // addresses installed, interrupts masked, below the controller address limit.
        unsafe { pci.enable_master() }.map_err(|_| "bus mastering")?;
        Ok(())
    })();
    if let Err(e) = program {
        return Err((pci, e));
    }
    let mut d = Ahci {
        pci,
        regs,
        bar,
        port,
        hba,
        mem,
        layout,
        dev: blk::Dev {
            blk_size: 512,
            blocks: 1,
            read_only: false,
        },
        offline: false,
        dma,
        widest: 0,
    };
    let identify = (|| {
        d.start_port()?;
        let buffer = Region {
            bytes: 512,
            ..d.layout.bounce
        };
        let cmd = a::identify_command(d.layout.command_table.address, buffer, hba.address64)
            .map_err(|_| "identify command")?;
        d.execute(cmd, &[buffer], None)?;
        // SAFETY: owned bounce buffer after completed IDENTIFY, exactly 512 bytes.
        let bytes = unsafe { core::slice::from_raw_parts(buffer.address as *const u8, 512) };
        d.dev = a::identify(bytes).map_err(|_| "IDENTIFY geometry/features unsupported")?;
        // Second QEMU-only check, before anything is mounted or written.
        if !a::identify_model(bytes).is_some_and(|m| m.starts_with(b"QEMU HARDDISK")) {
            return Err("IDENTIFY model is not QEMU HARDDISK");
        }
        log!(
            "ahci: SATA port={} blocks={} sector=512 bounce={} pages={}",
            (port - 0x100) / 0x80,
            d.dev.blocks,
            TRANSFER,
            d.mem.bytes() / 4096
        );
        Ok(())
    })();
    match identify {
        Ok(()) => Ok(d),
        Err(e) => {
            d.fail(e);
            Err((d.pci, e))
        }
    }
}

impl Ahci {
    fn r(&self, off: usize) -> Result<u32> {
        read(self.regs, self.bar, self.port + off)
    }
    fn w(&self, off: usize, value: u32) -> Result<()> {
        write(self.regs, self.bar, self.port + off, value)
    }
    fn start_port(&self) -> Result<()> {
        self.w(0x18, self.r(0x18)? | 0x10)?;
        wait(
            || {
                if self.r(0x18)? & (1 << 14) == 0 {
                    return Ok(false);
                }
                match TaskFile::decode(self.r(0x20)?) {
                    TaskFile::Busy => Ok(false),
                    // QEMU ahci_reset_port sets status=SEEK|WRERR, error=1
                    // for a disk's reset diagnostic FIS. It is not a command
                    // completion. Admit only this exact reset value for IDENTIFY.
                    // Valid only because admission is QEMU-only (attach: ID and
                    // subsystem; IDENTIFY model); real HBAs report it differently.
                    TaskFile::Failed {
                        status: 0x30,
                        error: 1,
                    } => Ok(true),
                    TaskFile::Failed { .. } => Err("start task error"),
                    TaskFile::Ready => Ok(true),
                }
            },
            false,
        )?;
        Port::decode(self.r(0x18)?, self.r(0x20)?, self.r(0x28)?, self.r(0x24)?)
            .and_then(|p| p.sata_ready())
            .map_err(|_| "SATA signature/link")?;
        self.w(0x18, self.r(0x18)? | 1)?;
        wait(|| Ok(self.r(0x18)? & (1 << 15) != 0), false)
    }
    fn fail(&mut self, reason: &str) {
        self.offline = true;
        if self.pci.disable_master().is_err() {
            let _ = self.pci.disable();
        }
        log!(
            "ahci: offline reason={reason}; {} DMA pages retained/quarantined",
            self.mem.bytes() / 4096
        );
    }
    /// Runs `cmd`, whose PRDT names `regions`. In a confined build (#760) their pages are
    /// mapped before the command is issued and cleared and invalidated after it completed,
    /// or after bus mastering went off; a fault of the HBA in between fails the command.
    fn execute(&mut self, cmd: a::Command, regions: &[Region], fault: Option<&str>) -> Result<()> {
        // `forge` (a read of one page at most): the PRD names the second bounce page, which
        // this command does not map and an earlier, larger one did.
        let forged = (fault == Some("forge")).then(|| self.layout.bounce.address + 4096);
        if let Some(p) = forged {
            log!("ahci: forging page={p:#x} widest={}", self.widest);
            let _ = iommu_probe::poison(p, 4096); // a refusal shows in the check below
        }
        let r = self.execute_once(cmd, regions, fault, forged);
        if let Some(p) = forged {
            match iommu_probe::page_intact(p) {
                Ok(()) => log!("ahci: forged page unchanged bytes=4096 page={p:#x}"),
                Err(e) => log!("ahci: forged page {p:#x}: {e}"),
            }
        }
        r
    }

    fn execute_once(
        &mut self,
        cmd: a::Command,
        regions: &[Region],
        fault: Option<&str>,
        forged: Option<u64>,
    ) -> Result<()> {
        if self.offline {
            return Err("offline");
        }
        if cmd.table.len() > self.layout.command_table.bytes || cmd.bytes > TRANSFER {
            return Err("command extent");
        }
        let mut pages = [0; iommu_probe::COMMAND_PAGES];
        let mut n = 0;
        for p in regions
            .iter()
            .flat_map(|r| klib::vtd::span(r.address, r.bytes))
        {
            *pages.get_mut(n).ok_or("command extent")? = p;
            n += 1;
        }
        let pages = &pages[..n];
        if let Some(Err(e)) = self.dma.as_ref().map(|c| c.map(pages)) {
            self.fail(e);
            return Err(e);
        }
        self.widest = self.widest.max(n);
        let result = self.issue(&cmd, fault, forged);
        if let Err(e) = result {
            self.fail(e); // bus mastering off before the leaves go
        }
        match self.dma.as_ref().map(|c| c.release(pages)) {
            None | Some(Ok(())) => result,
            Some(Err(iommu_probe::FAULTED)) => result.and(Err(iommu_probe::FAULTED)),
            Some(Err(e)) => {
                self.fail(e);
                Err(e)
            }
        }
    }

    fn issue(&self, cmd: &a::Command, fault: Option<&str>, forged: Option<u64>) -> Result<()> {
        {
            let tfd = self.r(0x20)?;
            // QEMU's reset diagnostic before IDENTIFY; QEMU-only admission, see start_port.
            let reset_identify = cmd.table[2] == 0xec && tfd == 0x130;
            if self.r(0x38)? != 0 || self.r(0x34)? != 0 || (!reset_identify && tfd & 0xa9 != 0) {
                return Err("port busy/error");
            }
            if self.r(0x18)? & 0xc011 != 0xc011 || self.r(0x28)? & 0xf0f != 0x103 {
                return Err("port/link offline");
            }
            // SAFETY: exclusive retained region; lengths bounded above. Clear old FIS
            // and PRDBC before publishing slot zero. Engines have no outstanding command.
            unsafe {
                (self.layout.received_fis.address as *mut u8).write_bytes(0, 256);
                for (i, b) in cmd.table.iter().enumerate() {
                    (self.layout.command_table.address as *mut u8)
                        .add(i)
                        .write_volatile(*b);
                }
                for (i, b) in cmd.header.iter().enumerate() {
                    (self.layout.command_list.address as *mut u8)
                        .add(i)
                        .write_volatile(*b);
                }
                if fault == Some("status") {
                    (self.layout.command_table.address as *mut u8)
                        .add(2)
                        .write_volatile(0xff);
                }
                if let Some(p) = forged {
                    // The first PRD's data base, after the driver mapped the pages it named.
                    (self.layout.command_table.address as *mut u8)
                        .add(128)
                        .cast::<u64>()
                        .write_volatile(p);
                }
            }
            self.w(0x10, u32::MAX)?;
            self.w(0x30, u32::MAX)?;
            compiler_fence(Ordering::Release);
            if fault == Some("offline") {
                return Err("injected offline");
            }
            if !matches!(fault, Some("timeout" | "frozen")) {
                self.w(0x38, 1)?;
            }
            wait(
                || {
                    if matches!(fault, Some("timeout" | "frozen")) {
                        return Ok(false);
                    }
                    // PxIS errors count at once; TFD only once CI clears, because
                    // before that it may still hold the reset diagnostic (0x130).
                    let status = self.r(0x10)?;
                    let done = self.r(0x38)? & 1 == 0;
                    let tfd = self.r(0x20)?;
                    if status & ERROR_IS != 0 || (done && tfd & 0x21 != 0) {
                        log!("ahci: command error PxIS={status:#x} PxTFD={tfd:#x}");
                        return Err("device/transport error");
                    }
                    Ok(done && tfd & 0x88 == 0)
                },
                fault == Some("frozen"),
            )?;
            compiler_fence(Ordering::Acquire);
            // SAFETY: completed slot-zero header in the retained command-list page.
            let transferred = unsafe {
                (self.layout.command_list.address as *const u32)
                    .add(1)
                    .read_volatile()
            };
            if fault == Some("short") || transferred as usize != cmd.bytes {
                return Err("short transfer");
            }
            Ok(())
        }
    }
    fn rw(
        &mut self,
        write: bool,
        lba: u64,
        count: usize,
        buffer: *mut u8,
    ) -> core::result::Result<(), Throw> {
        if self.offline {
            return Err(Throw::BlkDev);
        }
        let bytes = count.checked_mul(512).ok_or(Throw::Drv)?;
        self.dev.check(lba, count as u64, bytes, write)?;
        let mut done = 0;
        while done < bytes {
            let len = (bytes - done).min(TRANSFER);
            // SAFETY: dispatch caller supplies count sectors, range checked above.
            let user = unsafe { buffer.add(done) };
            let bounce = self.layout.bounce.address as *mut u8;
            if write {
                crate::api::MemCpy(bounce, user, len as i64);
            }
            let region = Region {
                bytes: len,
                ..self.layout.bounce
            };
            let cmd = a::command(
                &self.dev,
                if write {
                    Operation::Write
                } else {
                    Operation::Read
                },
                lba + (done / 512) as u64,
                (len / 512) as u64,
                len,
                self.layout.command_table.address,
                &[region],
                self.hba.address64,
            )
            .map_err(|_| Throw::BlkDev)?
            .ok_or(Throw::BlkDev)?;
            // `forge` waits for a read of one page at most, so no forged write reaches the disk.
            let forgeable = !write && len <= 4096;
            let fault = if FAULT != Some("flush")
                && (FAULT != Some("forge") || forgeable)
                && ARMED.swap(false, Ordering::Relaxed)
            {
                FAULT
            } else {
                None
            };
            if let Some(f) = fault {
                log!("ahci: injecting fault {f}");
            }
            self.execute(cmd, &[region], fault)
                .map_err(|_| Throw::BlkDev)?;
            if !write {
                crate::api::MemCpy(user, bounce, len as i64);
            }
            done += len;
        }
        Ok(())
    }
    fn flush(&mut self) -> core::result::Result<(), Throw> {
        let cmd = a::command(
            &self.dev,
            Operation::Flush,
            0,
            0,
            0,
            self.layout.command_table.address,
            &[],
            self.hba.address64,
        )
        .map_err(|_| Throw::BlkDev)?
        .ok_or(Throw::BlkDev)?;
        // The `flush` fault reuses `status` (invalid opcode) on the first flush only.
        let fault = (FAULT == Some("flush") && ARMED.swap(false, Ordering::Relaxed)).then(|| {
            log!("ahci: injecting fault flush");
            "status"
        });
        self.execute(cmd, &[], fault).map_err(|_| Throw::BlkDev)?;
        if !FLUSHED.swap(true, Ordering::Relaxed) {
            log!("ahci: FLUSH CACHE EXT completed");
        }
        Ok(())
    }
}

pub fn owns(bd: *mut CBlkDev) -> bool {
    // SAFETY: CPU0 serialized disk access, pointer comparison only.
    !bd.is_null() && bd == unsafe { (&raw const BD).read() }
}
pub fn forget(bd: *mut CBlkDev) {
    if owns(bd) {
        // SAFETY: serialized CPU0 disk deletion; DMA allocation remains retained.
        unsafe {
            (&raw mut BD).write(core::ptr::null_mut());
        }
    }
}
/// # Safety
/// CPU0, interrupts off, buf holds cnt sectors after klib::dsk range checks.
pub unsafe fn io(
    bd: *mut CBlkDev,
    op: Op,
    lba: i64,
    count: i64,
    buf: *mut u8,
) -> core::result::Result<(), Throw> {
    if !owns(bd) {
        return Err(Throw::BlkDev);
    }
    // SAFETY: caller meets serialized CPU0 contract; no yield or HolyC callbacks.
    let d = unsafe { (&raw mut DISK).as_mut() }
        .and_then(Option::as_mut)
        .ok_or(Throw::BlkDev)?;
    match op {
        Op::Flush => d.flush(),
        _ if lba < 0 || count < 0 => Err(Throw::Drv),
        _ => d.rw(op == Op::Write, lba as u64, count as usize, buf),
    }
}

/// On Adam before other disk users: choose the first controller with a SATA disk.
pub fn start() {
    // SAFETY: sole boot-core handoff before other disk users.
    let attached = unsafe { (&raw mut ATTACHED).replace(Vec::new()) };
    let mut selected = None;
    for (mut pci, regs, bar, bdf) in attached {
        if selected.is_some() {
            let _ = pci.disable();
            continue;
        }
        match initialize(pci, regs, bar, bdf) {
            Ok(d) => selected = Some(d),
            Err((mut pci, e)) => {
                let _ = pci.disable();
                log!("ahci: init refused {e}");
            }
        }
    }
    let Some(mut d) = selected else {
        return;
    };
    let dev = d.dev;
    let found = blk::drives(&dev, |lba, buf| {
        d.rw(false, lba, buf.len() / 512, buf.as_mut_ptr()).is_ok()
    });
    let mut drives = match found {
        Ok(v) => v,
        Err(e) => {
            log!("ahci: no drives {e:?}");
            d.fail("no valid GPT");
            return;
        }
    };
    let blocks = d.dev.blocks;
    // SAFETY: boot-core publication before mounting; subsequent callbacks serialize.
    unsafe {
        (&raw mut DISK).write(Some(d));
    }
    let mounted = x86_64::instructions::interrupts::without_interrupts(|| {
        let cx = ramdisk::cx();
        // SAFETY: initialized RAM disk context; device slot is owned until BlkDevDel.
        unsafe {
            let bd = dsk::blk_dev_next_free_slot(&cx, b'C', BDT_ATA)?;
            (*bd).max_blk = blocks as i64 - 1;
            (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
            (&raw mut BD).write(bd);
            crate::journal::attach(bd, &mut drives);
            dsk::gpt_drvs_add(&cx, bd, &drives)
        }
    });
    match mounted {
        Ok(n) if n > 0 => {
            log!("ahci: {n} of {} partitions mounted", drives.len());
            if let Some(f) = FAULT {
                log!("ahci: fault {f} armed");
                ARMED.store(true, Ordering::Relaxed);
            }
        }
        r => {
            log!("ahci: no drive mounted {r:?}");
            // SAFETY: boot-core owns disk and device pointer, before other tasks.
            unsafe {
                let bd = (&raw const BD).read();
                if !bd.is_null() {
                    crate::api::BlkDevDel(bd);
                }
                if let Some(d) = (&raw mut DISK).as_mut().and_then(Option::as_mut) {
                    d.fail("mount failed");
                }
            }
        }
    }
}
