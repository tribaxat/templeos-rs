//! AD8 workspace and installation supervisor (#43), image 0 of `test_ad8_install.py`'s
//! `/Modern/Run.TXT`, with the arguments `<phase> <size> <crc> <junk size> <junk crc>`: the
//! size and CRC-32 of image 1 (`hello.rs`) and of image 2, a file that is no ELF image. Each
//! boot of the test runs one phase on the same disk and reports `test <name> pass|fail`:
//! - `setup`: `ad8.project`, `ad8.checkpoint`, `ad8.manifest` and `ad8.install`;
//! - `reboot`: `ad8.survive`, then the project's manifest is raised to version 2;
//! - `update`: installs version 2 as the boot's first write; the test cuts it in the journal;
//! - `committed`: `ad8.recover` after a cut past the commit point (version 2 is installed),
//!   then the manifest is raised to version 3;
//! - `discarded`: `ad8.recover` after a cut before it (version 2 is still installed), then
//!   `ad8.remove`.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const HELLO: u64 = 1;
const JUNK: u64 = 2;

/// The concatenation of `parts`, at most 256 bytes.
struct Buf {
    b: [u8; 256],
    n: usize,
}

fn cat(parts: &[&[u8]]) -> Buf {
    let mut out = Buf { b: [0; 256], n: 0 };
    for p in parts {
        out.b[out.n..out.n + p.len()].copy_from_slice(p);
        out.n += p.len();
    }
    out
}

impl Buf {
    fn s(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(cat(&[b"test ", name, v]).s());
}

/// Replaces the file `name` with `bytes`.
fn put(name: &[u8], bytes: &[u8]) -> bool {
    match open(name, OPEN_WRITE) {
        Ok(h) => write(h, bytes) == bytes.len() as i64 && close(h) == 0,
        Err(_) => false,
    }
}

/// Whether the file `name` holds exactly `want`.
fn holds(name: &[u8], want: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_READ) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let n = read(h, &mut buf);
    close(h);
    n >= 0 && &buf[..n as usize] == want
}

/// A manifest of `Hello` with these fields.
fn manifest(abi: &[u8], version: &[u8], size: &[u8], crc: &[u8], extra: &[u8]) -> Buf {
    cat(&[
        b"name=Hello\nabi=",
        abi,
        b"\nversion=",
        version,
        b"\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
        extra,
    ])
}

/// Spawns the installed `Hello`: its line on standard output and its status 5.
fn run_hello() -> bool {
    let mut h = [0u64; 4];
    if app_spawn(b"Hello", 0, &mut h) != 0 {
        return false;
    }
    let mut m = [0u8; 64];
    let n = recv(h[2], &mut m);
    let code = wait(h[0]);
    for x in &h[..3] {
        close(*x);
    }
    n > 0 && &m[..n as usize] == b"hello from an installed app\n" && code == 5
}

fn setup(size: &[u8], crc: &[u8], jsize: &[u8], jcrc: &[u8]) {
    let ok = project_create(b"Hello") == 0
        && project_create(b"Hello") == E_EXIST
        && project_create(b"../Hello") == E_INVAL
        && project_create(b"") == E_INVAL
        && open(b"Nope/Main.rs", OPEN_WRITE) == Err(E_NOENT)
        && open(b"Hello", OPEN_WRITE) == Err(E_EXIST)
        && open(b"Hello/../x", OPEN_WRITE) == Err(E_INVAL)
        && open(b"Hello/a/b", OPEN_WRITE) == Err(E_INVAL)
        && put(b"Hello/Main.rs", b"v1\n")
        && holds(b"Hello/Main.rs", b"v1\n")
        && put(b"Note.TXT", b"top\n")
        && project_create(b"Note.TXT") == E_EXIST;
    verdict(b"ad8.project", ok);

    let ok = checkpoint(b"Hello") == 1
        && put(b"Hello/Main.rs", b"v2\n")
        && put(b"Hello/Extra.rs", b"x\n")
        && checkpoint(b"Hello") == 2
        && restore(b"Hello", 1) == 0
        && holds(b"Hello/Main.rs", b"v1\n")
        && open(b"Hello/Extra.rs", OPEN_READ) == Err(E_NOENT)
        && restore(b"Hello", 9) == E_NOENT
        && restore(b"Nope", 1) == E_NOENT
        && checkpoint(b"Nope") == E_NOENT;
    verdict(b"ad8.checkpoint", ok);

    let mut ok = project_create(b"Bad") == 0 && app_install(b"Bad", HELLO) == E_NOENT;
    let bad = [
        manifest(b"1", b"1", b"1", crc, b""),
        manifest(b"1", b"1", size, b"00000000", b""),
        manifest(b"2", b"1", size, crc, b""),
        manifest(b"1", b"0", size, crc, b""),
        manifest(b"1", b"1", size, crc, b"x=1\n"),
        cat(&[b"name=../Hello\n", &manifest(b"1", b"1", size, crc, b"").s()[11..]]),
    ];
    for m in &bad {
        ok &= put(b"Bad/App.TXT", m.s()) && app_install(b"Bad", HELLO) == E_INVAL;
    }
    // A manifest that names image 2 exactly, which is no ELF image: refused, nothing runs.
    ok &= put(b"Bad/App.TXT", manifest(b"1", b"1", jsize, jcrc, b"").s())
        && app_install(b"Bad", JUNK) == E_INVAL;
    let good = manifest(b"1", b"1", size, crc, b"");
    ok &= put(b"Bad/App.TXT", good.s())
        && app_install(b"Bad", 0) == E_INVAL
        && app_install(b"Bad", 9) == E_INVAL
        && app_install(b"Bad", JUNK) == E_INVAL;
    verdict(b"ad8.manifest", ok);

    let mut h = [0u64; 4];
    let ok = app_spawn(b"Hello", 0, &mut h) == E_NOENT
        && put(b"Hello/App.TXT", good.s())
        && app_install(b"Hello", HELLO) == 0
        && app_install(b"Hello", HELLO) == E_EXIST
        && run_hello()
        && app_remove(b"Nope") == E_NOENT;
    verdict(b"ad8.install", ok);
}

fn main() -> u32 {
    let mut a = args();
    let phase = a.next().unwrap_or(b"");
    let size = a.next().unwrap_or(b"");
    let crc = a.next().unwrap_or(b"");
    let v = |n: &[u8]| manifest(b"1", n, size, crc, b"");
    debug(b"counts before");
    match phase {
        b"setup" => setup(size, crc, a.next().unwrap_or(b""), a.next().unwrap_or(b"")),
        b"reboot" => {
            let ok = holds(b"Hello/Main.rs", b"v1\n")
                && holds(b"Note.TXT", b"top\n")
                && app_install(b"Hello", HELLO) == E_EXIST
                && run_hello()
                && restore(b"Hello", 2) == 0
                && holds(b"Hello/Main.rs", b"v2\n")
                && holds(b"Hello/Extra.rs", b"x\n")
                && checkpoint(b"Hello") == 3;
            verdict(b"ad8.survive", ok);
            put(b"Hello/App.TXT", v(b"2").s());
        }
        b"update" => {
            let r = app_install(b"Hello", HELLO);
            debug(if r == 0 { b"update installed" } else { b"update refused" });
        }
        b"committed" => {
            let ok = app_install(b"Hello", HELLO) == E_EXIST && run_hello();
            verdict(b"ad8.recover", ok);
            put(b"Hello/App.TXT", v(b"3").s());
        }
        b"discarded" => {
            let ok = run_hello() && app_install(b"Hello", HELLO) == 0;
            verdict(b"ad8.recover", ok);
            let mut h = [0u64; 4];
            let ok = app_remove(b"Hello") == 0
                && app_spawn(b"Hello", 0, &mut h) == E_NOENT
                && app_remove(b"Hello") == E_NOENT
                && app_remove(b"../x") == E_INVAL
                && holds(b"Hello/Main.rs", b"v2\n");
            verdict(b"ad8.remove", ok);
        }
        _ => {
            debug(b"unknown phase");
        }
    }
    debug(b"counts after");
    0
}
