//! Opt-in QEMU ICH6 HDA diagnostic. Attach before APs, run once on Adam.
//! No HolyC callbacks/exports; Snd remains the PC speaker. Failure quarantines DMA.
use crate::{dma, log, pci, task, timer};
use core::sync::atomic::{Ordering, compiler_fence};
use klib::{
    dma::Owner,
    hda::{self, BdlEntry, Response, Verb, Waveform},
    pci::BarKind,
};

type Result<T> = core::result::Result<T, &'static str>;
const PCM: usize = 192_000;
const STREAM: usize = 0x100; // GCAP=4401: first output follows four input streams.
const CASE: &str = match option_env!("KERNEL_HDA_CASE") {
    Some(s) => s,
    None => "square",
};
static mut ATTACHED: Option<Hda> = None;
#[cfg(debug_assertions)]
pub mod grant;
/// Release builds have no VT-d fixture: no device is grantable.
#[cfg(not(debug_assertions))]
#[path = "hda/grant_off.rs"]
pub mod grant;

struct Hda {
    #[cfg(debug_assertions)]
    probe: Option<crate::iommu_probe::Unit>,
    dev: pci::Device,
    regs: *mut u8,
    mem: Option<dma::Region>,
    wp: u16,
    rp: u16,
    ran: bool,
}

/// Development fixture only: fresh QEMU/OVMF, no firmware audio driver (OVMF may
/// leave BME set; it is cleared at claim), no hotplug/migration. The explicit flag is not hardware detection.
pub fn attach(boot: &crate::boot::BootInfo, _top: u64) {
    let probe = option_env!("KERNEL_IOMMU") == Some("qemu");
    if !cfg!(debug_assertions) || option_env!("KERNEL_HDA") != Some("qemu") {
        return;
    }
    match admit(boot, _top, probe, false) {
        Ok((d, _)) => {
            log!("hda: admitted QEMU 8086:2668");
            // SAFETY: sole boot-core writer, consumed once on Adam.
            unsafe {
                (&raw mut ATTACHED).write(Some(d));
            }
        }
        Err(e) => log!("hda: refused {e}"),
    }
}

/// Claims QEMU's controller, with the VT-d unit when `probe` (the one-shot probe's own, or the
/// shared unit of `iommu_probe::share` when `shared`), maps BAR0 and enables decode with bus
/// mastering off. Returns the controller and BAR0's physical address.
fn admit(boot: &crate::boot::BootInfo, _top: u64, probe: bool, shared: bool) -> Result<(Hda, u64)> {
    {
        let functions = pci::scan().map_err(|_| "PCI scan")?;
        let f = functions
            .iter()
            .find(|f| f.header.class == [4, 3, 0])
            .ok_or("absent controller")?;
        log!(
            "hda: found {:04x}:{:04x} cmd={:#06x}",
            f.header.vendor,
            f.header.device,
            f.header.command
        );
        if (f.header.vendor, f.header.device) != (0x8086, 0x2668) {
            return Err("unsupported controller");
        }
        if probe && Ok(f.bdf) != klib::pci::Bdf::new(0, 6, 0) {
            return Err("unsupported probe BDF");
        }
        // 8086:2668 is also a real ICH6; QEMU's subsystem 1af4:1100 is required before any claim.
        let subsystem = pci::config_dword(f.bdf, 0x2c);
        if !subsystem.is_ok_and(hda::qemu_subsystem) {
            log!("hda: subsystem {subsystem:x?}");
            return Err("not QEMU's subsystem 1af4:1100");
        }
        // SAFETY: explicitly selected fresh QEMU fixture. OVMF has no HDA driver, so
        // although its PCI bus driver may leave BME set, no CORB/RIRB/stream engine was
        // ever started; `play` stops every engine and resets the link before any page
        // of ours is published. CPU0 alone owns the page tables here. Debug builds only.
        let mut dev = unsafe { pci::Device::claim(f.bdf) }.map_err(|_| "PCI claim")?;
        dev.disable_master().map_err(|_| "PCI master off")?;
        #[cfg(debug_assertions)]
        let probe = if probe {
            log!("iommu: claimed 00:06.0 bme=0");
            if shared {
                crate::iommu_probe::share(boot, _top, true, pci::last_requester())?;
                None
            } else {
                Some(crate::iommu_probe::Unit::new(boot, _top, false)?)
            }
        } else {
            None
        };
        #[cfg(not(debug_assertions))]
        let _ = shared;
        // SAFETY: same exclusive, quiescent development admission as claim.
        let bars = unsafe { dev.probe_bars() }.map_err(|_| "BAR probe")?;
        let bar = bars.iter().find(|b| b.index == 0).ok_or("BAR0 missing")?;
        if bar.kind != BarKind::Memory32 || bar.prefetchable || bar.size != 0x4000 {
            return Err("BAR0 shape");
        }
        let base = bar.base;
        // SAFETY: QEMU PCI bus addresses are physical; the validated BAR belongs
        // to this stopped function. Called before APs share these mappings.
        let regs = unsafe { dev.map_bar(0, boot) }.map_err(|_| "BAR map")?;
        // SAFETY: mapped exclusive, stopped function; fixture requests msi=off,
        // and controller interrupts will be masked before any engine is enabled.
        unsafe { dev.enable_decode() }.map_err(|_| "PCI decode")?;
        let hda = Hda {
            #[cfg(debug_assertions)]
            probe,
            dev,
            regs,
            mem: None,
            wp: 0,
            rp: 0,
            ran: false,
        };
        Ok((hda, base))
    }
}

/// Runs synchronously on Adam with interrupts enabled, before any HolyC calls.
pub fn start() {
    // SAFETY: single Adam consumer, no interrupt or other task touches ATTACHED.
    let Some(mut d) = (unsafe { (&raw mut ATTACHED).replace(None) }) else {
        return;
    };
    let result = d.play();
    let stop = d.stop();
    #[cfg(debug_assertions)]
    if let Some(unit) = d.probe.take() {
        if stop.is_err() {
            let _ = d.dev.disable_master();
            log!("iommu: stop failed {stop:?}, quarantined");
            crate::cpu::halt();
        }
        let cleanup = unit.finish();
        log!("iommu: result={result:?} cleanup={cleanup:?}");
        if cleanup.is_err() {
            crate::cpu::halt();
        }
        if let Some(mem) = d.mem.take() {
            // SAFETY: both engines stopped, BME clear, translation disabled.
            unsafe { mem.free() };
        }
        return;
    }
    if stop.is_ok()
        && let Some(mem) = d.mem.take()
    {
        // SAFETY: stop observed RUN and both ring engines clear, reset,
        // disabled BME and checked stable positions before returning.
        unsafe { mem.free() };
    }
    if result.is_ok() && stop.is_ok() {
        log!("hda: pass case={CASE} freed=48");
    } else {
        let _ = d.dev.disable_master();
        // Region drop quarantines whatever an unproven stop leaves.
        log!(
            "hda: failed case={CASE} result={result:?} stop={stop:?}; quarantined={}",
            d.mem.is_some()
        );
    }
}

/// Bound even a frozen HPET. Task sleep is deliberately not used inside this
/// loop: it too waits on the timer. Yield after each 1024 observations.
fn wait(us: i64, frozen: bool, mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    let end = timer::hpet_after(us);
    let (mut last, mut same, mut polls) = (timer::hpet(), 0u32, 0u64);
    loop {
        if ready()? {
            return Ok(());
        }
        let now = if frozen { last } else { timer::hpet() };
        if now < last {
            return Err("clock reversed");
        }
        if now >= end {
            return Err("timeout");
        }
        same = if now == last { same + 1 } else { 0 };
        last = now;
        if same >= 1_000_000 {
            return Err("frozen clock");
        }
        polls += 1;
        if polls.is_multiple_of(1024) {
            task::yield_now();
        }
        core::hint::spin_loop();
    }
}

fn delay(us: i64) -> Result<()> {
    let end = timer::hpet_after(us);
    wait(us + 50_000, false, || Ok(timer::hpet() >= end))
}

impl Hda {
    fn check(off: usize, bytes: usize) -> Result<()> {
        if !matches!(bytes, 1 | 2 | 4)
            || !off.is_multiple_of(bytes)
            || off.checked_add(bytes).is_none_or(|e| e > 0x180)
        {
            return Err("MMIO range");
        }
        Ok(())
    }
    fn read(&self, off: usize, bytes: usize) -> Result<u32> {
        Self::check(off, bytes)?;
        // SAFETY: exclusive UC BAR0 covers 0x4000; validated aligned span <=0x180.
        let v = unsafe {
            match bytes {
                1 => u32::from(self.regs.add(off).read_volatile()),
                2 => u32::from(self.regs.add(off).cast::<u16>().read_volatile()),
                _ => self.regs.add(off).cast::<u32>().read_volatile(),
            }
        };
        if v == (u32::MAX >> (32 - bytes * 8)) {
            return Err("MMIO all ones");
        }
        Ok(v)
    }
    fn write(&self, off: usize, bytes: usize, value: u32) -> Result<()> {
        Self::check(off, bytes)?;
        // SAFETY: same checked UC aperture as read; callers use exact W1C masks
        // and never span the 24-bit stream control into its status byte.
        unsafe {
            match bytes {
                1 => self.regs.add(off).write_volatile(value as u8),
                2 => self
                    .regs
                    .add(off)
                    .cast::<u16>()
                    .write_volatile(value as u16),
                _ => self.regs.add(off).cast::<u32>().write_volatile(value),
            }
        };
        Ok(())
    }
    fn bit(&self, off: usize, bytes: usize, mask: u32, expected: u32) -> Result<()> {
        wait(50_000, false, || {
            Ok(self.read(off, bytes)? & mask == expected)
        })
    }
    fn base(&self) -> Result<u64> {
        self.mem.as_ref().map(|m| m.phys()).ok_or("no DMA")
    }
    fn dma_ptr(&self, off: usize, bytes: usize) -> Result<*mut u8> {
        let mem = self.mem.as_ref().ok_or("no DMA")?;
        if off.checked_add(bytes).is_none_or(|end| end > mem.bytes()) {
            return Err("DMA range");
        }
        Ok((mem.phys() as *mut u8).wrapping_add(off))
    }
    fn submit(&mut self, node: u8, body: u32) -> Result<()> {
        if node > 127 || body > 0xfffff {
            return Err("verb range");
        }
        let next = (self.wp + 1) & 255;
        if self.read(0x4a, 2)? & 255 == u32::from(next) {
            return Err("CORB full");
        }
        let p = self.dma_ptr(usize::from(next) * 4, 4)?;
        // SAFETY: aligned private CORB slot, engine has already consumed it.
        unsafe {
            p.cast::<u32>().write_volatile(u32::from(node) << 20 | body);
        }
        compiler_fence(Ordering::Release);
        self.write(0x48, 2, u32::from(next))?;
        self.wp = next;
        Ok(())
    }
    fn verb(&mut self, node: u8, body: u32) -> Result<u32> {
        self.submit(node, body)?;
        wait(50_000, false, || {
            if self.read(0x4d, 1)? & 1 != 0 || self.read(0x5d, 1)? & 4 != 0 {
                return Err("ring error");
            }
            Ok(self.read(0x58, 2)? & 255 != u32::from(self.rp))
        })?;
        let rp = (self.rp + 1) & 255;
        if self.read(0x58, 2)? & 255 != u32::from(rp) {
            return Err("unexpected response count");
        }
        compiler_fence(Ordering::Acquire);
        let p = self.dma_ptr(0x400 + usize::from(rp) * 8, 8)?;
        // SAFETY: aligned RIRB entry published by the observed producer pointer.
        let (value, extended) = unsafe {
            (
                p.cast::<u32>().read_volatile(),
                p.add(4).cast::<u32>().read_volatile(),
            )
        };
        let r = Response::decode(value, extended).map_err(|_| "response metadata")?;
        if !r.solicited_for(0) {
            return Err("unexpected codec response");
        }
        self.rp = rp;
        self.write(0x5d, 1, 1)?; // QEMU resets response count here, even with INTCTL=0.
        Ok(value)
    }
    fn set(&mut self, node: u8, verb: Verb) -> Result<()> {
        self.verb(node, verb.encode(0, 0).map_err(|_| "verb")?)
            .map(|_| ())
    }
    fn expect(&mut self, node: u8, body: u32, mask: u32, expected: u32) -> Result<()> {
        let v = self.verb(node, body)?;
        if v & mask != expected {
            log!("hda: codec mismatch nid={node} verb={body:x} got={v:x}");
            return Err("codec profile");
        }
        Ok(())
    }
    fn play(&mut self) -> Result<()> {
        if !matches!(
            CASE,
            "square" | "sine" | "silence" | "early" | "timeout" | "frozen" | "stop"
        ) {
            return Err("unknown case");
        }
        if self.read(0, 2)? != 0x4401 || self.read(2, 1)? != 0 || self.read(3, 1)? != 1 {
            return Err("controller profile");
        }
        self.write(0x20, 4, 0)?;
        self.write(0x0c, 2, 0)?;
        // Fresh-fixture stop checks before reset; no old pointers are changed live.
        for i in 0..8 {
            let off = 0x80 + 0x20 * i;
            self.write(off, 2, 0)?;
            self.bit(off, 2, 2, 0)?;
        }
        self.write(0x4c, 1, 0)?;
        self.bit(0x4c, 1, 2, 0)?;
        self.write(0x5c, 1, 0)?;
        self.bit(0x5c, 1, 2, 0)?;
        self.write(8, 4, 0)?;
        self.bit(8, 4, 1, 0)?;
        delay(100)?;
        self.write(8, 4, 1)?;
        self.bit(8, 4, 1, 1)?;
        delay(521)?;
        let codecs = self.read(0x0e, 2)? & 0x7fff;
        if codecs != 1 {
            return Err("absent or unsupported codec");
        }
        self.write(0x0e, 2, codecs)?;
        // Codec identity through the immediate-command registers, before any DMA or BME.
        self.bit(0x68, 2, 1, 0)?;
        self.write(0x68, 2, 2)?; // W1C a stale IRV
        self.write(0x60, 4, 0xf0000)?; // codec 0, node 0, GET_PARAMETER vendor ID
        self.write(0x68, 2, 1)?;
        self.bit(0x68, 2, 3, 2)?;
        let id = self.read(0x64, 4)?;
        self.write(0x68, 2, 2)?;
        if id != 0x1af4_0022 {
            log!("hda: codec {id:#010x}");
            return Err("unsupported codec");
        }
        self.write(0x70, 4, 0)?;
        self.write(0x74, 4, 0)?;
        if self.read(0x4e, 1)? != 0x42 || self.read(0x5e, 1)? != 0x42 {
            return Err("ring size");
        }
        let pages = if option_env!("KERNEL_IOMMU") == Some("qemu") {
            2
        } else {
            48
        };
        self.mem = Some(dma::alloc(Owner::Hda, pages).map_err(|_| "DMA allocation")?);
        let base = self.base()?;
        if base & 4095 != 0
            || base
                .checked_add(pages as u64 * 4096)
                .is_none_or(|e| e > 1u64 << 32)
        {
            return Err("DMA extent");
        }
        #[cfg(debug_assertions)]
        if let Some(unit) = &mut self.probe {
            unit.enable(self.mem.as_ref().ok_or("no probe buffers")?)?;
        }
        for (off, address) in [(0x40, base), (0x50, base + 0x400)] {
            self.write(off, 4, address as u32)?;
            self.write(off + 4, 4, 0)?;
        }
        self.write(0x48, 2, 0)?;
        self.write(0x4a, 2, 0x8000)?;
        self.bit(0x4a, 2, 0x8000, 0x8000)?;
        self.write(0x4a, 2, 0)?;
        self.bit(0x4a, 2, 0x80ff, 0)?;
        self.write(0x58, 2, 0x8000)?;
        self.bit(0x58, 2, 255, 0)?;
        self.write(0x5a, 2, 1)?;
        self.write(0x4d, 1, 1)?;
        self.write(0x5d, 1, 5)?;
        compiler_fence(Ordering::Release);
        // SAFETY: zeroed pinned region, validated ring bases and lengths, all
        // streams stopped, polling policy with MSI absent and INTCTL=0.
        unsafe { self.dev.enable_master() }.map_err(|_| "PCI master")?;
        self.write(0x5c, 1, 7)?;
        self.write(0x4c, 1, 2)?;
        // Kept deliberately: repeats the immediate-command id check above, but is the
        // first CORB/RIRB round trip, so a broken ring fails here on a known answer.
        self.expect(0, 0xf0000, u32::MAX, 0x1af40022)?;
        #[cfg(debug_assertions)]
        if self.probe.is_some() {
            return self.check_response_page();
        }
        self.expect(0, 0xf0004, u32::MAX, 0x00010001)?;
        self.expect(1, 0xf0005, 255, 1)?;
        self.expect(1, 0xf0004, u32::MAX, 0x00020004)?;
        self.expect(2, 0xf0009, 0xf00001, 1)?;
        self.expect(2, 0xf000a, (1 << 17) | (1 << 6), (1 << 17) | (1 << 6))?;
        self.expect(2, 0xf000b, 1, 1)?;
        self.expect(2, 0xf0012, u32::MAX, 0x80034a4a)?;
        self.expect(3, 0xf0009, 0xf00101, 0x400101)?;
        self.expect(3, 0xf000c, 16, 16)?;
        self.expect(3, 0xf000e, 255, 1)?;
        self.expect(3, 0xf0200, u32::MAX, 2)?;
        self.set(2, Verb::SetStreamFormat(hda::PCM_48K_16_STEREO))?;
        self.set(2, Verb::SetChannelStreamId(0x10))?;
        self.set(2, Verb::SetAmpGainMute(0xb04a))?;
        self.set(3, Verb::SetPinWidgetControl(0x40))?;
        self.expect(2, 0xa0000, 0xffff, 0x11)?;
        self.expect(2, 0xf0600, 255, 0x10)?;
        self.expect(2, 0xba000, 255, 0x4a)?;
        self.expect(2, 0xb8000, 255, 0x4a)?;
        self.expect(3, 0xf0700, 255, 0x40)?;
        log!("hda: codec=1af40022 route=2,3 format=0011 pages=48");
        let hz = if CASE == "silence" { 0.0 } else { 440.0 };
        let wave = if CASE == "sine" {
            Waveform::Sine
        } else {
            Waveform::Square
        };
        let tone = hda::tone(hz, 250, wave).map_err(|_| "PCM generation")?;
        for (i, value) in tone.iter().enumerate() {
            let p = self.dma_ptr(4096 + i * 2, 2)?;
            // SAFETY: aligned output PCM within exclusively owned zeroed region;
            // no stream has been started. Remaining 750 ms stays zero.
            unsafe {
                p.cast::<i16>().write_volatile(*value);
            }
        }
        drop(tone);
        // Two contiguous physical buffers, both aligned; a BDL must have >=2 entries.
        for (i, (offset, bytes)) in [(0, 48_000), (48_000, PCM - 48_000)]
            .into_iter()
            .enumerate()
        {
            let e = BdlEntry::new(base + 4096 + offset as u64, bytes as u32, true, true)
                .map_err(|_| "BDL")?;
            for (j, byte) in e.bytes().iter().enumerate() {
                let p = self.dma_ptr(0xc00 + i * 16 + j, 1)?;
                // SAFETY: private BDL memory, streams stopped, checked range.
                unsafe {
                    p.write_volatile(*byte);
                }
            }
        }
        self.write(STREAM, 2, 1)?;
        self.bit(STREAM, 2, 1, 1)?;
        self.write(STREAM, 2, 0)?;
        self.bit(STREAM, 2, 1, 0)?;
        self.write(STREAM + 2, 1, 0x10)?;
        self.write(STREAM + 3, 1, 0x1c)?;
        self.write(STREAM + 8, 4, PCM as u32)?;
        self.write(STREAM + 12, 2, 1)?;
        self.write(STREAM + 18, 2, 0x11)?;
        self.write(STREAM + 24, 4, (base + 0xc00) as u32)?;
        self.write(STREAM + 28, 4, 0)?;
        compiler_fence(Ordering::Release);
        self.write(STREAM, 2, 2)?;
        self.bit(STREAM, 2, 2, 2)?;
        self.ran = true;
        log!("hda: running case={CASE}");
        if CASE == "timeout" || CASE == "frozen" {
            return wait(50_000, CASE == "frozen", || Ok(false));
        }
        let duration = if CASE == "early" { 100_000 } else { 750_000 };
        let end = timer::hpet_after(duration);
        wait(duration + 50_000, false, || {
            let pos = self.read(STREAM + 4, 4)?;
            if pos >= PCM as u32 || pos & 3 != 0 || self.read(STREAM + 3, 1)? & 0x18 != 0 {
                return Err("stream error");
            }
            Ok(timer::hpet() >= end)
        })?;
        let pos = self.read(STREAM + 4, 4)?;
        if pos == 0 {
            return Err("no stream progress");
        }
        log!("hda: progress bytes={pos}");
        Ok(())
    }
    #[cfg(debug_assertions)]
    fn check_response_page(&mut self) -> Result<()> {
        self.probe.as_ref().ok_or("no unit")?.mapped()?;
        self.write(0x5c, 1, 0)?;
        self.bit(0x5c, 1, 2, 0)?;
        let page = self.dma_ptr(4096, 4096)?;
        // SAFETY: second owned page, outside the single translated leaf,
        // RIRB stopped. A successful response would overwrite this sentinel.
        unsafe { page.write_bytes(0xa5, 4096) };
        compiler_fence(Ordering::Release);
        self.write(0x50, 4, page as u32)?;
        self.write(0x5c, 1, 7)?;
        self.submit(0, 0xf0000)?;
        self.bit(0x58, 2, 255, 2)?;
        self.write(0x5c, 1, 0)?;
        self.bit(0x5c, 1, 2, 0)?;
        self.probe.as_ref().ok_or("no unit")?.denied(page as u64)?;
        for i in 0..4096 {
            // SAFETY: within the still pinned page, after RIRB stop.
            if unsafe { page.add(i).read_volatile() } != 0xa5 {
                return Err("protected page changed");
            }
        }
        log!("iommu: protected page unchanged bytes=4096");
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.write(STREAM, 2, 0)?;
        if CASE == "stop" && self.ran {
            return wait(50_000, false, || Ok(false));
        }
        self.bit(STREAM, 2, 2, 0)?;
        self.write(STREAM, 2, 1)?;
        self.bit(STREAM, 2, 1, 1)?;
        self.write(STREAM, 2, 0)?;
        self.bit(STREAM, 2, 1, 0)?;
        self.write(0x4c, 1, 0)?;
        self.bit(0x4c, 1, 2, 0)?;
        self.write(0x5c, 1, 0)?;
        self.bit(0x5c, 1, 2, 0)?;
        self.dev.disable_master().map_err(|_| "disable master")?;
        let positions = (
            self.read(STREAM + 4, 4)?,
            self.read(0x4a, 2)?,
            self.read(0x58, 2)?,
        );
        delay(250_000)?;
        if positions
            != (
                self.read(STREAM + 4, 4)?,
                self.read(0x4a, 2)?,
                self.read(0x58, 2)?,
            )
        {
            return Err("DMA progressed after stop");
        }
        self.write(8, 4, 0)?;
        self.bit(8, 4, 1, 0)?;
        // A quiesce proof even when play failed before RUN; `play` alone decides pass.
        log!("hda: stopped run=0 srst=1,0 corb=0 rirb=0 bme=0 stable=250ms");
        Ok(())
    }
}
