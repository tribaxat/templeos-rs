use super::sim::{BASE, Sim};
use super::*;

/// 6 queue pages and 32 bounce pages: one full 128 KiB transfer.
const PAGES: usize = BOUNCE + 32;

fn started(blocks: &[u64]) -> (Sim, Ctl) {
    let mut s = Sim::new(PAGES, blocks);
    let stopped = stop(&mut s, 0x2000).unwrap();
    let c = Ctl::start(&mut s, stopped).unwrap();
    (s, c)
}

fn fill(s: &mut Sim, bytes: usize, seed: u8) {
    for (i, b) in s.mem[BOUNCE * n::PAGE..][..bytes].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(seed);
    }
}

#[test]
fn start_identifies() {
    let (s, c) = started(&[2048]);
    assert!(s.master);
    assert_eq!(c.ns.blocks, 2048);
    assert_eq!(c.ns.blk_size, 512);
    assert_eq!(c.sdk, None);
    assert_eq!(c.ctrl.model, "QEMU NVMe Ctrl");
    assert_eq!(c.ctrl.max_transfer, 128 << 10);
    assert!(s.logged("nvme: cap="));
    let (_, c) = started(&[2048, 64]);
    assert_eq!(c.sdk.map(|n| n.blocks), Some(64));
}

#[test]
fn write_read_round_trip() {
    let (mut s, mut c) = started(&[2048]);
    let max = c.max_blocks(&s, &c.ns);
    assert_eq!(max, 256);
    // One page, two pages (PRP2) and a full transfer (PRP list).
    for (lba, k) in [(3, 1), (10, 16), (100, max)] {
        let bytes = k as usize * 512;
        fill(&mut s, bytes, lba as u8);
        let want = s.mem[BOUNCE * n::PAGE..][..bytes].to_vec();
        c.transfer(&mut s, DATA_NSID, true, lba, k).unwrap();
        assert_eq!(&s.disks[0][lba as usize * 512..][..bytes], &want[..]);
        s.mem[BOUNCE * n::PAGE..].fill(0);
        c.transfer(&mut s, DATA_NSID, false, lba, k).unwrap();
        assert_eq!(&s.mem[BOUNCE * n::PAGE..][..bytes], &want[..]);
    }
    c.flush(&mut s).unwrap();
    assert_eq!(s.flushes, 1);
    assert!(s.faults.is_empty() && !c.offline);
}

#[test]
fn requests_refused_before_the_controller() {
    let (mut s, mut c) = started(&[2048, 64]);
    let before = s.commands;
    assert!(c.transfer(&mut s, SDK_NSID, true, 0, 1).is_err());
    assert!(c.transfer(&mut s, DATA_NSID, false, 2047, 2).is_err());
    assert!(c.transfer(&mut s, DATA_NSID, false, u64::MAX, 1).is_err());
    assert!(c.transfer(&mut s, DATA_NSID, false, 0, 0).is_err());
    assert!(c.transfer(&mut s, DATA_NSID, false, 0, 257).is_err());
    assert!(c.transfer(&mut s, 3, false, 0, 1).is_err());
    assert_eq!(s.commands, before);
    assert!(c.transfer(&mut s, SDK_NSID, false, 63, 1).is_ok());
}

#[test]
fn hung_controller_goes_offline() {
    let (mut s, mut c) = started(&[2048]);
    s.hang = true;
    assert_eq!(c.transfer(&mut s, DATA_NSID, false, 0, 1), Err(TIMED_OUT));
    assert!(c.offline && !s.master);
    assert!(s.logged("no completion in 1000 ms; waiting once more"));
    assert!(s.logged("nvme: offline; its pages stay quarantined"));
    let n = s.commands;
    assert_eq!(c.transfer(&mut s, DATA_NSID, false, 0, 1), Err(OFFLINE));
    assert_eq!(s.commands, n);
}

#[test]
fn frozen_clock_fails_the_wait() {
    let (mut s, mut c) = started(&[2048]);
    s.hang = true;
    s.step = 0;
    assert_eq!(
        c.transfer(&mut s, DATA_NSID, false, 0, 1),
        Err("the HPET is frozen")
    );
    assert!(c.offline);
}

#[test]
fn injected_faults() {
    let run = |f: Fault, write: bool| {
        let (mut s, mut c) = started(&[2048]);
        s.mapped = Some(alloc::vec::Vec::new());
        c.inject = Some(f);
        c.armed = true;
        let r = c.transfer(&mut s, DATA_NSID, write, 0, 1);
        (s, c, r)
    };
    let (s, c, r) = run(Fault::Status, false);
    assert_eq!(r, Err(STATUS));
    assert!(!c.offline && s.logged("nvme: injecting fault status"));
    let (_, c, r) = run(Fault::Cid, false);
    assert_eq!(r, Err("completion refused"));
    assert!(c.offline);
    let (_, c, r) = run(Fault::Offline, false);
    assert_eq!(r, Err(OFFLINE));
    assert!(c.offline);
    let (s, c, r) = run(Fault::Slow, false);
    assert_eq!(r, Ok(()));
    assert!(!c.offline && s.logged("waiting once more"));
    let (_, c, r) = run(Fault::Timeout, false);
    assert_eq!(r, Err(TIMED_OUT));
    assert!(c.offline);
    // A write never takes `forge`; the next read does, and the Identify page it names faults.
    let (mut s, mut c, r) = run(Fault::Forge, true);
    assert_eq!(r, Ok(()));
    assert!(c.armed);
    let ident = s.mem[IDENT * n::PAGE..][..n::PAGE].to_vec();
    s.disks[0][..512].fill(0x5A);
    assert!(c.transfer(&mut s, DATA_NSID, false, 0, 1).is_err());
    assert_eq!(s.faults, [BASE + (IDENT * n::PAGE) as u64]);
    assert_eq!(&s.mem[IDENT * n::PAGE..][..n::PAGE], &ident[..]);
    assert!(!c.offline);
    // The fault was taken once: the next read succeeds.
    assert!(c.transfer(&mut s, DATA_NSID, false, 0, 1).is_ok());
}

#[test]
fn confined_pages_are_mapped_per_command() {
    let (mut s, mut c) = started(&[2048]);
    s.mapped = Some(alloc::vec::Vec::new());
    fill(&mut s, 3 * 512, 1);
    c.transfer(&mut s, DATA_NSID, true, 5, 3).unwrap();
    assert_eq!(s.mapped.as_deref(), Some(&[][..]));
    assert!(s.faults.is_empty());
}

#[test]
fn stop_checks_registers() {
    struct Bad(u64, u32, u32);
    impl Regs for Bad {
        fn r32(&mut self, off: usize) -> u32 {
            match off {
                0 => self.0 as u32,
                4 => (self.0 >> 32) as u32,
                8 => self.1,
                0x1C => self.2,
                _ => 0,
            }
        }
        fn w32(&mut self, _: usize, _: u32) {}
        fn now_us(&mut self) -> u64 {
            0
        }
        fn log(&mut self, _: core::fmt::Arguments) {}
    }
    let cap = 63 | 1 << 24 | 1 << 37;
    assert_eq!(
        stop(&mut Bad(u64::MAX, 0x10400, 0), 0x2000).err(),
        Some("CAP refused")
    );
    assert_eq!(
        stop(&mut Bad(cap, 0x10400, 0), 0x1008).err(),
        Some("BAR0 too small for the I/O doorbells")
    );
    assert_eq!(stop(&mut Bad(cap, 0, 0), 0x2000).err(), Some("VS refused"));
    assert_eq!(
        stop(&mut Bad(cap, 0x10400, u32::MAX), 0x2000).err(),
        Some("shutdown state or all ones")
    );
    assert_eq!(
        stop(&mut Bad(cap, 0x10400, 2), 0x2000).err(),
        Some("CSTS.CFS")
    );
    // An enabled controller is disabled before anything else.
    let mut s = Sim::new(PAGES, &[16]);
    s.cc = 1;
    s.csts = 1;
    assert!(stop(&mut s, 0x2000).is_ok());
    assert_eq!((s.cc & 1, s.csts & 1), (0, 0));
}

#[test]
fn fault_names() {
    for f in Fault::ALL {
        assert_eq!(Fault::parse(f.name()), Some(f));
    }
    assert_eq!(Fault::parse("sdkwrite"), None);
}

/// The kernel's link and the driver's controller logic over the simulator: what the block
/// channel carries is what the kernel driver path would have done (#767).
#[test]
fn served_over_the_block_channel() {
    use crate::blkchan::{E_IO, Error, Link};
    let (mut s, mut c) = started(&[2048, 64]);
    let mut link = Link::default();
    link.open();
    let h = link.greet(&c.hello(&s).encode()).unwrap();
    assert_eq!((h.blocks, h.sdk_blocks, h.max_blocks), (2048, 64, 256));
    // A write: the kernel fills the bounce buffer, the driver serves the message.
    fill(&mut s, 4 * 512, 9);
    let want = s.mem[BOUNCE * n::PAGE..][..4 * 512].to_vec();
    let w = Req::Write {
        nsid: 1,
        lba: 40,
        blocks: 4,
    };
    let m = link.submit(w, 0, 1000).unwrap();
    let a = c.serve(&mut s, &m).unwrap();
    assert_eq!(link.take(&a), Ok(Some(0)));
    assert_eq!(&s.disks[0][40 * 512..][..4 * 512], &want[..]);
    s.mem[BOUNCE * n::PAGE..].fill(0);
    let r = Req::Read {
        nsid: 1,
        lba: 40,
        blocks: 4,
    };
    let a = c.serve(&mut s, &link.submit(r, 0, 1000).unwrap()).unwrap();
    assert_eq!(link.take(&a), Ok(Some(0)));
    assert_eq!(&s.mem[BOUNCE * n::PAGE..][..4 * 512], &want[..]);
    // The SDK namespace refuses writes; the bound refuses a request before the driver.
    let w = Req::Write {
        nsid: 2,
        lba: 0,
        blocks: 1,
    };
    let a = c.serve(&mut s, &link.submit(w, 0, 1000).unwrap()).unwrap();
    assert_eq!(link.take(&a), Ok(Some(E_IO)));
    let big = Req::Read {
        nsid: 1,
        lba: 0,
        blocks: 257,
    };
    assert_eq!(link.submit(big, 0, 1000), Err(Error::TooLarge));
    let f = Req::Flush { nsid: 1 };
    let a = c.serve(&mut s, &link.submit(f, 0, 1000).unwrap()).unwrap();
    assert_eq!(link.take(&a), Ok(Some(0)));
    assert_eq!(s.flushes, 1);
    assert_eq!(c.serve(&mut s, &[0; 31]), None);
}

/// A driver that dies between submitting a write and its completion: the kernel fails the
/// request, the next instance answers only its own requests.
#[test]
fn crash_mid_write() {
    use crate::blkchan::Link;
    let (mut s, mut c) = started(&[2048]);
    let mut link = Link::default();
    link.open();
    link.greet(&c.hello(&s).encode()).unwrap();
    let w = Req::Write {
        nsid: 1,
        lba: 1,
        blocks: 1,
    };
    let m = link.submit(w, 0, 1000).unwrap();
    s.hang = true; // fetched, never completed: the process is then ended
    let (seq, _) = Req::decode(&m).unwrap();
    assert_eq!(link.open(), Some(seq));
    // The new instance: a fresh controller start on the same disk.
    s.hang = false;
    let stopped = stop(&mut s, 0x2000).unwrap();
    s.master = false;
    let mut c2 = Ctl::start(&mut s, stopped).unwrap();
    link.greet(&c2.hello(&s).encode()).unwrap();
    let late = c.serve(&mut s, &m);
    assert!(late.is_some_and(|a| link.take(&a) == Ok(None)));
    let r = Req::Read {
        nsid: 1,
        lba: 1,
        blocks: 1,
    };
    let a = c2.serve(&mut s, &link.submit(r, 0, 1000).unwrap()).unwrap();
    assert_eq!(link.take(&a), Ok(Some(0)));
}
