//! AD7 loader supervisor (#40): S11 and the `map_anon` part of S13 of
//! docs/AD6-Process-Contract.md. Image 1 is the AD6 peer P, image 2 the application `app.rs`
//! with its arguments, and images 3 onward the malformed copies `test_ad7_loader.py` makes, as
//! many as AD7_BAD says. Each malformed image must be refused by `process_spawn` with `E_INVAL`,
//! the last, too large to map, with `E_LIMIT`, while P keeps answering; the kernel logs the reason and its counts around the refusals.
//! X2 (#321): S13 again in a culprit granted 64 MiB, a culprit granted 1,040 MiB that holds
//! 1 GiB and is cancelled, and grants the call or the pool refuses, with counts around them.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const fn dec(s: Option<&str>) -> u64 {
    let Some(s) = s else { return 0 };
    let b = s.as_bytes();
    let (mut i, mut v) = (0, 0u64);
    while i < b.len() {
        v = v * 10 + (b[i] - b'0') as u64;
        i += 1;
    }
    v
}

const BAD: u64 = dec(option_env!("AD7_BAD"));

/// S11: every malformed image refused before anything is made, P unharmed; then the good
/// image starts, writes its arguments and exits with the status it is given.
fn s11(p: &mut Peer) -> bool {
    write(b"counts before");
    let mut ok = BAD > 0;
    for i in 3..3 + BAD {
        let mut h = [0u64; 3];
        let r = spawn(i, &mut h);
        // The last copy passes the checks and fails mapping at the 16 MiB bound.
        let want = if i == 2 + BAD { E_LIMIT } else { E_INVAL };
        if r != want {
            write_hex(b"S11 spawn result ", r as u64);
            ok = false;
        }
        ok &= p.alive();
    }
    write(b"counts refused");
    let Some(h) = culprit([0, 42, 0, 0]) else {
        return false;
    };
    let code = wait(h[0]);
    close3(h);
    if code != 42 {
        write_hex(b"S11 record ", code as u64);
    }
    ok && code == 42 && p.alive()
}

/// S13, `map_anon` and `unmap`: see `app.rs` for the order of the results. With `mib` 0 at
/// the default 16 MiB bound, else in a culprit granted `mib` MiB, which fits `least` regions.
fn s13(p: &mut Peer, mib: u64, least: i64) -> bool {
    let mut r = [0i64; 24];
    let n = if mib == 0 {
        results([1, 0, 0, 0], &mut r)
    } else {
        let mut h = [0u64; 3];
        if spawn_grant(CULPRIT, &mut h, mib) != 0 || send(h[1], &[1, 0, 0, 0]) != 0 {
            return false;
        }
        collect(h, &mut r)
    };
    let fit = r[4];
    let want = [
        0, 1, E_INVAL, 0, fit, E_LIMIT, fit, fit, E_LIMIT, 1, 0, E_INVAL, E_INVAL, 1, E_INVAL, E_INVAL, E_INVAL,
        E_INVAL, E_LIMIT, 1,
    ];
    write_hex(b"S13 1 MiB regions ", fit as u64);
    let mut ok = same(b"S13", &r[..n], &want) && fit >= least;
    // A page read after its `unmap` faults.
    let Some(h) = culprit([2, 0, 0, 0]) else {
        return false;
    };
    let code = wait(h[0]);
    close3(h);
    ok &= code == -114;
    ok && p.alive()
}

/// X2: grants the call refuses (below 16 MiB) or the pool cannot supply (1 TiB) start
/// nothing; a culprit granted 1,040 MiB, refused the call itself, maps 1 GiB and is cancelled.
/// The kernel logs its counts before the refusals, after them, while the culprit holds 1 GiB
/// and after its cancel.
fn grant(p: &mut Peer) -> bool {
    write(b"counts grant");
    let mut h = [0u64; 3];
    let mut ok = spawn_grant(CULPRIT, &mut h, 15) == E_INVAL;
    ok &= spawn_grant(CULPRIT, &mut h, 1 << 20) == E_LIMIT;
    ok &= h == [0; 3];
    write(b"counts nogrant");
    if spawn_grant(CULPRIT, &mut h, 1040) != 0 || send(h[1], &[3, 0, 0, 0]) != 0 {
        return false;
    }
    let mut m = [0u64; 4];
    ok &= recv(h[2], &mut m) == 32 && m == [3, 1024, E_RIGHTS as u64, 0];
    write(b"counts held");
    ok &= cancel(h[0]) == 0 && wait(h[0]) == -200;
    close3(h);
    write(b"counts freed");
    if !ok {
        write_hex(b"grant regions ", m[1]);
        write_hex(b"grant call ", m[2]);
    }
    ok && p.alive()
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let Some((ph, _, mut p)) = start_peer(block) else {
        write(b"supervisor: no peer");
        exit(1);
    };
    verdict(b"S11", s11(&mut p));
    verdict(b"S13", s13(&mut p, 0, 8));
    verdict(b"S13grant", s13(&mut p, 64, 56));
    verdict(b"grant", grant(&mut p));
    end_peer(ph, &p);
    exit(0)
}
