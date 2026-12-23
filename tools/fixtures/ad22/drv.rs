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
#[path = "../../drivers/hda.rs"]
mod hda;
use hda::{Dev, SD};

const DEVICE_GRANT: u64 = 61;
const DMA_ALLOC: u64 = 62;
const BDF: u64 = 6 << 3;
/// 64 KiB of PCM beside the control page.
const PCM_PAGES: u64 = 16;
const PCM: usize = PCM_PAGES as usize * 4096;

fn fail(to: u64, why: &[u8]) -> ! {
    write(why);
    send(to, &[99, 0, 0, 0]);
    exit(1)
}

/// A looping 440 Hz square wave.
fn play(d: &mut Dev) -> bool {
    let mut phase = 0u32;
    for i in 0..PCM / 4 {
        d.frame(i, if phase < 24_000 { 8192 } else { -8192 });
        phase = (phase + 440) % 48_000;
    }
    d.route() && d.start()
}

/// Bytes the stream consumed, followed through its wrapping position, until `want`.
fn progress(d: &Dev, want: u64) -> u64 {
    let (mut last, mut total) = (d.position(), 0u64);
    for _ in 0..2_000_000 {
        total += d.moved(&mut last);
        if total >= want || d.r8(SD + 3) & 0x18 != 0 {
            break;
        }
        yield_now();
    }
    total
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
        pcm_bytes: pcm as usize * 4096,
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
    if !play(d) {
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
        progress(&d, 48_000);
        close(h);
        let h = grant(&mut info);
        if h <= 0 {
            fail(to, b"drv: no second grant");
        }
        let mut d = open(to, h as u64, &info, 0);
        misdirect(&mut d, to, 7, stale);
    }
    let bytes = progress(&d, 192_000);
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
