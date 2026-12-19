//! AD22 supervisor (#642): starts the AD6 peer P (image 1) and a fresh driver D (image 2,
//! tools/fixtures/ad22/drv.rs) per case, judges each case by D's reports, the kernel's terminal
//! records and P's answers, and writes `test <name> pass|fail`. Without an enforced IOMMU only
//! `isolation` runs: the grant must be refused. When the cancel case's release fails its stop
//! proof, `quarantine` follows `cancel` and ends the run: the next grant must be refused.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const CANCELLED: i64 = -200;
const DEVICE_FAULT: i64 = -300;
const PAGE_FAULT: i64 = -114;
const E_NOENT: i64 = -9;
const E_EXIST: i64 = -11;
const PROCESS_GRANT: u64 = 47;
const GRANT_DEVICE: u64 = 8;
const DRV: u64 = 2;

/// A driver given `mode`, granted the device right unless `right` is false.
fn driver(mode: u64, right: bool) -> Option<[u64; 3]> {
    let mut h = [0u64; 3];
    if spawn(DRV, &mut h) != 0 {
        return None;
    }
    if right && sc(PROCESS_GRANT, h[0], GRANT_DEVICE, 0) != 0 {
        return None;
    }
    (send(h[1], &[mode, 0, 0, 0]) == 0).then_some(h)
}

fn report(h: &[u64; 3]) -> [u64; 4] {
    let mut m = [0u64; 4];
    if recv(h[2], &mut m) != 32 {
        m[0] = 98;
    }
    m
}

/// Plays until D reports a second of stream progress; true with D still holding the grant.
fn playing(h: &[u64; 3]) -> bool {
    let m = report(h);
    write_hex(b"D stream bytes ", m[1]);
    m[0] == 1 && m[1] >= 192_000
}

/// Plays, then stops through `[0]`: D closes the grant and its old handle must be stale.
fn play_and_stop(p: &mut Peer, contend: bool) -> bool {
    let Some(h) = driver(1, true) else {
        return false;
    };
    let mut ok = playing(&h) && p.alive();
    if contend {
        // Conflicting ownership: a second driver with the right is refused while D holds it.
        let refused = driver(4, true).is_some_and(|c| {
            let m = report(&c);
            write_hex(b"contender grant ", m[1]);
            let r = m[0] == 4 && m[1] as i64 == E_EXIST && wait(c[0]) == 0;
            close3(c);
            r
        });
        verdict(b"contend", refused);
        ok &= refused;
    }
    ok &= send(h[1], &[0, 0, 0, 0]) == 0;
    let m = report(&h);
    ok &= m[0] == 3 && m[1] as i64 == E_BADHANDLE && wait(h[0]) == 0;
    close3(h);
    ok && p.alive()
}

/// A driver that must end with `code` after its report `first`.
fn ends(p: &mut Peer, mode: u64, first: u64, code: i64) -> bool {
    let Some(h) = driver(mode, true) else {
        return false;
    };
    let m = report(&h);
    if mode == 7 {
        write_hex(b"D stale page ", m[1]);
    }
    let got = wait(h[0]);
    write_hex(b"D record ", got as u64);
    close3(h);
    m[0] == first && got == code && p.alive()
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    write(b"counts start");
    let Some((ph, _, mut p)) = start_peer(block) else {
        verdict(b"peer", false);
        exit(1);
    };
    // A process without the right is refused before isolation is even considered.
    let unright = driver(5, false).is_some_and(|h| {
        let m = report(&h);
        let r = m[0] == 4 && m[1] as i64 == E_RIGHTS && wait(h[0]) == 0;
        close3(h);
        r
    });
    verdict(b"right", unright);
    let probe = || {
        driver(5, true).map(|h| {
            let m = report(&h);
            wait(h[0]);
            close3(h);
            m[1] as i64
        })
    };
    let first = probe();
    write_hex(b"probe grant ", first.unwrap_or(0) as u64);
    let second = if first == Some(E_NOENT) { first } else { probe() };
    write_hex(b"second grant ", second.unwrap_or(0) as u64);
    if first == Some(E_NOENT) {
        verdict(b"isolation", p.alive());
    } else {
        // Audio from a protected process, cancelled while the stream runs.
        let cancelled = driver(1, true).is_some_and(|h| {
            let mut ok = playing(&h) && p.alive();
            ok &= cancel(h[0]) == 0 && wait(h[0]) == CANCELLED;
            close3(h);
            ok && p.alive()
        });
        verdict(b"cancel", cancelled);
        // A grant after that release, which held 17 pages: refused only when the release
        // failed its stop proof (the quarantine boot injects that failure).
        let after = probe();
        write_hex(b"after cancel grant ", after.unwrap_or(0) as u64);
        if after == Some(E_NOENT) {
            verdict(b"quarantine", second.is_some_and(|h| h > 0) && p.alive());
            end_peer(ph, &p);
            close3(ph);
            write(b"counts end");
            exit(0)
        }
        verdict(b"restart", play_and_stop(&mut p, true));
        verdict(b"revoked", ends(&mut p, 6, 6, PAGE_FAULT));
        verdict(b"baddma", ends(&mut p, 2, 2, DEVICE_FAULT));
        verdict(b"crash", ends(&mut p, 3, 1, PAGE_FAULT));
        verdict(b"aftercrash", play_and_stop(&mut p, false));
        // A device write to a page the previous grant held faults after the revocation.
        verdict(b"stale", ends(&mut p, 7, 7, DEVICE_FAULT));
        // Exit with the grant open: the end of the process releases it; a new one plays.
        let exited = driver(9, true).is_some_and(|h| {
            let ok = playing(&h) && wait(h[0]) == 0;
            close3(h);
            ok
        });
        verdict(b"exit", exited && play_and_stop(&mut p, false));
    }
    end_peer(ph, &p);
    close3(ph);
    write(b"counts end");
    exit(0)
}
