//! AD7 services worker (#41), built on the SDK `tools/sdk/tos.rs`. Its first standard-input
//! message is the command. `run`: writes its arguments to standard output and a line to
//! standard error, reports an info diagnostic at its source line, writes `Svc.TXT` through the
//! file service in vectors of the SDK's allocator, reads it back, checks the refusals and the
//! bounds, writes `files ok` (or the first failed check) to standard output and exits 7.
//! `serve`: answers each further message `ping <n>` with `pong <n>` until its input ends, then
//! checks that `Crash.TXT` does not exist, writes `Other.TXT` and exits 0 (1 and 2 for those
//! checks). `fault` and `nodrive`: the failed-disk checks of `broken`, exit 0 when they pass.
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
    if got == want {
        Ok(())
    } else {
        Err((step, got))
    }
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

    for bad in [
        &b"../Svc.TXT"[..],
        b"C:Svc.TXT",
        b"/Svc.TXT",
        b"Svc.TXT.Z",
        b"",
        b".Svc",
        b"*",
    ] {
        expect(16, open(bad, OPEN_READ).err().unwrap_or(0), E_INVAL)?;
    }
    expect(
        17,
        open(b"Missing.TXT", OPEN_READ).err().unwrap_or(0),
        E_NOENT,
    )?;
    expect(18, open(b"Svc.TXT", 3).err().unwrap_or(0), E_INVAL)?;
    // A diagnostic record of version 2.
    let mut rec = [0u8; 22];
    (rec[0], rec[16], rec[18], rec[20], rec[21]) = (2, 1, 1, b'a', b'b');
    expect(19, sc(15, rec.as_ptr() as u64, 22, 0, 0), E_INVAL)?;
    bounds()
}

/// The bounds (#235): a name in the kernel half, the kernel's 16 open files, an empty file,
/// the files `test_ad7_services.py` put on drive C beforehand (`Big.TXT`, 70,000 bytes, and
/// `Zip.TXT`, marked compressed), and 64 diagnostics plus one error.
fn bounds() -> Result<(), (usize, i64)> {
    let mut h = 0u64;
    expect(
        20,
        sc(12, 0x1000, 7, OPEN_READ, &mut h as *mut u64 as u64),
        E_FAULT,
    )?;
    // No other process holds a file now, so all 16 are this one's.
    let mut held = [0u64; 16];
    for slot in &mut held {
        *slot = open(b"Svc.TXT", OPEN_READ).map_err(|e| (21, e))?;
    }
    expect(22, open(b"Svc.TXT", OPEN_READ).err().unwrap_or(0), E_LIMIT)?;
    expect(
        35,
        open(b"Empty.TXT", OPEN_WRITE).err().unwrap_or(0),
        E_LIMIT,
    )?;
    for h in held {
        expect(23, close(h), 0)?;
    }
    let w = open(b"Empty.TXT", OPEN_WRITE).map_err(|e| (24, e))?;
    expect(25, close(w), 0)?;
    let r = open(b"Empty.TXT", OPEN_READ).map_err(|e| (26, e))?;
    expect(27, read(r, &mut [0u8; 8]), 0)?;
    expect(28, close(r), 0)?;
    expect(29, open(b"Big.TXT", OPEN_READ).err().unwrap_or(0), E_LIMIT)?;
    // A compressed attribute under a name without `.Z` is ignored, as `klib::dsk` reads it.
    let z = open(b"Zip.TXT", OPEN_READ).map_err(|e| (30, e))?;
    let mut buf = [0u8; 8];
    // `file_read` checks only the bytes it copies (#235): a cap reaching past the end of user
    // space reads the 3 bytes of this file.
    expect(39, sc(13, z, buf.as_mut_ptr() as u64, u64::MAX / 2, 0), 3)?;
    expect(40, sc(13, z, buf.as_mut_ptr() as u64, u64::MAX / 2, 0), 0)?;
    expect(41, close(z), 0)?;
    let z = open(b"Zip.TXT", OPEN_READ).map_err(|e| (42, e))?;
    expect(36, read(z, &mut buf), 3)?;
    expect(37, i64::from(&buf[..3] == b"zip"), 1)?;
    expect(38, close(z), 0)?;
    // One report was made in `run`; 63 more reach the bound.
    for _ in 0..63 {
        expect(31, report(INFO, b"bound"), 0)?;
    }
    expect(32, report(INFO, b"over"), E_LIMIT)?;
    expect(33, report(ERROR, b"last error"), 0)?;
    expect(34, report(ERROR, b"over"), E_LIMIT)?;
    Ok(())
}

/// `nodrive` and `fault` (#235): with no drive C every open is `E_IO` (opening to write reads
/// the disk for AD8's project check); once a failed commit has made drive C read-only, every
/// write fails at its close with `E_IO` and the earlier `Svc.TXT` is still read whole. 0, or
/// the step that failed.
fn broken(drive: bool) -> u32 {
    for (step, name, data) in [
        (11, &b"Svc.TXT"[..], &b"changed"[..]),
        (13, b"New.TXT", b"new"),
    ] {
        let ok = match open(name, OPEN_WRITE) {
            Err(E_IO) => !drive,
            Ok(w) => drive && write(w, data) == data.len() as i64 && close(w) == E_IO,
            Err(_) => false,
        };
        if !ok {
            return step;
        }
    }
    match open(b"Svc.TXT", OPEN_READ) {
        Err(E_IO) if !drive => 0,
        Ok(r) if drive => {
            let mut got = Vec::new();
            let mut buf = [0u8; 1000];
            loop {
                let n = read(r, &mut buf);
                if n <= 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n as usize]);
            }
            close(r);
            if got == content() { 0 } else { 15 }
        }
        _ => 16,
    }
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
        5 if &buf[..5] == b"fault" => broken(true),
        7 if &buf[..7] == b"nodrive" => broken(false),
        _ => 3,
    }
}
