//! The GUI26 supervisor (#377, docs/AD6-Process-Contract.md), image 0 of
//! `test_gui26_procs.py`'s `/Modern/Run.TXT`, with the arguments `<probe size> <probe crc>` of
//! image 1. Images 2, 3 and 4 are the same probe (`probe.rs`) as the culprit `bad`, the spinner
//! `spin` and the window `view`. It installs the probe as `probe`, makes the project `ws`, and
//! reports each row as `test gui26.<row> pass|fail`:
//! - `list`: its own record and the spinner's, and the bounds of the buffer;
//! - `totals`: the totals agree with the list and drive C;
//! - `confine`: the probe launched confined to `ws` and granted the end right sees only itself
//!   (AD16), cannot end a process, and its record shows no `MAY_END`;
//! - `malformed`: the culprit's bad arguments are refused, and it ends with a page fault;
//! - `end`: the culprit cannot end the spinner until granted the right, then does;
//! - `force`: the probe launched as `tree`, which launches `mid`, which launches the spinning
//!   `leaf`, is cancelled by the host's two close requests to its window (GUI4), and no probe
//!   is left running: the grandchild that ran last ends too;
//! - `view`: the view drew the list and the totals in its window.
//!
//! The kernel's counts before the rows and after them must be equal, its free frames counted
//! with this process's own, whose heap keeps page tables. Then it starts the view,
//! hashes the screen around each host dump and waits for the view, which never ends.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../session.rs"]
#[allow(dead_code)]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use procs::{Entry, HEAD, LIST_BYTES, RECORD, TOTALS, Totals};
use session::install;
use tos::*;

const PROBE: u64 = 1;
const BAD: u64 = 2;
const SPIN: u64 = 3;
const VIEW: u64 = 4;
/// The culprit's results before the grant, and after it, in its order (`probe.rs`, `bad`).
const BEFORE: [i64; 14] = [
    E_FAULT, E_FAULT, E_FAULT, E_LIMIT, E_LIMIT, E_FAULT, 1, E_FAULT, E_LIMIT, E_FAULT, E_FAULT,
    E_RIGHTS, E_RIGHTS, E_RIGHTS,
];
const AFTER: [i64; 8] = [E_RIGHTS, E_INVAL, E_NOENT, E_NOENT, E_NOENT, E_NOENT, 0, 0];

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test gui26.", name, v].concat());
}

/// The whole list and the number of processes visible.
fn list() -> Option<(Vec<Entry>, u32)> {
    let mut buf = [0u8; LIST_BYTES];
    let n = process_list(&mut buf);
    procs::parse_list(&buf).filter(|l| n == l.0.len() as i64)
}

/// The culprit's next message holds exactly the `i64` results `want`.
fn results(h: u64, want: &[i64]) -> bool {
    let mut m = [0u8; CHUNK];
    let n = recv(h, &mut m);
    if n != 8 * want.len() as i64 {
        return false;
    }
    for (i, w) in want.iter().enumerate() {
        let got = m[8 * i..8 * i + 8].try_into().map_or(0, i64::from_le_bytes);
        if got != *w {
            debug(alloc::format!("result {i}: {got}, expected {w}").as_bytes());
            return false;
        }
    }
    true
}

/// The culprit's record carries `MAY_END`; the spinner, the other `G26Probe`, has no flag.
fn granted() -> bool {
    list().is_some_and(|l| {
        l.0.iter()
            .any(|e| e.name() == b"G26Probe" && e.flags == procs::MAY_END)
    })
}

/// Logs `sup frames <tag> <n>`, this process's frames from its own record, then the kernel's
/// `counts <tag>`; nothing is allocated in between, so both see the same frames.
fn counts(me: u32, tag: &[u8]) {
    let mut buf = [0u8; LIST_BYTES];
    let n = process_list(&mut buf).max(0) as usize;
    let frames = (0..n)
        .map(|i| Entry::parse(&buf[HEAD + i * RECORD..]))
        .find(|e| e.pid == me)
        .map_or(0, |e| e.frames);
    // Formatted by hand: `format!` would allocate, and with it change the frames counted.
    let mut line = [0u8; 48];
    let mut len = 0;
    for part in [b"sup frames " as &[u8], tag, b" "] {
        line[len..len + part.len()].copy_from_slice(part);
        len += part.len();
    }
    let digits = 1 + (1..20).take_while(|&d| frames >= 10u64.pow(d)).count();
    for d in 0..digits {
        line[len + digits - 1 - d] = b'0' + (frames / 10u64.pow(d as u32) % 10) as u8;
    }
    debug(&line[..len + digits]);
    let mut c = [0u8; 16];
    c[..7].copy_from_slice(b"counts ");
    c[7..7 + tag.len()].copy_from_slice(tag);
    debug(&c[..7 + tag.len()]);
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 2 {
        debug(b"gui26: needs <probe size> <probe crc>");
        return 1;
    }
    let ok = project_create(b"Pkg") == 0
        && install(b"probe", PROBE, a[0], a[1])
        && remove(b"Pkg/App.TXT") == 0
        && remove(b"Pkg") == 0
        && project_create(b"ws") == 0;
    debug(if ok { b"gui26 setup ok" } else { b"gui26 setup failed" });
    if !ok {
        return 1;
    }
    let me = block().pid;
    counts(me, b"before");

    // The list: this process and the spinner, which has run.
    let mut s = [0u64; 4];
    let mut ok = spawn(SPIN, 0, &mut s) == 0;
    for _ in 0..8 {
        yield_now();
    }
    let l = list();
    let find = |pid: Option<u32>, name: &[u8]| {
        l.as_ref()?
            .0
            .iter()
            .find(|e| pid.is_none_or(|p| e.pid == p) && e.name() == name)
            .copied()
    };
    let (mine, spin) = (find(Some(me), b"G26Sup"), find(None, b"G26Probe"));
    let spin_pid = spin.map_or(0, |e| e.pid);
    ok &= mine.is_some_and(|e| {
        e.parent == 0
            && e.state == procs::RUNNABLE
            && e.flags == procs::MAY_END
            && e.frames > 0
            && e.handles == 3
            && e.windows == 0
    });
    ok &= spin.is_some_and(|e| {
        e.parent == me && e.handles == 2 && e.windows == 0 && e.frames > 0 && e.cpu_ms > 0
    });
    let total = l.as_ref().map_or(0, |l| l.1);
    ok &= l.as_ref().is_some_and(|l| l.0.len() as u32 == total && total >= 2);
    let mut buf = [0u8; LIST_BYTES];
    ok &= process_list(&mut buf[..HEAD]) == 0
        && procs::parse_list(&buf[..HEAD]).is_some_and(|l| l.1 == total)
        && process_list(&mut buf[..HEAD - 1]) == E_LIMIT
        && process_list(&mut buf[..HEAD + RECORD + 7]) == 1;
    verdict(b"list", ok);

    // The totals.
    let mut tb = [0u8; 128];
    let t = (system_totals(&mut tb) == TOTALS as i64)
        .then(|| Totals::parse(&tb))
        .flatten();
    let ok = t.is_some_and(|t| {
        t.uptime_ms > 0
            && t.busy_ms > 0
            && t.busy_ms <= t.uptime_ms
            && t.free_frames > 0
            && t.flags == procs::DRIVE_C
            && t.drive_free > 0
            && t.drive_size > t.drive_free
            && t.drive_size % 512 == 0
            && (t.net_rx, t.net_tx) == (0, 0)
            && t.procs == total
    }) && system_totals(&mut tb[..TOTALS - 1]) == E_LIMIT;
    if let Some(t) = t {
        debug(alloc::format!("totals {t:?}").as_bytes());
    }
    verdict(b"totals", ok);

    // Confined: the probe sees only itself.
    let req = [&2u32.to_le_bytes()[..], b"probe\0confined\0/ws\0"].concat();
    let mut h = [0u64; 4];
    // It holds the end right, which a confined process never uses and its record does not show.
    // The probe waits for the message, so it is sent even when the grant fails.
    let mut ok = launch(&req, LAUNCH_CONFINE, &mut h) == 0;
    ok &= process_grant(h[0], procs::GRANT_END) == 0;
    ok &= send(h[1], b"granted") == 0;
    let mut m = [0u8; CHUNK];
    let n = recv(h[2], &mut m);
    ok &= n > 0 && &m[..n as usize] == b"confined ok";
    if n > 0 && !ok {
        debug(&m[..n as usize]);
    }
    ok &= list().is_some_and(|l| {
        l.0.iter()
            .any(|e| e.name() == b"probe" && e.flags == procs::CONFINED)
    });
    ok &= wait(h[0]) == 0;
    for x in &h[..3] {
        close(*x);
    }
    verdict(b"confine", ok);

    // The culprit: refusals, then the end of the spinner once granted.
    let mut c = [0u64; 4];
    let mut bad = spawn(BAD, 0, &mut c) == 0
        && send(c[1], alloc::format!("{spin_pid}").as_bytes()) == 0
        && results(c[2], &BEFORE);
    let mut end = process_grant(0x1234, procs::GRANT_END) == E_BADHANDLE
        && process_grant(c[1], procs::GRANT_END) == E_BADHANDLE
        && process_grant(c[0], 2) == E_INVAL
        && process_grant(c[0], procs::GRANT_END) == 0
        && granted();
    end &= send(c[1], b"granted") == 0;
    bad &= results(c[2], &AFTER);
    end &= wait(s[0]) == -200; // cancelled
    bad &= wait(c[0]) == -114;
    end &= process_grant(c[0], procs::GRANT_END) == E_INVAL
        && process_end(me.into()) == E_INVAL
        && process_end(spin_pid.into()) == 0;
    for x in s[..3].iter().chain(&c[..3]) {
        close(*x);
    }
    counts(me, b"after");
    verdict(b"malformed", bad);
    verdict(b"end", end);

    // GUI4: the host closes tree's window twice with Alt+F4; the force close ends tree, mid and
    // the spinning grandchild leaf, which ran last.
    let req = [&2u32.to_le_bytes()[..], b"probe\0tree\0/\0"].concat();
    let mut t = [0u64; 4];
    let mut force = launch(&req, 0, &mut t) == 0 && recv(t[2], &mut m) == 5 && &m[..5] == b"ready";
    debug(b"force");
    force &= wait(t[0]) == -200;
    force &= list().is_some_and(|l| !l.0.iter().any(|e| e.name() == b"probe" && e.state != 2));
    for x in &t[..3] {
        close(*x);
    }
    verdict(b"force", force);

    // The view, for the screen dump.
    let mut v = [0u64; 4];
    let n = if spawn(VIEW, 0, &mut v) == 0 {
        recv(v[2], &mut m)
    } else {
        -1
    };
    verdict(b"view", n == 5 && &m[..5] == b"drawn");
    debug(b"screen");
    // A dump can straddle a panel redraw. The hash after a also starts b's interval.
    for key in b"ab" {
        debug(&[b"gui26 dump ", &[*key][..]].concat());
        if recv(v[2], &mut m) != 1 || m[0] != *key {
            return 1;
        }
        debug(&[b"gui26 ack ", &[*key][..]].concat());
        debug(b"screen");
    }
    wait(v[0]); // never returns: the view stays until the host ends the run
    0
}
