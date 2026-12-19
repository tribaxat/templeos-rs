//! AD24 supervisor (#644): starts the AD6 peer P (image 1) and a fresh NIC driver D (image 2,
//! tools/fixtures/ad24/drv.rs) per case, judges each case by D's report `[case, ok, a, b]` and
//! its terminal record, checks P between cases and writes `test <name> pass|fail`. When the
//! grant is refused (no NIC in the build, or no IOMMU), the arp case still runs and must fail:
//! the unsupported baseline; `isolation` then records that P kept running.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const CANCELLED: i64 = -200;
const DEVICE_FAULT: i64 = -300;
const E_NOENT: i64 = -9;
const PROCESS_GRANT: u64 = 47;
const GRANT_DEVICE: u64 = 8;
const DRV: u64 = 2;
/// 52:54:00:12:34:56 and slirp's gateway 52:55:0a:00:02:02.
const MAC: u64 = 0x5254_0012_3456;
const GATEWAY: u64 = 0x5255_0a00_0202;

/// D in `mode`, granted the device right unless `right` is false.
fn driver(mode: u64, right: bool) -> Option<[u64; 3]> {
    let mut h = [0u64; 3];
    if spawn(DRV, &mut h) != 0 {
        return None;
    }
    if right && sc(PROCESS_GRANT, h[0], GRANT_DEVICE, 0) != 0 || send(h[1], &[mode, 0, 0, 0]) != 0 {
        close3(h);
        return None;
    }
    Some(h)
}

/// D's report and its terminal record.
fn run(mode: u64, right: bool) -> Option<([u64; 4], i64)> {
    let h = driver(mode, right)?;
    let mut m = [0u64; 4];
    let got = recv(h[2], &mut m) == 32;
    let code = wait(h[0]);
    close3(h);
    (got && m[0] == mode).then_some((m, code))
}

/// The ARP exchange: D's report names both MACs and D exited 0.
fn arp(mode: u64) -> bool {
    run(mode, true).is_some_and(|(m, code)| {
        write_hex(b"D gateway ", m[3]);
        m[1] == 1 && m[2] == MAC && m[3] == GATEWAY && code == 0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    write(b"counts start");
    let Some((ph, _, mut p)) = start_peer(block) else {
        verdict(b"peer", false);
        exit(1);
    };
    verdict(
        b"right",
        run(7, false).is_some_and(|(m, c)| m[2] as i64 == E_RIGHTS && c == 0) && p.alive(),
    );
    let probe = run(5, true).map(|(m, _)| m[2] as i64);
    write_hex(b"probe grant ", probe.unwrap_or(0) as u64);
    if probe == Some(E_NOENT) {
        // The unsupported baseline: the device-specific operation must fail.
        verdict(b"arp", arp(1));
        verdict(b"isolation", p.alive());
    } else {
        verdict(b"arp", arp(1) && p.alive());
        // A receive buffer at the sentinel page: the reply's write faults and ends D.
        let bad = driver(2, true).is_some_and(|h| {
            let mut m = [0u64; 4];
            let ok = recv(h[2], &mut m) == 32 && m[..2] == [2, 1];
            let code = wait(h[0]);
            write_hex(b"D record ", code as u64);
            close3(h);
            ok && code == DEVICE_FAULT
        });
        verdict(b"baddma", bad && p.alive());
        // Cancelled while it holds the grant with both engines running.
        let cancelled = driver(3, true).is_some_and(|h| {
            let mut m = [0u64; 4];
            let ok = recv(h[2], &mut m) == 32
                && m[..2] == [3, 1]
                && cancel(h[0]) == 0
                && wait(h[0]) == CANCELLED;
            close3(h);
            ok
        });
        verdict(b"cancel", cancelled && p.alive());
        // Exit with the grant open: the end of the process releases it.
        verdict(b"exit", arp(4) && p.alive());
        // The exchange again after every kind of end.
        verdict(b"after", arp(1) && p.alive());
    }
    end_peer(ph, &p);
    close3(ph);
    write(b"counts end");
    exit(0)
}
