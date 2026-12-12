//! The AD9 session (#44), image 0 of `test_ad9_shell.py`'s `/Modern/Run.TXT`, with the
//! arguments `<tool size> <tool crc> <big size> <big crc>` of images 2 (`tool.rs`) and 3
//! (`big.rs`). It installs the tool under each of its command names and `big`, makes the
//! project `w` with `a.txt` and `b.txt`, starts the shell (image 1, `tools/apps/shell.rs`)
//! with standard error, and types `SCRIPT` into it a line per prompt, cancelling `spin` once
//! it has written its line, through `tools/fixtures/session.rs`, which logs the session.
//! Ends with `shell exit <status>`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../session.rs"]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use session::Then::{self, *};
use session::{install, put};
use tos::*;

const SHELL: u64 = 1;
const TOOL: u64 = 2;
const BIG: u64 = 3;
const COMMANDS: [&[u8]; 10] = [
    b"args", b"warn", b"env", b"cat", b"status", b"spin", b"fault", b"launch", b"flood", b"count",
];

const SCRIPT: &[(&[u8], Then)] = &[
    (b"args a 'b c' \"d  e\" f\\ g h''", Nothing),
    (b"args $?", Nothing),
    (b"args $NOPE", Nothing),
    (b"args $?", Nothing),
    (b"X=1 Y=$X", Nothing),
    (b"args $X$Y ${X}z \"$Y\"", Nothing),
    (b"Z=9 env", Nothing),
    (b"unset X", Nothing),
    (b"args $X", Nothing),
    (b"cd w", Nothing),
    (b"env", Nothing),
    (b"args *.txt", Nothing),
    (b"args ?.txt '*.txt' \\*.txt", Nothing),
    (b"args *.md", Nothing),
    (b"args $?", Nothing),
    (b"args ../*/ /w/b*", Nothing),
    (b"args [x]", Nothing),
    (b"cat <a.txt", Nothing),
    (b"args one two >out.txt", Nothing),
    (b"args three >>out.txt", Nothing),
    (b"cat <out.txt", Nothing),
    (b"x:y >out.txt", Nothing),
    (b"cat <out.txt", Nothing),
    (b"warn oops 2>err.txt", Nothing),
    (b"cat <err.txt", Nothing),
    (b"warn both >o2.txt 2>&1", Nothing),
    (b"cat <o2.txt", Nothing),
    (b"warn early 2>&1 >o3.txt", Nothing),
    (b"cat <o3.txt", Nothing),
    (b"cat <missing.txt", Nothing),
    (b"args $?", Nothing),
    (b"args a b | cat | cat", Nothing),
    (b"warn x 2>&1 | cat", Nothing),
    (b"status 7", Nothing),
    (b"args $?", Nothing),
    (b"status 300", Nothing),
    (b"args $?", Nothing),
    (b"fault", Nothing),
    (b"args $?", Nothing),
    (b"args x | nosuch", Nothing),
    (b"args $?", Nothing),
    (b"big", Nothing),
    (b"args $?", Nothing),
    (b"cd /w | args", Nothing),
    (b"launch spin", Nothing),
    (b"cat", Type(b"typed\n")),
    (b"spin", Cancel(b"", b"spinning")),
    (b"args $?", Nothing),
    // #45: the 1 MiB pipe buffer holds exactly 1 MiB; one byte more, or a stage that never
    // stops, ends the line with 132 before the next stage starts.
    (b"flood 1048576 | count", Nothing),
    (b"flood 1048577 | count", Nothing),
    (b"args $?", Nothing),
    (b"flood | count | args", Nothing),
    (b"args $?", Nothing),
    (b"args x | spin | args", Cancel(b"", b"spinning")),
    (b"args $?", Nothing),
    (b"cd /nope", Nothing),
    (b"args $?", Nothing),
    (b">f", Nothing),
    (b"args a ; b", Nothing),
    (b"", Nothing),
    (b"args $?", Nothing),
];

/// User memory nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;

/// An `app_launch` request for `name` alone, in `/`.
fn req(name: &[u8]) -> Vec<u8> {
    [&1u32.to_le_bytes()[..], name, b"\0/\0"].concat()
}

/// The refusals of calls 22 to 24, logged as `ad9 calls ok` or the first that differs. No
/// call gives a process handle without the wait right, so that case of `handle_wait` has no
/// test.
fn calls() {
    let mut out = [0u64; 4];
    let o = out.as_mut_ptr() as u64;
    let mut buf = [0u8; 64];
    let r = req(b"args");
    let file = open(b"w/a.txt", OPEN_READ).unwrap_or(0);
    let got = [
        sc(22, UNMAPPED, 8, o, 0),
        launch(&req(b"../x"), 0, &mut out),
        launch(&req(b"a/b"), 0, &mut out),
        launch(&req(b"nope"), 0, &mut out),
        launch(&r, 3, &mut out),
        sc(22, r.as_ptr() as u64, r.len() as u64, UNMAPPED, 0),
        launch(&[0, 0, 0, 0, b'/', 0], 0, &mut out),
        dir_list(b"", &mut buf[..1]),
        dir_list(b"nope", &mut buf),
        dir_list(b".x", &mut buf),
        sc(23, 0, 0, UNMAPPED, 4096),
        sc(24, o, 0, 0, 0),
        sc(24, o, 9, 0, 0),
        sc(24, UNMAPPED, 1, 0, 0),
        wait_any(&[12345]),
        wait_any(&[file]),
        launch(&r, LAUNCH_CHECK, &mut out),
    ];
    close(file);
    let want = [
        E_FAULT,
        E_NOENT,
        E_NOENT,
        E_NOENT,
        E_INVAL,
        E_FAULT,
        E_INVAL,
        E_LIMIT,
        E_NOENT,
        E_INVAL,
        E_FAULT,
        E_INVAL,
        E_INVAL,
        E_FAULT,
        E_BADHANDLE,
        E_BADHANDLE,
        0,
    ];
    match (0..want.len()).find(|&i| got[i] != want[i]) {
        None => debug(b"ad9 calls ok"),
        Some(i) => debug(format!("ad9 calls bad {i}: {} not {}", got[i], want[i]).as_bytes()),
    };
}

/// Lose the output reader while a command runs with another line queued.
/// The failed completion must leave the cancelled command's status intact.
fn lost_reader() -> bool {
    let mut h = [0; 4];
    if spawn(SHELL, SPAWN_STDERR, &mut h) != 0 {
        return false;
    }
    let [proc, input, output, err] = h;
    let mut buf = [0; CHUNK];
    let ready = send(input, b"spin <w/a.txt") == 0
        && recv(err, &mut buf) == 9
        && &buf[..9] == b"spinning\n";
    close(output);
    let sent = ready && send(input, b"status 7") == 0 && send(input, &[3]) == 0;
    close(input);
    if !sent {
        cancel(proc);
    }
    let code = wait(proc);
    close(proc);
    close(err);
    sent && code == 130
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 4 {
        debug(b"ad9: needs <tool size> <tool crc> <big size> <big crc>");
        return 1;
    }
    let mut ok = project_create(b"Pkg") == 0;
    for name in COMMANDS {
        ok &= install(name, TOOL, a[0], a[1]);
    }
    ok &= install(b"big", BIG, a[2], a[3]);
    ok &= project_create(b"w") == 0 && put(b"w/a.txt", b"alpha\n") && put(b"w/b.txt", b"beta\n");
    debug(if ok {
        b"ad9 setup ok"
    } else {
        b"ad9 setup failed"
    });
    calls();
    if !lost_reader() {
        debug(b"ad9 lost reader failed");
        return 1;
    }
    debug(b"ad9 lost reader ok");
    let mut h = [0u64; 4];
    if !ok || spawn(SHELL, SPAWN_STDERR, &mut h) != 0 {
        return 1;
    }
    // The startup boundary must survive a short receive and a wrong handle.
    if recv(h[2], &mut [0; 8]) != E_LIMIT || recv(h[0], &mut [0; 9]) != E_BADHANDLE {
        debug(b"ad9 boundary refusal failed");
        return 1;
    }
    session::run(h, SCRIPT);
    0
}
