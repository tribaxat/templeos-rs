//! AD7 services worker (#41), built on the SDK `tools/sdk/tos.rs`. Its first standard-input
//! message is the command. `run`: writes its arguments to standard output and a line to
//! standard error, reports an info diagnostic at its source line, writes `Svc.TXT` through the
//! file service in vectors of the SDK's allocator, reads it back, checks the refusals, writes
//! `files ok` (or the first failed check) to standard output and exits 7. `serve`: answers each
//! further message `ping <n>` with `pong <n>` until its input ends, then checks that
//! `Crash.TXT` does not exist, writes `Other.TXT` and exits 0 (1 and 2 for those checks).
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use tos::*;

/// The content of `Svc.TXT`: 5,000 bytes, so the write takes two calls and the read several.
fn content() -> Vec<u8> {
    (0..5000).map(|i| b"AD7 services "[i % 13]).collect()
}

/// `Err((step, got))` unless `got == want`.
fn expect(step: usize, got: i64, want: i64) -> Result<(), (usize, i64)> {
    if got == want { Ok(()) } else { Err((step, got)) }
}

/// The file checks in order; the first that fails and the value it got.
fn files() -> Result<(), (usize, i64)> {
    let want = content();
    let w = open(b"Svc.TXT", OPEN_WRITE).map_err(|e| (1, e))?;
    expect(2, write(w, &want[..3000]), 3000)?;
    expect(3, write(w, &want[3000..]), 2000)?;
    expect(4, read(w, &mut [0u8; 8]), E_RIGHTS)?;
    let big = Vec::from([0u8; 1]).repeat(FILE_MAX);
    expect(5, write(w, &big), E_LIMIT)?;
    expect(6, send(w, b"x"), E_BADHANDLE)?;
    expect(7, close(w), 0)?;
    expect(8, close(w), E_BADHANDLE)?;

    let r = open(b"Svc.TXT", OPEN_READ).map_err(|e| (9, e))?;
    expect(10, write(r, b"x"), E_RIGHTS)?;
    // A buffer in the kernel half: refused, and the position stays.
    expect(11, sc(13, r, 0x1000, 16, 0), E_FAULT)?;
    let mut got = Vec::new();
    let mut buf = [0u8; 1000];
    loop {
        let n = read(r, &mut buf);
        if !(0..=1000).contains(&n) {
            return Err((12, n));
        }
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n as usize]);
    }
    expect(13, i64::from(got == want), 1)?;
    expect(14, read(r, &mut buf), 0)?;
    expect(15, close(r), 0)?;

    for bad in [&b"../Svc.TXT"[..], b"C:Svc.TXT", b"/Svc.TXT", b"Svc.TXT.Z", b"", b".Svc", b"*"] {
        expect(16, open(bad, OPEN_READ).err().unwrap_or(0), E_INVAL)?;
    }
    expect(17, open(b"Missing.TXT", OPEN_READ).err().unwrap_or(0), E_NOENT)?;
    expect(18, open(b"Svc.TXT", 3).err().unwrap_or(0), E_INVAL)?;
    // A diagnostic record of version 2.
    let mut rec = [0u8; 22];
    (rec[0], rec[16], rec[18], rec[20], rec[21]) = (2, 1, 1, b'a', b'b');
    expect(19, sc(15, rec.as_ptr() as u64, 22, 0, 0), E_INVAL)?;
    Ok(())
}

fn run() -> u32 {
    let mut line = Vec::from(&b"args"[..]);
    for a in args() {
        line.push(b' ');
        line.extend_from_slice(a);
    }
    line.push(b'\n');
    stdout(&line);
    stderr(b"warning on stderr\n");
    report(INFO, b"worker report"); // LINE-OF-REPORT: test_ad7_services.py expects this line
    let r = match files() {
        Ok(()) => stdout(b"files ok\n"),
        Err((step, got)) => stdout(alloc::format!("files bad {step} {got}\n").as_bytes()),
    };
    if r == 0 { 7 } else { 1 }
}

fn serve() -> u32 {
    let mut buf = [0u8; CHUNK];
    loop {
        let n = stdin(&mut buf);
        if n < 0 {
            break;
        }
        let mut m = Vec::from(&b"pong"[..]);
        m.extend_from_slice(buf[..n as usize].strip_prefix(b"ping").unwrap_or(b"?"));
        stdout(&m);
    }
    if open(b"Crash.TXT", OPEN_READ) != Err(E_NOENT) {
        return 1;
    }
    let Ok(h) = open(b"Other.TXT", OPEN_WRITE) else {
        return 2;
    };
    if write(h, b"the peer of a crash\n") != 20 || close(h) != 0 {
        return 2;
    }
    0
}

fn main() -> u32 {
    let mut buf = [0u8; CHUNK];
    match stdin(&mut buf) {
        3 if &buf[..3] == b"run" => run(),
        5 if &buf[..5] == b"serve" => serve(),
        _ => 3,
    }
}
