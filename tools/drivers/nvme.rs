//! The modern profile's NVMe driver process (AD22.2b, #767). The kernel starts it with the
//! `GRANT_DEVICE` right and two channel handles in its start block: handle 0 receives the
//! block channel's requests (`klib::blkchan`), handle 1 sends the answers. It takes the device
//! grant of QEMU's NVMe controller 00:04.0, one DMA region of `klib::grant::PAGES` pages that
//! only this controller's domain translates, starts the controller with `klib::nvmedrv`, says
//! hello and then serves one request at a time, polling. The kernel moves the data between
//! its buffers and the bounce buffer; nothing else leaves this process.
//!
//! The process trusts nothing it reads from the controller (`klib::nvme` checks every value)
//! and the kernel trusts nothing it sends: a crash, a hang or a bad DMA address ends this
//! process, and the kernel stops the controller before it frees the pages.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;

#[allow(dead_code, reason = "the driver uses part of the module")]
#[path = "../../klib/src/nvme.rs"]
mod nvme;

#[allow(dead_code, reason = "the driver uses part of the module")]
#[path = "../../klib/src/blkchan.rs"]
mod blkchan;

#[allow(dead_code, reason = "the driver uses part of the module")]
#[path = "../../klib/src/nvmedrv.rs"]
mod nvmedrv;

use core::fmt::Write;
use nvmedrv::{Ctl, Hw, Regs};

const DEVICE_GRANT: u64 = 61;
const DMA_ALLOC: u64 = 62;
/// QEMU's NVMe controller in the q35 fixture (docs/AD22-Driver-Agent.md "Storage domains").
const BDF: u64 = 4 << 3;
/// The grant's whole DMA budget: six queue pages and 26 bounce pages.
const PAGES: u64 = 32;
const PAGE: usize = 4096;

/// The granted BAR and DMA region. Every access is bounds- and alignment-checked here, so
/// the controller logic cannot reach outside either.
struct Dev {
    grant: u64,
    bar: *mut u8,
    bar_bytes: usize,
    va: *mut u8,
    iova: u64,
    /// TSC ticks per microsecond.
    rate: u64,
    /// The grant's sentinel page, which no leaf maps: the `forge` fixture's address.
    sentinel: u64,
    /// The `crash` fixture: the next doorbell write ends this process with an exception.
    crash: bool,
}

impl Dev {
    fn reg(&self, off: usize) -> Option<*mut u32> {
        (off.is_multiple_of(4) && off.checked_add(4)? <= self.bar_bytes)
            // SAFETY: inside the granted BAR, which the kernel mapped uncached.
            .then(|| unsafe { self.bar.add(off) }.cast::<u32>())
    }

    fn at(&self, at: usize, len: usize) -> Option<*mut u8> {
        // SAFETY: inside the region the kernel mapped at `va`.
        (at.checked_add(len)? <= PAGES as usize * PAGE).then(|| unsafe { self.va.add(at) })
    }
}

impl Regs for Dev {
    fn r32(&mut self, off: usize) -> u32 {
        // SAFETY: `reg` checked the offset against the BAR.
        self.reg(off)
            .map_or(u32::MAX, |p| unsafe { p.read_volatile() })
    }

    fn w32(&mut self, off: usize, v: u32) {
        if let Some(p) = self.reg(off) {
            // SAFETY: as `r32`.
            unsafe { p.write_volatile(v) }
        }
        if self.crash && off >= 0x1000 {
            // The command is submitted and not completed: the kernel must stop the controller.
            // SAFETY: `ud2` raises #UD, which ends this process.
            unsafe { core::arch::asm!("ud2", options(noreturn)) }
        }
    }

    fn now_us(&mut self) -> u64 {
        tos_tsc() / self.rate
    }

    fn log(&mut self, line: core::fmt::Arguments) {
        let mut s = alloc::string::String::new();
        let _ = s.write_fmt(line);
        tos::debug(s.as_bytes());
    }
}

impl Hw for Dev {
    fn base(&self) -> u64 {
        self.iova
    }

    /// The region stays mapped for the grant's lifetime: only the sentinel faults.
    fn forge_target(&self) -> u64 {
        self.sentinel
    }

    fn pages(&self) -> usize {
        PAGES as usize
    }

    fn mem32(&mut self, at: usize) -> u32 {
        // SAFETY: `at` checked the four bytes against the region; aligned by the caller's
        // offsets, which are multiples of four.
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

    /// The kernel turned bus mastering on with the grant, after it reset the controller.
    fn enable_master(&mut self) -> Result<(), &'static str> {
        Ok(())
    }

    /// Closing the grant makes the kernel stop the controller with bus mastering off.
    fn disable_master(&mut self) {
        tos::close(self.grant);
    }
}

fn tos_tsc() -> u64 {
    // SAFETY: `rdtsc` reads the time-stamp counter, which ring 3 may read.
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn say(text: &str) {
    let mut s = alloc::string::String::from("nvme driver: ");
    s.push_str(text);
    tos::debug(s.as_bytes());
}

/// The TSC's rate from a 20 ms wait on `requests`, which gets no request before the hello;
/// 1 GHz when the wait did not time out.
fn calibrate(requests: u64) -> u64 {
    let t0 = tos_tsc();
    if tos::wait_timeout(&[requests], 20) != 1 {
        return 1000;
    }
    match tos_tsc().saturating_sub(t0) / 20_000 {
        0 => 1000,
        r => r,
    }
}

fn open(requests: u64) -> Result<Dev, &'static str> {
    let mut out = [0u64; 3];
    let grant = tos::sc(DEVICE_GRANT, BDF, out.as_mut_ptr() as u64, 0, 0);
    let grant = u64::try_from(grant).map_err(|_| "device grant refused")?;
    let mut dma = [0u64; 2];
    if tos::sc(DMA_ALLOC, grant, PAGES, dma.as_mut_ptr() as u64, 0) < 0 {
        tos::close(grant);
        return Err("dma_alloc refused");
    }
    Ok(Dev {
        grant,
        bar: out[0] as *mut u8,
        bar_bytes: usize::try_from(out[1]).unwrap_or(0),
        va: dma[0] as *mut u8,
        iova: dma[1],
        rate: calibrate(requests),
        sentinel: out[2],
        crash: false,
    })
}

fn main() -> u32 {
    let [requests, answers, ..] = tos::block().handles;
    // A development fixture of the kernel's (`proc::storage::fixture`): `forge`, `crash`, `hang`.
    let fault = tos::args().next().unwrap_or(b"");
    let mut dev = match open(requests) {
        Ok(d) => d,
        Err(e) => {
            say(e);
            return 1;
        }
    };
    let bar = dev.bar_bytes;
    let ctl = nvmedrv::stop(&mut dev, bar).and_then(|s| Ctl::start(&mut dev, s));
    let mut ctl = match ctl {
        Ok(c) => c,
        Err(e) => {
            say(e);
            return 2;
        }
    };
    if fault == b"forge" {
        ctl.inject = Some(nvmedrv::Fault::Forge);
        ctl.armed = true;
    }
    let mut line = alloc::string::String::new();
    let h = ctl.hello(&dev);
    let _ = write!(
        line,
        "nvme driver: serving blocks={} sdk={} blk={} max={}",
        h.blocks, h.sdk_blocks, h.blk_size, h.max_blocks
    );
    tos::debug(line.as_bytes());
    if tos::send(answers, &h.encode()) < 0 {
        return 3;
    }
    let mut m = [0u8; blkchan::MSG + 1];
    // `crash-home` waits for a journal commit's home writes, after its second flush (records,
    // flush, header, flush, home: `klib::journal`).
    let mut flushes = 0u32;
    loop {
        let n = tos::recv(requests, &mut m);
        // The kernel closed the channel: it is shutting the driver down.
        let Ok(n) = usize::try_from(n) else { return 0 };
        if fault == b"hang" {
            say("fixture: hanging");
            loop {
                core::hint::spin_loop();
            }
        }
        let req = blkchan::Req::decode(&m[..n.min(m.len())]);
        let write = matches!(req, Ok((_, blkchan::Req::Write { .. })));
        if let Ok((_, blkchan::Req::Flush { nsid })) = req
            && u32::from(nsid) == nvmedrv::DATA_NSID
        {
            flushes += 1;
        }
        dev.crash = write && (fault == b"crash" || (fault == b"crash-home" && flushes >= 2));
        let Some(a) = ctl.serve(&mut dev, &m[..n.min(m.len())]) else {
            say("malformed request");
            return 4;
        };
        if tos::send(answers, &a) < 0 {
            return 0;
        }
    }
}
