//! AD23 workbench driver process (#643, docs/AD23-Workbench.md). It links `klib::workbench`
//! and the candidate generated from good.txt, and runs hypotheses on QEMU's HD Audio
//! controller 00:06.0 behind the AD22 device grant. Only the workbench touches the BAR: the
//! descriptions are data, and the candidate calls only mediated operations. The supervisor's
//! first message picks the case, and the driver reports `[case, ok, a, b]`:
//!   1 list: pci_list, printing each function; ok when 00:06.0 is 8086:2668;
//!   2 good: the candidate behind the grant; its trace must match good.evidence;
//!   3 stale: stale.txt is refused before any grant is asked for;
//!   4 hypothesis: incomplete.txt stops at its poll's bound, diverging where good.txt's
//!     correction inserts its two steps; the correction is accepted and its rerun matches;
//!   5 deadline: a passed deadline stops the attempt before its first access;
//!   6 cancel: reports while holding the grant and waits to be cancelled;
//!   7 right: pci_list without GRANT_DEVICE; a = its result;
//!   8 confined: the supervisor's grant was refused; a = pci_list's result.
//! Every attempt that took the grant closes it when it ends, whatever the result.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

#[allow(dead_code, reason = "the driver uses part of the workbench")]
#[path = "../../../klib/src/workbench.rs"]
mod workbench;
use core::fmt::Write;
use workbench::*;

mod candidate {
    use super::workbench::*;
    include!("candidate.rs");
}

const DEVICE_GRANT: u64 = 61;
const PCI_LIST: u64 = 63;
const BDF: u64 = 6 << 3;
const GOOD: &str = include_str!("good.txt");
const INCOMPLETE: &str = include_str!("incomplete.txt");
const STALE: &str = include_str!("stale.txt");
const EVIDENCE: &str = include_str!("good.evidence");
/// About ten seconds at QEMU's TSC rates.
const LONG: u64 = 20_000_000_000;

/// Collects formatted text and writes each line to the debug log.
struct Out {
    buf: [u8; 192],
    len: usize,
}

impl Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                self.flush();
            } else if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

impl Out {
    fn flush(&mut self) {
        write(&self.buf[..self.len]);
        self.len = 0;
    }
}

fn out() -> Out {
    Out {
        buf: [0; 192],
        len: 0,
    }
}

/// The granted BAR. The workbench checked every access against the description, whose
/// registers lie inside the grant's BAR; the bounds check here only keeps this type sound.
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

impl Bus for Mmio {
    fn read(&mut self, off: u16, width: u8) -> u32 {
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

    fn write(&mut self, off: u16, width: u8, value: u32) {
        if !self.inside(off, width) {
            return;
        }
        // SAFETY: `inside`: aligned within the BAR the grant mapped uncached at `bar`.
        let p = unsafe { self.bar.add(usize::from(off)) };
        match width {
            // SAFETY: as above; the workbench checked `value` against the width's write mask.
            1 => unsafe { p.write_volatile(value as u8) },
            // SAFETY: as above, two-byte aligned.
            2 => unsafe { p.cast::<u16>().write_volatile(value as u16) },
            // SAFETY: as above, four-byte aligned.
            _ => unsafe { p.cast::<u32>().write_volatile(value) },
        }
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

/// One anonymous page fits exactly 256 records. The next page is unmapped in this
/// fresh process, so moving the output one record forward distinguishes a lower cap.
fn arguments(list: &[u64], n: i64) -> bool {
    let addr = sc(10, 4096, 0, 0); // map_anon
    if addr <= 0 || !(1..=32).contains(&n) {
        return false;
    }
    let base = addr as u64;
    // SAFETY: this process alone owns the newly mapped, aligned page until unmap.
    let page = unsafe { &mut *(base as *mut [u64; 512]) };
    page.fill(u64::MAX);
    let zero = sc(PCI_LIST, page.as_mut_ptr() as u64, 0, 0);
    let untouched = *page == [u64::MAX; 512];
    let clamp = sc(PCI_LIST, page.as_mut_ptr() as u64, 257, 0);
    let words = n as usize * 2;
    let same = page[..words] == list[..words] && page[words..].iter().all(|&w| w == u64::MAX);
    page.fill(u64::MAX);
    let short = sc(PCI_LIST, page[2..].as_mut_ptr() as u64, 257, 0);
    let clean = *page == [u64::MAX; 512];
    let fault = sc(PCI_LIST, GUARD, 1, 0);
    let mut o = out();
    let _ = writeln!(
        o,
        "pci_list zero={} untouched={untouched} clamp={} same={same} short={short} clean={clean} unmapped={fault}",
        zero == n,
        clamp == n
    );
    sc(11, base, 4096, 0) == 0
        && zero == n
        && untouched
        && clamp == n
        && same
        && short == E_FAULT
        && clean
        && fault == E_FAULT
}

/// The identity pci_list reports for 00:06.0, after printing every function.
fn live(print: bool) -> Result<Id, i64> {
    let mut list = [0u64; 64];
    let n = sc(PCI_LIST, list.as_mut_ptr() as u64, 32, 0);
    if n < 0 {
        return Err(n);
    }
    if print && !arguments(&list, n) {
        return Err(E_INVAL);
    }
    let mut found = Err(-9);
    for f in list.chunks(2).take((n as usize).min(32)) {
        let id = Id::from_word(f[1]);
        if print {
            let mut o = out();
            let _ = writeln!(
                o,
                "pci {:02x}:{:02x}.{} {id}",
                f[0] >> 8,
                f[0] >> 3 & 31,
                f[0] & 7
            );
        }
        if f[0] == BDF {
            found = Ok(id);
        }
    }
    found
}

fn explain(r: impl core::fmt::Display) {
    let mut o = out();
    let _ = writeln!(o, "wb {r}");
}

fn print_evidence(desc: &Desc<'_>, id: Id, r: Result<(), Stop>, t: &Trace) {
    let mut o = out();
    let _ = evidence(&mut o, desc, id, r, t.entries());
}

/// The first divergence from the known-good trace of `desc` on `id`, printed; None when they
/// agree.
fn compare(desc: &Desc<'_>, id: Id, t: &Trace) -> Option<usize> {
    let mut known = Trace::default();
    if let Err(e) = known_good(EVIDENCE, desc, id, &mut known) {
        explain(e);
        return Some(0);
    }
    let at = diverge(known.entries(), t.entries());
    if let Some(i) = at {
        let mut o = out();
        let _ = write!(o, "wb diverge at {i}: want ");
        match known.entries().get(i) {
            Some(e) => {
                let _ = write!(o, "{e}");
            }
            None => {
                let _ = write!(o, "end");
            }
        }
        let _ = write!(o, ", got ");
        match t.entries().get(i) {
            Some(e) => {
                let _ = writeln!(o, "{e}");
            }
            None => {
                let _ = writeln!(o, "end");
            }
        }
    }
    at
}

/// The grant: its handle and the BAR it mapped.
fn grant() -> Option<(u64, Mmio)> {
    let mut info = [0u64; 3];
    let h = sc(DEVICE_GRANT, BDF, info.as_mut_ptr() as u64, 0);
    if h <= 0 {
        write_hex(b"wb grant refused ", h as u64);
        return None;
    }
    Some((
        h as u64,
        Mmio {
            bar: info[0] as *mut u8,
            bytes: info[1],
        },
    ))
}

/// Runs `desc` (or, with `cand`, the candidate) in one attempt of a new session; prints the
/// evidence and returns the result and the trace.
fn attempt(
    desc: &Desc<'_>,
    id: Id,
    bar: &Mmio,
    deadline: u64,
    cand: bool,
) -> Option<(Result<(), Stop>, Trace)> {
    let mut s = match Session::new(desc, id, bar.bytes) {
        Ok(s) => s,
        Err(e) => {
            explain(e);
            return None;
        }
    };
    let bus = Mmio {
        bar: bar.bar,
        bytes: bar.bytes,
    };
    let mut a = match s.attempt(bus, Clock(deadline)) {
        Ok(a) => a,
        Err(e) => {
            explain(e);
            return None;
        }
    };
    let r = if cand {
        candidate::run(&mut a)
    } else {
        a.run()
    };
    if let Err(e) = r {
        explain(e);
    }
    print_evidence(desc, id, r, &a.trace);
    Some((r, a.trace))
}

fn parse(text: &str) -> Option<Desc<'_>> {
    Desc::parse(text).map_err(explain).ok()
}

fn case(mode: u64, to: u64, from: u64) -> [u64; 4] {
    if mode == 8 {
        let mut list = [u64::MAX; 64];
        let r = sc(PCI_LIST, list.as_mut_ptr() as u64, 32, 0);
        return [8, u64::from(list == [u64::MAX; 64]), r as u64, 0];
    }
    if mode == 7 {
        let r = live(false).err().unwrap_or(0);
        return [7, 1, r as u64, 0];
    }
    let Ok(id) = live(mode == 1) else {
        explain("00:06.0 not listed");
        return [mode, 0, 0, 0];
    };
    if mode == 1 {
        return [1, u64::from(id == QEMU_HDA), 0, 0];
    }
    if mode == 3 {
        let ok = parse(STALE).is_some_and(|d| match identify(&d, id) {
            Err(e) => {
                explain(e);
                matches!(e.why, Why::Stale { .. })
            }
            Ok(()) => false,
        });
        return [3, u64::from(ok), 0, 0];
    }
    let (Some(good), Some(inc)) = (parse(GOOD), parse(INCOMPLETE)) else {
        return [mode, 0, 0, 0];
    };
    // Identity first: a stale match never asks for the grant.
    if identify(&good, id).is_err() {
        return [mode, 0, 0, 0];
    }
    let Some((h, bar)) = grant() else {
        return [mode, 0, 0, 0];
    };
    let now = tsc();
    let res = match mode {
        2 => attempt(&good, id, &bar, now + LONG, true).map_or([2, 0, 0, 0], |(r, t)| {
            let ok = r.is_ok() && compare(&good, id, &t).is_none();
            [2, u64::from(ok), t.entries().len() as u64, 0]
        }),
        4 => {
            let first = attempt(&inc, id, &bar, now + LONG, false);
            let stopped = first.as_ref().is_some_and(|(r, t)| {
                matches!(r, Err(Stop::Timeout { step: 9, .. })) && compare(&inc, id, t) == Some(8)
            });
            let fixed = correct(&inc, &good);
            if let Ok(n) = fixed {
                write_hex(b"wb correction inserts ", n as u64);
            }
            let rerun = fixed == Ok(2)
                && attempt(&good, id, &bar, tsc() + LONG, false)
                    .is_some_and(|(r, t)| r.is_ok() && compare(&good, id, &t).is_none());
            [4, u64::from(stopped && rerun), 0, 0]
        }
        5 => attempt(&good, id, &bar, 0, false).map_or([5, 0, 0, 0], |(r, t)| {
            let ok = r == Err(Stop::Cancelled { step: 1 }) && t.entries().is_empty();
            [5, u64::from(ok), 0, 0]
        }),
        _ => {
            send(to, &[6, 1, 0, 0]);
            let mut m = [0u64; 4];
            recv(from, &mut m); // cancelled while it waits
            [6, 0, 0, 0]
        }
    };
    // Every end of an attempt revokes the grant.
    close(h);
    res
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
