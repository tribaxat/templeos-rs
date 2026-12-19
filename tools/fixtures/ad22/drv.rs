//! AD22 HD Audio driver process (#642, docs/AD22-Driver-Agent.md): asks for the device grant of
//! QEMU's controller 00:06.0, programs it through its mapped BAR and plays a looping 440 Hz
//! square wave from its own DMA buffers, polling. The supervisor's first message picks the case:
//!   1 play: report [1, bytes] after one second of stream progress, then on [0] close the grant,
//!     report [3, dma_alloc with the closed handle] and exit 0 (or be cancelled while playing);
//!   2 bad: after one good codec response, point the response ring at the kernel's sentinel
//!     page, report [2] and submit a verb: the IOMMU fault ends this process;
//!   3 crash: play, report [1, bytes], then write through a null pointer;
//!   4 contend / 5 probe: report [4, device_grant's result] while someone else holds it or
//!     not, and exit 0;
//!   6 revoked: close the grant, report [6], then read the BAR window: a page fault;
//!   7 stale: play, close the grant, take a second one with only a control page, point the
//!     response ring at the first grant's first PCM page and report [7, page]: the fault on
//!     that revoked page ends this process;
//!   9 exit: play, report [1, bytes] and exit 0 with the grant still open.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const DEVICE_GRANT: u64 = 61;
const DMA_ALLOC: u64 = 62;
const BDF: u64 = 6 << 3;
/// Output stream 0: GCAP=4401 puts four input streams first.
const SD: usize = 0x100;
/// One control page (CORB at 0, RIRB at 0x400, BDL at 0xc00) and 64 KiB of PCM.
const PCM_PAGES: u64 = 16;
const PCM: usize = PCM_PAGES as usize * 4096;

struct Dev {
    bar: *mut u8,
    ctl: *mut u8,
    ctl_iova: u64,
    pcm: *mut u8,
    pcm_iova: u64,
    wp: u8,
    rp: u8,
}

fn fail(to: u64, why: &[u8]) -> ! {
    write(why);
    send(to, &[99, 0, 0, 0]);
    exit(1)
}

impl Dev {
    fn r8(&self, off: usize) -> u8 {
        // SAFETY: inside the 16 KiB BAR the grant mapped uncached at `bar`.
        unsafe { self.bar.add(off).read_volatile() }
    }
    fn r16(&self, off: usize) -> u16 {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u16>().read_volatile() }
    }
    fn r32(&self, off: usize) -> u32 {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u32>().read_volatile() }
    }
    fn w8(&self, off: usize, v: u8) {
        // SAFETY: as in `r8`.
        unsafe { self.bar.add(off).write_volatile(v) }
    }
    fn w16(&self, off: usize, v: u16) {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u16>().write_volatile(v) }
    }
    fn w32(&self, off: usize, v: u32) {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u32>().write_volatile(v) }
    }
    /// Polls `f` with yields; false after 20,000 tries.
    fn until(&self, f: impl Fn(&Dev) -> bool) -> bool {
        for _ in 0..20_000 {
            if f(self) {
                return true;
            }
            yield_now();
        }
        false
    }

    fn reset(&mut self) -> bool {
        self.w32(8, 0);
        if !self.until(|d| d.r32(8) & 1 == 0) {
            return false;
        }
        self.w32(8, 1);
        // The codec announces itself in STATESTS once the link is up.
        self.until(|d| d.r32(8) & 1 == 1) && self.until(|d| d.r16(0x0e) & 1 == 1)
    }

    fn rings(&mut self, rirb: u64) -> bool {
        self.w32(0x20, 0);
        self.w32(0x40, self.ctl_iova as u32);
        self.w32(0x44, (self.ctl_iova >> 32) as u32);
        self.w32(0x50, rirb as u32);
        self.w32(0x54, (rirb >> 32) as u32);
        self.w16(0x48, 0);
        self.w16(0x4a, 0x8000);
        if !self.until(|d| d.r16(0x4a) & 0x8000 != 0) {
            return false;
        }
        self.w16(0x4a, 0);
        if !self.until(|d| d.r16(0x4a) & 0x80ff == 0) {
            return false;
        }
        self.w16(0x58, 0x8000);
        // QEMU resets its response count only when RINTFL is cleared, and sets RINTFL only with
        // RINTCTL on; the count survives a controller reset. INTCTL stays 0 and INTx is off, so
        // RINTCTL raises no interrupt. 255 keeps a count a previous holder left from matching.
        self.w16(0x5a, 0xff);
        self.w8(0x5d, 5);
        self.w8(0x5c, 3);
        self.w8(0x4c, 2);
        self.wp = 0;
        self.rp = 0;
        true
    }

    fn submit(&mut self, node: u32, body: u32) {
        self.wp = self.wp.wrapping_add(1);
        // SAFETY: CORB slot `wp` of the control page this process owns; the engine consumed it.
        unsafe {
            self.ctl
                .add(usize::from(self.wp) * 4)
                .cast::<u32>()
                .write_volatile(node << 20 | body)
        };
        self.w16(0x48, u16::from(self.wp));
    }

    /// CORB read and write pointers, RIRB write pointer, both ring controls and GCTL, for a
    /// failure's log line.
    fn state(&self) -> u64 {
        u64::from(self.r16(0x4a)) << 48
            | u64::from(self.r16(0x48)) << 32
            | u64::from(self.r16(0x58)) << 16
            | u64::from(self.r8(0x4c)) << 8
            | u64::from(self.r8(0x5c))
            | u64::from(self.r8(8) & 1) << 7
    }

    fn verb(&mut self, node: u32, body: u32) -> Option<u32> {
        self.submit(node, body);
        let next = self.rp.wrapping_add(1);
        if !self.until(|d| d.r16(0x58) as u8 == next) {
            return None;
        }
        self.rp = next;
        // SAFETY: RIRB entry `rp` in the control page, published by the write pointer.
        let v = unsafe {
            self.ctl
                .add(0x400 + usize::from(next) * 8)
                .cast::<u32>()
                .read_volatile()
        };
        self.w8(0x5d, 1); // clears the response count, so QEMU sends the next one
        Some(v)
    }

    /// The codec route of the compatibility diagnostic (kernel/src/hda.rs), then a looping
    /// two-entry BDL over the PCM buffers.
    fn play(&mut self) -> bool {
        if self.verb(0, 0xf0000) != Some(0x1af4_0022) {
            return false;
        }
        for (node, body) in [(2, 0x20011), (2, 0x70610), (2, 0x3b04a), (3, 0x70740)] {
            if self.verb(node, body).is_none() {
                return false;
            }
        }
        let mut phase = 0u32;
        for i in 0..PCM / 4 {
            let v: i16 = if phase < 24_000 { 8192 } else { -8192 };
            phase = (phase + 440) % 48_000;
            // SAFETY: frame `i` of the PCM pages this process owns; no stream runs yet.
            unsafe {
                let p = self.pcm.add(i * 4).cast::<i16>();
                p.write_volatile(v);
                p.add(1).write_volatile(v);
            }
        }
        for (i, (off, len)) in [(0, PCM / 2), (PCM / 2, PCM / 2)].into_iter().enumerate() {
            let e = [
                (self.pcm_iova + off as u64) as u32,
                ((self.pcm_iova + off as u64) >> 32) as u32,
                len as u32,
                1,
            ];
            for (j, w) in e.into_iter().enumerate() {
                // SAFETY: BDL entry `i` at 0xc00 of the control page.
                unsafe {
                    self.ctl
                        .add(0xc00 + i * 16 + j * 4)
                        .cast::<u32>()
                        .write_volatile(w)
                };
            }
        }
        self.w16(SD, 1);
        if !self.until(|d| d.r16(SD) & 1 == 1) {
            return false;
        }
        self.w16(SD, 0);
        if !self.until(|d| d.r16(SD) & 1 == 0) {
            return false;
        }
        self.w8(SD + 2, 0x10);
        self.w8(SD + 3, 0x1c);
        self.w32(SD + 8, PCM as u32);
        self.w16(SD + 12, 1);
        self.w16(SD + 18, 0x11);
        self.w32(SD + 24, (self.ctl_iova + 0xc00) as u32);
        self.w32(SD + 28, ((self.ctl_iova + 0xc00) >> 32) as u32);
        self.w16(SD, 2);
        self.until(|d| d.r16(SD) & 2 == 2)
    }

    /// Bytes the stream consumed, followed through its wrapping position, until `want`.
    fn progress(&self, want: u64) -> u64 {
        let (mut last, mut total) = (self.r32(SD + 4), 0u64);
        for _ in 0..2_000_000 {
            let now = self.r32(SD + 4);
            total += u64::from(now.wrapping_sub(last).wrapping_add(PCM as u32) % PCM as u32);
            last = now;
            if total >= want || self.r8(SD + 3) & 0x18 != 0 {
                break;
            }
            yield_now();
        }
        total
    }
}

fn grant(out: &mut [u64; 3]) -> i64 {
    sc(DEVICE_GRANT, BDF, out.as_mut_ptr() as u64, 0)
}

fn dma(h: u64, pages: u64, out: &mut [u64; 2]) -> i64 {
    sc(DMA_ALLOC, h, pages, out.as_mut_ptr() as u64)
}

/// The control page and `pcm` PCM pages of grant `h`, and the controller out of reset with
/// both rings running.
fn open(to: u64, h: u64, info: &[u64; 3], pcm: u64) -> Dev {
    let (mut c, mut p) = ([0u64; 2], [0u64; 2]);
    if dma(h, 1, &mut c) != 0 || pcm > 0 && dma(h, pcm, &mut p) != 0 {
        fail(to, b"drv: dma_alloc");
    }
    let mut d = Dev {
        bar: info[0] as *mut u8,
        ctl: c[0] as *mut u8,
        ctl_iova: c[1],
        pcm: p[0] as *mut u8,
        pcm_iova: p[1],
        wp: 0,
        rp: 0,
    };
    if d.r16(0) != 0x4401 || !d.reset() || !d.rings(c[1] + 0x400) {
        fail(to, b"drv: controller");
    }
    if d.verb(0, 0xf0000) != Some(0x1af4_0022) {
        write_hex(b"drv: rings ", d.state());
        fail(to, b"drv: codec");
    }
    d
}

/// Points the response ring at `target`, which this grant does not map, reports `[mode,
/// target]` and submits a verb: the device's write must fault and end this process.
fn misdirect(d: &mut Dev, to: u64, mode: u64, target: u64) -> ! {
    d.w8(0x5c, 0);
    if !d.until(|d| d.r8(0x5c) & 2 == 0) {
        fail(to, b"drv: rirb stop");
    }
    d.w32(0x50, target as u32);
    d.w32(0x54, (target >> 32) as u32);
    d.w8(0x5c, 3);
    send(to, &[mode, target, 0, 0]);
    d.submit(0, 0xf0000);
    // The kernel ends this process at its next fault poll, between slices. Still here after
    // many slices: the write was not refused (QEMU advances RIRBWP either way).
    for _ in 0..20_000 {
        yield_now();
    }
    write(b"drv: misdirected write not refused");
    exit(5)
}

fn playing(d: &mut Dev, to: u64) {
    if !d.play() {
        write_hex(b"drv: rings ", d.state());
        write_hex(b"drv: stream ", u64::from(d.r32(SD)));
        fail(to, b"drv: play");
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let (to, from) = (block.handles[0], block.handles[1]);
    let mut m = [0u64; 4];
    if recv(from, &mut m) != 32 {
        exit(2);
    }
    let mode = m[0];
    let mut info = [0u64; 3];
    let h = grant(&mut info);
    if mode == 4 || mode == 5 {
        send(to, &[4, h as u64, 0, 0]);
        if h > 0 {
            close(h as u64);
        }
        exit(0);
    }
    if h <= 0 {
        write_hex(b"drv grant ", h as u64);
        fail(to, b"drv: no grant");
    }
    let h = h as u64;
    if mode == 6 {
        close(h);
        send(to, &[6, 0, 0, 0]);
        // SAFETY: deliberately reads the revoked window; the page fault ends this process.
        let v = unsafe { (info[0] as *const u32).read_volatile() };
        write_hex(b"drv: revoked window still mapped ", u64::from(v));
        exit(3);
    }
    if mode == 2 {
        // The kernel's sentinel page: memory of nobody this process may reach.
        let mut d = open(to, h, &info, 0);
        misdirect(&mut d, to, 2, info[2]);
    }
    let mut d = open(to, h, &info, PCM_PAGES);
    playing(&mut d, to);
    if mode == 7 {
        // The stream has read the first PCM page, so the unit has translated it. After the
        // release that page is free and poisoned; a second grant maps only a control page.
        let stale = d.pcm_iova;
        d.progress(48_000);
        close(h);
        let h = grant(&mut info);
        if h <= 0 {
            fail(to, b"drv: no second grant");
        }
        let mut d = open(to, h as u64, &info, 0);
        misdirect(&mut d, to, 7, stale);
    }
    let bytes = d.progress(192_000);
    send(to, &[1, bytes, 0, 0]);
    if mode == 3 {
        // SAFETY: deliberately invalid: the crash the kernel must contain while DMA runs.
        unsafe { core::ptr::null_mut::<u64>().write_volatile(1) };
    }
    if mode == 9 {
        exit(0); // with the grant still open: the kernel's end of process releases it
    }
    if recv(from, &mut m) != 32 {
        exit(4);
    }
    close(h);
    let mut q = [0u64; 2];
    send(to, &[3, dma(h, 1, &mut q) as u64, 0, 0]);
    exit(0)
}
