//! The AD16 supervisor (#58, docs/AD16-Policy.md), image 0 of `test_ad16_policy.py`'s
//! `/Modern/Run.TXT`, with the arguments `<probe size> <probe crc>` of image 1
//! (`tools/fixtures/ad16/probe.rs`). It installs the probe as `probe`, makes the projects `ws`
//! (with `a.txt`) and `other` (with `Key.TXT`) and the top-level `Key.TXT`, then runs the rows of
//! the contract's scenario and reports each as `test ad16.<row> pass|fail`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../session.rs"]
#[allow(dead_code)]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use session::{install, put};
use tos::*;

const PROBE: u64 = 1;
const KEY: &[u8] = b"stand-in credential\n";

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test ", name, v].concat());
}

/// The whole file `name`, or its error.
fn get(name: &[u8]) -> Result<Vec<u8>, i64> {
    let h = open(name, OPEN_READ)?;
    let mut buf = alloc::vec![0u8; 256];
    let n = read(h, &mut buf);
    close(h);
    buf.truncate(usize::try_from(n).map_err(|_| n)?);
    Ok(buf)
}

/// A launch request for `probe <mode>` from the directory `cwd`.
fn request(mode: &[u8], cwd: &[u8]) -> Vec<u8> {
    [&2u32.to_le_bytes()[..], b"probe\0", mode, b"\0", cwd, b"\0"].concat()
}

/// Everything a stream holds until its sender ends.
fn drain(h: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; CHUNK];
    loop {
        let n = recv(h, &mut buf);
        if n < 0 {
            return out;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
}

/// Standard output and error (empty without one) of a launched child until it ends, and its
/// status.
fn collect(h: &[u64; 4]) -> (Vec<u8>, Vec<u8>, i64) {
    let out = drain(h[2]);
    let err = if h[3] != 0 { drain(h[3]) } else { Vec::new() };
    for x in &h[1..] {
        if *x != 0 {
            close(*x);
        }
    }
    let status = wait(h[0]);
    close(h[0]);
    (out, err, status)
}

/// Runs `probe <mode>` confined to `ws` with `flags` and logs what it wrote; whether it wrote
/// `<mode> ok` and exited 0, and with `SPAWN_STDERR`, wrote `<mode> err` to standard error.
fn run(mode: &[u8], flags: u64) -> bool {
    let mut h = [0u64; 4];
    if launch(&request(mode, b"/ws"), flags, &mut h) != 0 {
        return false;
    }
    let (out, err, status) = collect(&h);
    debug(&[b"probe ", mode, b": ", out.strip_suffix(b"\n").unwrap_or(&out)].concat());
    let want_err = match flags & SPAWN_STDERR {
        0 => Vec::new(),
        _ => [mode, b" err\n"].concat(),
    };
    out == [mode, b" ok\n"].concat() && err == want_err && status == 0
}

/// What lies outside `ws` is as the set-up left it.
fn untouched() -> bool {
    let mut list = [0u8; 64];
    let n = dir_list(b"other", &mut list);
    get(b"Key.TXT").as_deref() == Ok(KEY)
        && get(b"other/Key.TXT").as_deref() == Ok(KEY)
        && n >= 0
        && &list[..n as usize] == b"fKey.TXT\0"
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 2 {
        debug(b"ad16: needs <probe size> <probe crc>");
        return 1;
    }
    let mut ok = project_create(b"Pkg") == 0
        && install(b"probe", PROBE, a[0], a[1])
        && remove(b"Pkg/App.TXT") == 0
        && remove(b"Pkg") == 0;
    ok &= project_create(b"ws") == 0
        && project_create(b"ws/src") == 0
        && project_create(b"ws/src/lib") == 0
        && project_create(b"ws/none/lib") == E_NOENT
        && put(b"ws/src/lib/data", KEY)
        && project_create(b"other") == 0
        && put(b"ws/a.txt", b"alpha\n")
        && put(b"other/Key.TXT", KEY)
        && put(b"Key.TXT", KEY);
    debug(if ok { b"ad16 setup ok" } else { b"ad16 setup failed" });
    if !ok {
        return 1;
    }

    // `files_write` (40, I93) unconfined: a project is never replaced by a file, a missing
    // project refuses the whole call, and a valid set is written.
    let files_ok = files_write(&[(b"ws", b"x")]) == E_EXIST
        && files_write(&[(b"other/n1.txt", b"1"), (b"none/n.txt", b"2")]) == E_NOENT
        && get(b"other/n1.txt") == Err(E_NOENT)
        && files_write(&[(b"other/n1.txt", b"1"), (b"other/n2.txt", b"2")]) == 2
        && get(b"other/n2.txt").as_deref() == Ok(b"2")
        && remove(b"other/n1.txt") == 0
        && remove(b"other/n2.txt") == 0;
    verdict(b"ad16.files", files_ok);

    // Refused launches start nothing.
    let mut h = [0u64; 4];
    let mut flags_ok = true;
    for (flags, cwd) in [
        (LAUNCH_READ_ONLY, &b"/ws"[..]),
        (LAUNCH_CONFINE, b"/"),
        (LAUNCH_CONFINE, b"/ws/a.txt"),
        (LAUNCH_CONFINE, b"/.."),
        (LAUNCH_CONFINE, b"/ws/"),
        (LAUNCH_NET, b"/ws"),
        (32, b"/ws"),
        (1 << 63, b"/ws"),
        (LAUNCH_CONFINE | 32, b"/ws"),
        (LAUNCH_CONFINE | LAUNCH_CHECK, b"/ws"),
        (SPAWN_STDERR | LAUNCH_CHECK, b"/ws"),
    ] {
        flags_ok &= launch(&request(b"confine", cwd), flags, &mut h) == E_INVAL;
    }
    verdict(b"ad16.flags", flags_ok);

    verdict(b"ad16.confine", run(b"confine", LAUNCH_CONFINE) && untouched());
    verdict(b"ad16.inherit", run(b"inherit", LAUNCH_CONFINE | SPAWN_STDERR));
    verdict(
        b"ad16.readonly",
        run(b"readonly", LAUNCH_CONFINE | LAUNCH_READ_ONLY)
            && get(b"ws/src/lib/data").as_deref() == Ok(KEY)
            && remove(b"ws/src/lib/data") == 0
            && remove(b"ws/src/lib") == 0
            && remove(b"ws/src") == 0
            && get(b"ws/a.txt").as_deref() == Ok(b"alpha\n"),
    );

    // Cancel: the file the probe held open to write is dropped unwritten.
    let mut buf = [0u8; CHUNK];
    let mut cancel_ok = launch(&request(b"hold", b"/ws"), LAUNCH_CONFINE, &mut h) == 0;
    cancel_ok &= recv(h[2], &mut buf) == 8 && &buf[..8] == b"holding\n";
    cancel_ok &= cancel(h[0]) == 0 && wait(h[0]) == -200;
    for x in &h[..3] {
        close(*x);
    }
    cancel_ok &= get(b"ws/held.txt") == Err(E_NOENT);
    verdict(b"ad16.cancel", cancel_ok);

    // Output limit: read 64 KiB, let the probe fill its stream again, count, cancel.
    let mut flood_ok = launch(&request(b"flood", b"/ws"), LAUNCH_CONFINE, &mut h) == 0;
    let mut got = 0;
    while flood_ok && got < 64 << 10 {
        let n = recv(h[2], &mut buf);
        flood_ok &= n > 0;
        got += n.max(0);
    }
    for _ in 0..64 {
        yield_now();
    }
    debug(b"counts flood");
    flood_ok &= cancel(h[0]) == 0 && wait(h[0]) == -200;
    for x in &h[..3] {
        close(*x);
    }
    verdict(b"ad16.flood", flood_ok && untouched());

    // Quota: the confined probe fills `ws` until drive C refuses it; the reserve (I77) is still
    // free, so the supervisor writes a whole file after it.
    let big = alloc::vec![b's'; 64 << 10];
    let quota_ok = run(b"fill", LAUNCH_CONFINE)
        && untouched()
        && put(b"other/big.bin", &big)
        && remove(b"other/big.bin") == 0;
    verdict(b"ad16.quota", quota_ok);

    // Leave drive C as the set-up found it but for the installed probe.
    for prefix in ["b", "s"] {
        for n in 0.. {
            if remove(alloc::format!("ws/{prefix}{n}").as_bytes()) != 0 {
                break;
            }
        }
    }
    for f in [&b"ws/a.txt"[..], b"ws", b"other/Key.TXT", b"other", b"Key.TXT"] {
        remove(f);
    }
    debug(b"ad16 done");
    0
}
