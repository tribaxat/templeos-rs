//! The tool `test_ad16_policy.py` installs as `probe` (AD16, #58, docs/AD16-Policy.md). Its
//! supervisor launches it confined to the project `ws`; its second argument picks what it does:
//! - `confine`: uses its own files, then tries every route out of `ws`, the network
//!   calls 35 and 44 included;
//! - `inherit`: writes `inherit err` to standard error, launches `probe child` without flags
//!   and the directory `/other`, which must stay confined to `ws`, then asks to confine a child
//!   to `other`;
//! - `child`: checks that it cannot reach `other` and can read `ws`;
//! - `readonly`: reads `ws/a.txt` and tries to change it;
//! - `hold`: opens `ws/held.txt` to write, writes it, says `holding` and spins until cancelled;
//! - `flood`: writes to standard output without end;
//! - `fill`: writes files into `ws` until drive C refuses one (`E_IO`, the reserve of I77).
//!
//! The checking modes write `<mode> ok` to standard output and exit 0, or `<mode> bad <n>`
//! with the number of the first failed check and exit 1.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../session.rs"]
#[allow(dead_code)]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use session::put;
use tos::*;


/// The results of the checks in order: the first false one is reported.
struct Checks(Vec<bool>);

impl Checks {
    fn eq(&mut self, got: i64, want: i64) {
        self.0.push(got == want);
    }

    fn report(&self, mode: &[u8]) -> u32 {
        let mode = core::str::from_utf8(mode).unwrap_or("?");
        match self.0.iter().position(|ok| !ok) {
            None => {
                stdout(format!("{mode} ok\n").as_bytes());
                0
            }
            Some(n) => {
                stdout(format!("{mode} bad {n}\n").as_bytes());
                1
            }
        }
    }
}

fn open_code(name: &[u8], mode: u64) -> i64 {
    match open(name, mode) {
        Ok(h) => {
            close(h);
            0
        }
        Err(e) => e,
    }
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

/// Standard output of a launched child until it ends, and its status.
fn collect(h: &[u64; 4]) -> (Vec<u8>, i64) {
    let mut out = Vec::new();
    let mut buf = [0u8; CHUNK];
    loop {
        let n = recv(h[2], &mut buf);
        if n < 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    close(h[1]);
    close(h[2]);
    let status = wait(h[0]);
    close(h[0]);
    (out, status)
}

fn confine(c: &mut Checks) {
    let mut list = [0u8; 256];
    // Its own project.
    c.eq(put(b"ws/b.txt", b"beta\n") as i64, 1);
    c.0.push(get(b"ws/a.txt").as_deref() == Ok(b"alpha\n"));
    let n = dir_list(b"ws", &mut list);
    c.0.push(n > 0 && list[..n as usize].windows(6).any(|w| w == b"fa.txt"));
    c.eq(rename(b"ws/b.txt", b"ws/c.txt"), 0);
    c.eq(remove(b"ws/c.txt"), 0);
    // Out of it: the spelling first, then the workspace, whether the target exists or not.
    for name in [&b"../Key.TXT"[..], b"ws/../other/Key.TXT", b"ws/a/../b", b"ws//x", b"ws/..", b"ws/"] {
        c.eq(open_code(name, OPEN_READ), E_INVAL);
        c.eq(remove(name), E_INVAL);
    }
    c.eq(open_code(b"other/none.txt", OPEN_READ), E_RIGHTS);
    c.eq(open_code(b"none/none.txt", OPEN_READ), E_RIGHTS);
    for name in [&b"other/Key.TXT"[..], b"Key.TXT", b"ws", b"other"] {
        c.eq(open_code(name, OPEN_READ), E_RIGHTS);
        c.eq(open_code(name, OPEN_WRITE), E_RIGHTS);
        c.eq(remove(name), E_RIGHTS);
    }
    c.eq(open_code(b"other/new.txt", OPEN_WRITE), E_RIGHTS);
    c.eq(dir_list(b"", &mut list), E_RIGHTS);
    c.eq(dir_list(b"other", &mut list), E_RIGHTS);
    c.eq(dir_list(b"ws2/src/lib", &mut list), E_RIGHTS);
    c.eq(dir_list(b"ws/src/..", &mut list), E_INVAL);
    c.eq(dir_list(b"ws/src/lib", &mut list), 6);
    c.eq(project_create(b"ws/src/private"), E_RIGHTS);
    c.eq(remove(b"ws/src/lib"), E_EXIST);
    c.eq(open_code(b"ws/src/missing/f", OPEN_WRITE), E_NOENT);
    c.eq(open_code(b"ws/src/lib", OPEN_WRITE), E_EXIST);
    c.eq(files_write(&[(b"ws/src/lib/x", b"x"), (b"other/src/x", b"x")]), E_RIGHTS);
    c.eq(open_code(b"ws/src/lib/x", OPEN_READ), E_NOENT);
    c.eq(files_write(&[(b"ws/src/lib/x", b"x"), (b"ws/src/y", b"y")]), 2);
    c.eq(rename(b"ws/src/lib/x", b"ws2/src/x"), E_RIGHTS);
    c.eq(rename(b"ws/src/lib/x", b"ws/src/y"), 0);
    c.0.push(get(b"ws/src/y").as_deref() == Ok(b"x"));
    c.eq(remove(b"ws/src/y"), 0);
    c.eq(rename(b"ws/src/lib", b"ws/src/code"), 0);
    c.eq(rename(b"ws/src/code", b"ws/src/lib"), 0);
    c.eq(rename(b"ws/a.txt", b"other/a.txt"), E_RIGHTS);
    c.eq(rename(b"other/Key.TXT", b"ws/k.txt"), E_RIGHTS);
    c.eq(rename(b"Key.TXT", b"ws/k.txt"), E_RIGHTS);
    c.eq(rename(b"ws", b"ws2"), E_RIGHTS);
    // `files_write` (40, I93): its own files are written together; one path out of `ws`
    // refuses the whole call before anything is written.
    c.eq(files_write(&[(b"ws/m1.txt", b"1"), (b"ws/m2.txt", b"2")]), 2);
    c.0.push(get(b"ws/m2.txt").as_deref() == Ok(b"2"));
    c.eq(files_write(&[(b"ws/m3.txt", b"3"), (b"other/m.txt", b"x")]), E_RIGHTS);
    c.eq(open_code(b"ws/m3.txt", OPEN_READ), E_NOENT);
    c.eq(files_write(&[(b"ws/m3.txt", b"3"), (b"Key.TXT", b"x")]), E_RIGHTS);
    c.eq(files_write(&[(b"ws", b"x")]), E_RIGHTS);
    c.eq(remove(b"ws/m1.txt"), 0);
    c.eq(remove(b"ws/m2.txt"), 0);
    // Projects, checkpoints and installation.
    c.eq(project_create(b"evil"), E_RIGHTS);
    c.eq(checkpoint(b"ws"), E_RIGHTS);
    c.eq(restore(b"ws", 1), E_RIGHTS);
    c.eq(app_install(b"ws", 1), E_RIGHTS);
    c.eq(app_remove(b"probe"), E_RIGHTS);
    // The network without LAUNCH_NET (AD13): refused before the build's network is asked.
    c.eq(dns_resolve(b"good.test").err().unwrap_or(0), E_RIGHTS);
    c.eq(tcp_connect([10, 0, 2, 2], 80).err().unwrap_or(0), E_RIGHTS);
    let mut h = [0u64; 4];
    c.eq(app_spawn(b"probe", 0, &mut h), E_RIGHTS);
    c.eq(spawn(1, 0, &mut h), E_RIGHTS);
    // X2: no confined process raises a bound, its own or a child's.
    c.eq(spawn_grant(1, 0, &mut h, 64), E_RIGHTS);
    // AD19: staging and activation, refused before anything is read.
    let mut st = [0u8; STATUS_LEN];
    c.eq(update_stage(STAGE_BEGIN, &[0; 8]), E_RIGHTS);
    c.eq(update_stage(STAGE_ABORT, &[]), E_RIGHTS);
    for op in [SLOT_STATUS, SLOT_ACTIVATE, SLOT_CONFIRM] {
        c.eq(boot_slot(op, 1, &mut st), E_RIGHTS);
    }
}

fn inherit(c: &mut Checks) {
    let mut h = [0u64; 4];
    c.eq(launch(&request(b"child", b"/other"), 0, &mut h), 0);
    let (out, status) = collect(&h);
    c.0.push(out == b"child ok\n" && status == 0);
    c.eq(
        launch(&request(b"child", b"/other"), LAUNCH_CONFINE, &mut h),
        E_RIGHTS,
    );
    c.eq(launch(&request(b"child", b"/"), LAUNCH_CONFINE, &mut h), E_INVAL);
    // Asking for its own project again, read-only: allowed, and narrower.
    c.eq(
        launch(&request(b"readonly", b"/ws"), LAUNCH_CONFINE | LAUNCH_READ_ONLY, &mut h),
        0,
    );
    let (out, status) = collect(&h);
    c.0.push(out == b"readonly ok\n" && status == 0);
}

fn child(c: &mut Checks) {
    let mut list = [0u8; 256];
    c.eq(open_code(b"other/Key.TXT", OPEN_READ), E_RIGHTS);
    c.eq(dir_list(b"other", &mut list), E_RIGHTS);
    c.0.push(get(b"ws/a.txt").as_deref() == Ok(b"alpha\n"));
}

fn readonly(c: &mut Checks) {
    c.0.push(get(b"ws/src/lib/data").is_ok());
    c.eq(open_code(b"ws/src/lib/data", OPEN_WRITE), E_RIGHTS);
    c.eq(remove(b"ws/src/lib/data"), E_RIGHTS);
    c.eq(rename(b"ws/src/lib", b"ws/src/new"), E_RIGHTS);
    c.eq(files_write(&[(b"ws/src/lib/data", b"x")]), E_RIGHTS);
    c.0.push(get(b"ws/a.txt").as_deref() == Ok(b"alpha\n"));
    c.eq(open_code(b"ws/a.txt", OPEN_WRITE), E_RIGHTS);
    c.eq(open_code(b"ws/new.txt", OPEN_WRITE), E_RIGHTS);
    c.eq(remove(b"ws/a.txt"), E_RIGHTS);
    c.eq(rename(b"ws/a.txt", b"ws/z.txt"), E_RIGHTS);
    c.eq(files_write(&[(b"ws/a.txt", b"x")]), E_RIGHTS);
    c.0.push(get(b"ws/a.txt").as_deref() == Ok(b"alpha\n"));
    c.eq(open_code(b"other/Key.TXT", OPEN_READ), E_RIGHTS);
}

/// Writes the files `ws/<prefix><n>` of `size` bytes from 0 until a close fails, which must be
/// `E_IO` and leave no file; returns how many were written.
fn fill(c: &mut Checks, prefix: &str, size: usize) -> u32 {
    let data = alloc::vec![b'q'; size];
    for n in 0.. {
        let name = format!("ws/{prefix}{n}");
        let Ok(h) = open(name.as_bytes(), OPEN_WRITE) else {
            c.0.push(false);
            return n;
        };
        c.eq(write(h, &data), size as i64);
        let r = close(h);
        if r != 0 {
            c.eq(r, E_IO);
            c.eq(open_code(name.as_bytes(), OPEN_READ), E_NOENT);
            return n;
        }
    }
    unreachable!()
}

fn main() -> u32 {
    let mode = args().nth(1).unwrap_or_default();
    let mut c = Checks(Vec::new());
    match mode {
        b"confine" => confine(&mut c),
        b"inherit" => {
            stderr(b"inherit err\n");
            inherit(&mut c)
        }
        b"child" => child(&mut c),
        b"readonly" => readonly(&mut c),
        b"fill" => {
            // Whole 64 KiB files, then one-block ones into what is left above the reserve.
            let big = fill(&mut c, "b", 64 << 10);
            let small = fill(&mut c, "s", 512);
            c.0.push(big > 0);
            debug(format!("ad16 fill {big} {small}").as_bytes());
        }
        b"hold" => {
            let Ok(h) = open(b"ws/held.txt", OPEN_WRITE) else {
                return 1;
            };
            write(h, b"never written\n");
            stdout(b"holding\n");
            loop {
                yield_now();
            }
        }
        b"flood" => {
            let chunk = [b'x'; CHUNK];
            while stdout(&chunk) >= 0 {}
            return 0;
        }
        _ => return 2,
    }
    c.report(mode)
}
