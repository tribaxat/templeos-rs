//! AD24 NIC driver process (#644, docs/AD24-First-Driver.md): asks for the device grant of
//! QEMU's RTL8139C+ 00:07.0, checks the device with the AD23 workbench's identity probe and
//! drives it in C+ mode with `klib::rtl8139` from one DMA region of its own, polling. The
//! supervisor's first message picks the case, and the driver reports `[case, ok, a, b]`:
//!   1 arp: pci_list, the workbench probe (its evidence must match probe.evidence), then an ARP
//!     request for the gateway 10.0.2.2; ok when slirp's reply names 52:55:0a:00:02:02
//!     (a = the station MAC, b = the gateway's MAC); the grant is closed after;
//!   2 baddma: point the next receive buffer at the kernel's sentinel page, report [2, 1] and
//!     send the request: the reply's DMA write faults and the kernel ends this process;
//!   3 cancel: start the controller, report [3, 1] and wait to be cancelled;
//!   4 exit: as arp, then exit 0 with the grant still open;
//!   5 probe: report [5, device_grant's result] and close the grant;
//!   7 right: report [7, device_grant's result] without GRANT_DEVICE.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

#[allow(dead_code, reason = "the driver uses part of the workbench")]
#[path = "../../../klib/src/workbench.rs"]
mod workbench;
#[allow(dead_code, reason = "the driver uses part of the module")]
#[path = "../../../klib/src/rtl8139.rs"]
mod rtl8139;
use core::fmt::Write;
use rtl8139::{FRAME_MAX, Hw, Nic, Regs};
use workbench::{Bus, Ctl, Desc, Id, Session, Trace};

const DEVICE_GRANT: u64 = 61;
const DMA_ALLOC: u64 = 62;
const PCI_LIST: u64 = 63;
const BDF: u64 = 7 << 3;
const PROBE: &str = include_str!("probe.txt");
const EVIDENCE: &str = include_str!("probe.evidence");
/// About ten seconds at QEMU's TSC rates.
const LONG: u64 = 20_000_000_000;
/// Receive polls, each after a yield, before the reply counts as missing.
const POLLS: u32 = 20_000;

struct Out {
    buf: [u8; 192],
    len: usize,
}

impl Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                write(&self.buf[..self.len]);
                self.len = 0;
            } else if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

fn out() -> Out {
    Out {
        buf: [0; 192],
        len: 0,
    }
}

fn explain(r: impl core::fmt::Display) {
    let _ = writeln!(out(), "nic {r}");
}

/// The granted BAR. Every access is bounds- and alignment-checked here, so neither the
/// workbench nor the driver logic can reach outside it.
#[derive(Clone, Copy)]
struct Mmio {
    bar: *mut u8,
    bytes: u64,
}

impl Mmio {
    fn inside(&self, off: u16, width: u8) -> bool {
        matches!(width, 1 | 2 | 4)
            && off % u16::from(width) == 0
            && u64::from(off) + u64::from(width) <= self.bytes
    }
}

impl Regs for Mmio {
    fn reg(&mut self, off: u16, width: u8) -> u32 {
        if !self.inside(off, width) {
            return u32::MAX;
        }
        // SAFETY: `inside`: aligned within the BAR the grant mapped uncached at `bar`.
        let p = unsafe { self.bar.add(usize::from(off)) };
        match width {
            // SAFETY: as above.
            1 => u32::from(unsafe { p.read_volatile() }),
            // SAFETY: as above, two-byte aligned.
            2 => u32::from(unsafe { p.cast::<u16>().read_volatile() }),
            // SAFETY: as above, four-byte aligned.
            _ => unsafe { p.cast::<u32>().read_volatile() },
        }
    }

    fn set(&mut self, off: u16, width: u8, value: u32) {
        if !self.inside(off, width) {
            return;
        }
        // SAFETY: `inside`: aligned within the BAR the grant mapped uncached at `bar`.
        let p = unsafe { self.bar.add(usize::from(off)) };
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

impl Bus for Mmio {
    fn read(&mut self, off: u16, width: u8) -> u32 {
        self.reg(off, width)
    }
    fn write(&mut self, off: u16, width: u8, value: u32) {
        self.set(off, width, value);
    }
}

/// The BAR and the DMA region `dma_alloc` mapped at `mem` (the device sees it at `iova`).
struct Dev {
    mmio: Mmio,
    mem: *mut u8,
    iova: u64,
}

impl Regs for Dev {
    fn reg(&mut self, off: u16, width: u8) -> u32 {
        self.mmio.reg(off, width)
    }
    fn set(&mut self, off: u16, width: u8, value: u32) {
        self.mmio.set(off, width, value);
    }
}

impl Hw for Dev {
    fn load(&mut self, at: usize) -> u32 {
        if at % 4 != 0 || at + 4 > rtl8139::REGION {
            return 0;
        }
        // SAFETY: an aligned dword inside the region this process holds; the device writes
        // it too, so the read is volatile.
        unsafe { self.mem.add(at).cast::<u32>().read_volatile() }
    }
    fn store(&mut self, at: usize, value: u32) {
        if at % 4 != 0 || at + 4 > rtl8139::REGION {
            return;
        }
        // SAFETY: as in `load`; volatile so descriptor words reach memory in program order.
        unsafe { self.mem.add(at).cast::<u32>().write_volatile(value) }
    }
}

/// Yields between accesses and stops past the deadline.
struct Clock(u64);

impl Ctl for Clock {
    fn stop(&mut self) -> bool {
        yield_now();
        tsc() > self.0
    }
}

/// The identity pci_list reports for 00:07.0.
fn live() -> Result<Id, i64> {
    let mut list = [0u64; 64];
    let n = sc(PCI_LIST, list.as_mut_ptr() as u64, 32, 0);
    if n < 0 {
        return Err(n);
    }
    let found = list
        .chunks(2)
        .take((n as usize).min(32))
        .find(|f| f[0] == BDF)
        .map(|f| Id::from_word(f[1]));
    if let Some(id) = found {
        let _ = writeln!(out(), "pci 00:07.0 {id}");
    }
    found.ok_or(-9)
}

/// The grant: its handle, the BAR it mapped and the kernel's sentinel page.
fn grant() -> Result<(u64, Mmio, u64), i64> {
    let mut info = [0u64; 3];
    let h = sc(DEVICE_GRANT, BDF, info.as_mut_ptr() as u64, 0);
    if h <= 0 {
        write_hex(b"nic grant refused ", h as u64);
        return Err(h);
    }
    let bar = Mmio {
        bar: info[0] as *mut u8,
        bytes: info[1],
    };
    Ok((h as u64, bar, info[2]))
}

/// The workbench's identity probe behind the grant; ok when its trace matches the evidence.
fn probe(id: Id, bar: Mmio) -> bool {
    let Ok(desc) = Desc::parse(PROBE).map_err(explain) else {
        return false;
    };
    let mut s = match Session::new(&desc, id, bar.bytes) {
        Ok(s) => s,
        Err(e) => {
            explain(e);
            return false;
        }
    };
    let mut a = match s.attempt(bar, Clock(tsc() + LONG)) {
        Ok(a) => a,
        Err(e) => {
            explain(e);
            return false;
        }
    };
    let r = a.run();
    let _ = workbench::evidence(&mut out(), &desc, id, r, a.trace.entries());
    let mut known = Trace::default();
    if let Err(e) = workbench::known_good(EVIDENCE, &desc, id, &mut known) {
        explain(e);
        return false;
    }
    let at = workbench::diverge(known.entries(), a.trace.entries());
    if let Some(i) = at {
        let _ = writeln!(out(), "nic probe diverges at {i}");
    }
    r.is_ok() && at.is_none()
}

/// A region for the rings and buffers, and the started controller.
fn start(h: u64, mmio: Mmio) -> Option<(Dev, Nic)> {
    let mut buf = [0u64; 2];
    let r = sc(DMA_ALLOC, h, rtl8139::PAGES, buf.as_mut_ptr() as u64);
    if r != 0 {
        write_hex(b"nic dma_alloc ", r as u64);
        return None;
    }
    let mut dev = Dev {
        mmio,
        mem: buf[0] as *mut u8,
        iova: buf[1],
    };
    let iova = dev.iova;
    match Nic::start(&mut dev, iova) {
        Ok(nic) => {
            let m = nic.mac;
            let _ = writeln!(
                out(),
                "nic started mac {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                m[0],
                m[1],
                m[2],
                m[3],
                m[4],
                m[5]
            );
            Some((dev, nic))
        }
        Err(e) => {
            explain(e);
            None
        }
    }
}

fn word(m: [u8; 6]) -> u64 {
    m.iter().fold(0, |w, &b| w << 8 | u64::from(b))
}

/// Sends the ARP request for the gateway and waits, bounded, for its reply.
fn arp(dev: &mut Dev, nic: &mut Nic) -> Option<[u8; 6]> {
    if let Err(e) = nic.send(dev, &rtl8139::arp_request(nic.mac)) {
        explain(e);
        return None;
    }
    let mut frame = [0u8; FRAME_MAX];
    for _ in 0..POLLS {
        match nic.recv(dev, &mut frame) {
            Ok(Some(n)) => {
                if let Some(m) = rtl8139::arp_reply(&frame[..n], nic.mac) {
                    let _ = writeln!(
                        out(),
                        "nic arp reply from {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        m[0],
                        m[1],
                        m[2],
                        m[3],
                        m[4],
                        m[5]
                    );
                    return Some(m);
                }
            }
            Ok(None) => {
                yield_now();
            }
            Err(e) => explain(e),
        }
    }
    explain("no ARP reply");
    None
}

fn case(mode: u64, to: u64, from: u64) -> [u64; 4] {
    if mode == 7 || mode == 5 {
        let r = grant();
        if let Ok((h, _, _)) = r {
            close(h);
        }
        return [mode, 1, r.map_or_else(|e| e as u64, |g| g.0), 0];
    }
    let Ok(id) = live() else {
        explain("00:07.0 not listed");
        return [mode, 0, 0, 0];
    };
    let Ok((h, bar, sentinel)) = grant() else {
        return [mode, 0, 0, 0];
    };
    let probed = mode != 1 || probe(id, bar);
    let Some((mut dev, mut nic)) = start(h, bar).filter(|_| probed) else {
        close(h);
        return [mode, 0, 0, 0];
    };
    match mode {
        2 => {
            let at = nic.next_rx();
            dev.store(at + 8, sentinel as u32);
            dev.store(at + 12, (sentinel >> 32) as u32);
            write_hex(b"nic receive buffer at sentinel ", sentinel);
            send(to, &[2, 1, 0, 0]);
            let _ = arp(&mut dev, &mut nic);
            // Not reached: the kernel ends this process at the fault.
            [2, 0, 0, 0]
        }
        3 => {
            send(to, &[3, 1, 0, 0]);
            let mut m = [0u64; 4];
            recv(from, &mut m); // cancelled while it waits
            [3, 0, 0, 0]
        }
        _ => {
            let reply = arp(&mut dev, &mut nic);
            let ok = reply == Some(rtl8139::GATEWAY_MAC);
            let r = [mode, u64::from(ok), word(nic.mac), reply.map_or(0, word)];
            if mode == 4 {
                send(to, &r);
                exit(0); // the end of the process releases the grant
            }
            close(h);
            r
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let (to, from) = (block.handles[0], block.handles[1]);
    let mut m = [0u64; 4];
    if recv(from, &mut m) != 32 {
        exit(2);
    }
    let r = case(m[0], to, from);
    send(to, &r);
    exit(0)
}
