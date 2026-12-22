//! AD8 workspace and installation supervisor (#43), image 0 of `test_ad8_install.py`'s
//! `/Modern/Run.TXT`, with the arguments `<phase> <size> <crc> <junk size> <junk crc>`: the
//! size and CRC-32 of image 1 (`hello.rs`) and of image 2, a file that is no ELF image; image
//! 3 is a file over 4 MiB (`FILE_MAX`). A compatibility boot before `setup` seeds the projects `Large`,
//! `Packed`, `Odd` and `Clash` and the applications `Alias`, `Tamp`, `Sub`, `Dot` and `Clash`. Each boot of the test
//! runs one phase on the same disk and reports `test <name> pass|fail`:
//! - `refused`: `ad8.refused` (#827): a build recorded by `Build.REC` is refused where a regular
//!   file has the place of its application's directory; the host requires an unchanged disk;
//! - `recorded`: `ad8.recorded`, the same install without that file, with and without a directory;
//! - `setup`: `ad8.project`, `ad8.checkpoint`, `ad8.manifest` and `ad8.install`;
//! - `reboot`: `ad8.survive`, then the project's manifest is raised to version 2;
//! - `update`: installs version 2 as the boot's first write; the test cuts it in the journal;
//! - `committed`: `ad8.recover` after a cut past the commit point (version 2 is installed),
//!   then the manifest is raised to version 3;
//! - `discarded`: `ad8.recover` after a cut before it (version 2 is still installed), then
//!   `ad8.remove`.
//! Without arguments it is the fixed session supervisor (`Session.ELF`), whose installs carry an
//! approval: `ad8.refused` again, or with `--cfg control` `ad8.recorded`. With `--cfg flat`, where
//! `Modern/Apps` is a regular file, provisioning image 2 must also be `E_IO`, not `E_EXIST`.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const HELLO: u64 = 1;
const JUNK: u64 = 2;
/// Image 3: 4 MiB and one byte, over `FILE_MAX`.
const LARGE: u64 = 3;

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

/// Writes `len` bytes of `fill` to the file `name`.
fn put_n(name: &[u8], fill: u8, len: usize) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    let buf = [fill; 4096];
    let mut ok = true;
    for _ in 0..len / buf.len() {
        ok &= write(h, &buf) == buf.len() as i64;
    }
    close(h) == 0 && ok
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

/// Installs the project's own `App.ELF`; with `guarded` as the product session does, with the
/// record the user approved and a deadline.
fn install_own(project: &[u8], guarded: bool) -> i64 {
    if !guarded {
        return app_install(project, 0);
    }
    let Ok(h) = open(cat(&[project, b"/Build.REC"]).s(), OPEN_READ) else {
        return E_NOENT;
    };
    let mut req = [0u8; 1024];
    let at = project.len() + 1;
    req[..at - 1].copy_from_slice(project);
    let n = read(h, &mut req[at..]);
    close(h);
    if n <= 0 {
        return E_IO;
    }
    sc(19, req.as_ptr() as u64, at as u64 + n as u64, 0, u64::MAX)
}

fn refused(guarded: bool) {
    let mut ok = !cfg!(flat) || app_install(b"AgentPanel", 2) == E_IO;
    for _ in 0..2 {
        let r = install_own(b"Plain", guarded);
        ok &= r == E_EXIST;
        debug(if r == E_EXIST {
            b"install refused: E_EXIST"
        } else if r == E_IO {
            b"install refused: E_IO"
        } else {
            b"install: another result"
        });
    }
    verdict(b"ad8.refused", ok && restore(b"Plain", 1) == E_NOENT);
}

/// `new` has no application directory yet, `held` an empty one. Each takes one revision.
fn recorded(new: &[u8], held: &[u8], guarded: bool) {
    let ok = [new, held].iter().all(|p| {
        install_own(p, guarded) == 0
            && install_own(p, guarded) == E_EXIST
            && restore(p, 1) == 0
            && restore(p, 2) == E_NOENT
    });
    verdict(b"ad8.recorded", ok);
}

fn setup(size: &[u8], crc: &[u8], jsize: &[u8], jcrc: &[u8]) {
    let mut entries = [0; 128];
    const INSTALL_PACKAGE: u64 = 1 << 62;
    let ok = project_create(b"Hello") == 0
        && dir_list(b"Deep/d/d/d/d/d/d/d", &mut entries) == 0
        && put(b"Long/abcdefghijklmnopqrstuvwxyz0123456789/y", b"y")
        && dir_list(b"Long/abcdefghijklmnopqrstuvwxyz0123456789", &mut entries) == 3
        && &entries[..3] == b"fy\0"
        // The unreachable sibling takes no room: `y` alone decides the fit.
        && dir_list(b"Long/abcdefghijklmnopqrstuvwxyz0123456789", &mut entries[..3]) == 3
        && dir_list(b"Long/abcdefghijklmnopqrstuvwxyz0123456789", &mut entries[..2]) == E_LIMIT
        && app_install(b"Hello/absent.XFILE", INSTALL_PACKAGE) == E_NOENT
        && app_install(b"Hello/src/absent.XFILE", INSTALL_PACKAGE) == E_INVAL
        && project_create(b"Hello") == E_EXIST
        && project_create(b"../Hello") == E_INVAL
        && project_create(b"") == E_INVAL
        && open(b"Nope/Main.rs", OPEN_WRITE) == Err(E_NOENT)
        && open(b"Hello", OPEN_WRITE) == Err(E_EXIST)
        && open(b"Hello/../x", OPEN_WRITE) == Err(E_INVAL)
        && open(b"Hello/a/b", OPEN_WRITE) == Err(E_NOENT)
        && project_create(b"Hello/a") == 0
        && put(b"Hello/a/b", b"old")
        && project_create(b"Hello/a/b") == E_EXIST
        && open(b"Hello/a/b/child", OPEN_WRITE) == Err(E_NOENT)
        && rename(b"Hello/a", b"Hello/src") == 0
        && holds(b"Hello/src/b", b"old")
        && put(b"Hello/src/abcdefghijklmnopqrstuvwxyz0123456789", b"long")
        && rename(b"Hello/src", b"Hello/abcdefghijklmnopqrstuvwxyz0123456789") == E_LIMIT
        && holds(b"Hello/src/abcdefghijklmnopqrstuvwxyz0123456789", b"long")
        && put(b"Hello/Main.rs", b"v1\n")
        && holds(b"Hello/Main.rs", b"v1\n")
        && put(b"Note.TXT", b"top\n")
        && project_create(b"Note.TXT") == E_EXIST;
    // A name opened to write while free, then made a project: the close refuses to replace
    // the directory, and the project's file survives.
    let ok = ok
        && match open(b"Race", OPEN_WRITE) {
            Ok(h) => {
                let made = write(h, b"file\n") == 5
                    && project_create(b"Race") == 0
                    && put(b"Race/In.rs", b"in\n");
                close(h) == E_EXIST && made
            }
            Err(_) => false,
        }
        && holds(b"Race/In.rs", b"in\n")
        && open(b"Race", OPEN_READ).is_err();
    verdict(b"ad8.project", ok);

    let ok = checkpoint(b"Hello") == 1
        && put(b"Hello/src/b", b"new")
        && put(b"Hello/Main.rs", b"v2\n")
        && put(b"Hello/Extra.rs", b"x\n")
        && checkpoint(b"Hello") == 2
        && restore(b"Hello", 1) == 0
        && holds(b"Hello/src/b", b"new")
        && holds(b"Hello/Main.rs", b"v1\n")
        && open(b"Hello/Extra.rs", OPEN_READ) == Err(E_NOENT)
        && restore(b"Hello", 9) == E_NOENT
        && restore(b"Nope", 1) == E_NOENT
        && checkpoint(b"Nope") == E_NOENT;
    // The bounds: a file over `FILE_MAX`, a compressed file and a name with a leading dot, put
    // there by the seed boot, refuse a checkpoint; so do 33 files, and two files of `FILE_MAX`,
    // over the 6 MiB a checkpoint copies (X1). 32 files of 64 KiB are copied and restored.
    let mut ok = ok
        && checkpoint(b"Large") == E_LIMIT
        && checkpoint(b"Packed") == E_LIMIT
        && checkpoint(b"Odd") == E_LIMIT
        // A checkpoint file whose name is a directory in the project: never replaced.
        && restore(b"Clash", 1) == E_EXIST
        && project_create(b"Heavy") == 0
        && put_n(b"Heavy/A", 1, FILE_MAX)
        && put_n(b"Heavy/B", 2, FILE_MAX)
        && checkpoint(b"Heavy") == E_LIMIT
        && remove(b"Heavy/A") == 0
        && remove(b"Heavy/B") == 0
        && remove(b"Heavy") == 0
        && project_create(b"Max") == 0;
    for i in 0..32u8 {
        ok &= put_n(&[b'M', b'a', b'x', b'/', b'F', b'0' + i / 10, b'0' + i % 10], i, 1 << 16);
    }
    ok = ok
        && checkpoint(b"Max") == 1
        && put(b"Max/F32", b"one more\n")
        && checkpoint(b"Max") == E_LIMIT
        && restore(b"Max", 1) == 0
        && open(b"Max/F32", OPEN_READ) == Err(E_NOENT);
    if let Ok(h) = open(b"Max/F31", OPEN_READ) {
        let mut buf = [0u8; 4096];
        let (mut n, mut same) = (0, true);
        loop {
            let r = read(h, &mut buf);
            if r <= 0 {
                break;
            }
            same &= buf[..r as usize].iter().all(|&c| c == 31);
            n += r;
        }
        ok &= close(h) == 0 && same && n == 1 << 16;
    } else {
        ok = false;
    }
    verdict(b"ad8.checkpoint", ok);

    let mut ok = project_create(b"Bad") == 0 && app_install(b"Bad", HELLO) == E_NOENT;
    let bad = [
        manifest(b"1", b"1", b"1", crc, b""),
        manifest(b"1", b"1", size, b"00000000", b""),
        manifest(b"2", b"1", size, crc, b""),
        manifest(b"1", b"0", size, crc, b""),
        manifest(b"1", b"1", size, crc, b"x=1\n"),
        manifest(b"1", b"1", size, crc, b"memory=15\n"),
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
        // Image 0 is the project's own App.ELF (AD14), which Bad lacks.
        && app_install(b"Bad", 0) == E_NOENT
        && app_install(b"Bad", 9) == E_INVAL
        && app_install(b"Bad", JUNK) == E_INVAL
        && app_install(b"Bad", LARGE) == E_LIMIT
        && put(b"Bad/App.TXT", &[b'x'; 257])
        && app_install(b"Bad", HELLO) == E_LIMIT;
    verdict(b"ad8.manifest", ok);

    let mut h = [0u64; 4];
    let ok = app_spawn(b"Hello", 0, &mut h) == E_NOENT
        && put(b"Hello/App.TXT", good.s())
        && app_install(b"Hello", HELLO) == 0
        && app_install(b"Hello", HELLO) == E_EXIST
        && run_hello()
        && app_remove(b"Nope") == E_NOENT
        // Installed by the seed boot: Hello's image whose manifest names another directory,
        // an image changed after its manifest, and a directory that holds a directory.
        && app_spawn(b"Alias", 0, &mut h) == E_INVAL
        && app_spawn(b"Tamp", 0, &mut h) == E_INVAL
        && app_remove(b"Sub") == E_LIMIT
        && app_remove(b"Dot") == E_LIMIT
        // `Apps/Clash/App.ELF` is a directory: the install never replaces it.
        && put(b"Clash/App.TXT", cat(&[b"name=Clash\n", &good.s()[11..]]).s())
        && app_install(b"Clash", HELLO) == E_EXIST;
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
        b"" if cfg!(control) => recorded(b"Guard", b"Held", true),
        b"" => refused(true),
        // The kernel starts an ended session supervisor again, a bounded number of times.
        b"restart" => {}
        b"refused" => refused(false),
        b"recorded" => recorded(b"Fresh", b"Ready", false),
        b"setup" => setup(size, crc, a.next().unwrap_or(b""), a.next().unwrap_or(b"")),
        b"reboot" => {
            let ok = holds(b"Hello/Main.rs", b"v1\n")
                && holds(b"Note.TXT", b"top\n")
                && app_install(b"Hello", HELLO) == E_EXIST
                && run_hello()
                && restore(b"Hello", 2) == 0
                && holds(b"Hello/Main.rs", b"v2\n")
                && holds(b"Hello/Extra.rs", b"x\n")
                && holds(b"Hello/src/b", b"new")
                && checkpoint(b"Hello") == 3;
            verdict(b"ad8.survive", ok);
            // Version 2 is a manifest of version 2 (X2): it grants 64 MiB.
            put(
                b"Hello/App.TXT",
                manifest(b"1", b"2", size, crc, b"memory=64\n").s(),
            );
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
