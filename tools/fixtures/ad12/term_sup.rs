//! AD12 terminal session supervisor (#51), image 0 of `test_ad12_terminal.py`'s
//! `/Modern/Run.TXT`, with the arguments `<size> <crc>` of images 1 to 5: the shell
//! (`tools/apps/shell.rs`), the terminal (`tools/apps/term.rs`), the text commands
//! (`tools/apps/text.rs`), the AD9 tool (`tools/fixtures/ad9/tool.rs`) and `notes.rs`. It
//! installs them as `shell`, `Term`, `cat`, `grep`, `sort`, `uniq`, `args`, `spin` and
//! `Notes`, writes `t/notes.txt`, logs the kernel's counts (`counts before`), reports
//! `ready ad12term` and serves the panel's launcher: `Term` starts through `app_launch` with
//! the argument `log`, so the terminal writes its transcript to the log, and anything else
//! through `app_spawn`. Once both have ended it logs `counts after` and the screen's hash and
//! exits.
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

const SHELL: u64 = 1;
const TERM: u64 = 2;
const TEXT: u64 = 3;
const TOOL: u64 = 4;
const NOTES: u64 = 5;

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 10 {
        debug(b"session: needs the size and crc of images 1 to 5");
        return 1;
    }
    let img = |i: u64| (a[2 * i as usize - 2], a[2 * i as usize - 1]);
    let apps: [(&[u8], u64); 9] = [
        (b"shell", SHELL),
        (b"Term", TERM),
        (b"cat", TEXT),
        (b"grep", TEXT),
        (b"sort", TEXT),
        (b"uniq", TEXT),
        (b"args", TOOL),
        (b"spin", TOOL),
        (b"Notes", NOTES),
    ];
    let mut ok = project_create(b"Pkg") == 0 && project_create(b"t") == 0;
    for (name, i) in apps {
        let (size, crc) = img(i);
        ok &= install(name, i, size, crc);
    }
    ok &= put(b"t/notes.txt", b"error b\nok\nerror a\nerror b\n");
    debug(if ok {
        b"session setup ok"
    } else {
        b"session setup failed"
    });
    debug(b"counts before");
    debug(b"ready ad12term");
    let mut name = [0u8; 64];
    let mut running: Vec<u64> = Vec::new();
    let mut started = 0;
    loop {
        let n = shell_take(&mut name);
        if n > 0 {
            let name = &name[..n as usize];
            let mut out = [0u64; 4];
            let r = if name == b"Term" {
                launch(
                    &[&2u32.to_le_bytes()[..], b"Term\0log\0/\0"].concat(),
                    0,
                    &mut out,
                )
            } else {
                app_spawn(name, 0, &mut out)
            };
            if r == 0 {
                close(out[1]);
                close(out[2]);
                running.push(out[0]);
                started += 1;
                debug(&[b"launched ", name].concat());
            } else {
                debug(&[b"launch failed: ", name].concat());
            }
        }
        // An ended application's record goes with its handle.
        running.retain(|&p| {
            let ended = wait_poll(&[p]) == 0;
            if ended {
                let m = alloc::format!("ended with {}", wait(p));
                debug(m.as_bytes());
                close(p);
            }
            !ended
        });
        if started >= 2 && running.is_empty() {
            break;
        }
        yield_now();
    }
    debug(b"counts after");
    debug(b"screen");
    0
}
