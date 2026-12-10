//! The AD10 text session (#47), image 0 of `test_ad10_text.py`'s `/Modern/Run.TXT`, with the
//! arguments `<text size> <text crc> <tool size> <tool crc>` of images 2
//! (`tools/apps/text.rs`) and 3 (`tools/fixtures/ad9/tool.rs`). It installs the text commands
//! and the tool's `args`, `flood` and `count`, makes the project `t` with its files, starts the
//! shell (image 1) with standard error and types `SCRIPT` into it through
//! `tools/fixtures/session.rs`, which logs the session. Ends with `shell exit <status>`.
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
const TEXT: u64 = 2;
const TOOL: u64 = 3;
const COMMANDS: [&[u8]; 8] = [
    b"cat", b"grep", b"head", b"tail", b"wc", b"sort", b"uniq", b"diff",
];
const TOOLS: [&[u8]; 3] = [b"args", b"flood", b"count"];

const SCRIPT: &[(&[u8], Then)] = &[
    (b"cd t", Nothing),
    // The reference pipeline on the contract's six-record and AD9's four-line fixtures.
    (b"cat notes.txt | grep error | sort | uniq", Nothing),
    (b"args $?", Nothing),
    (b"cat ref.txt | grep error | sort | uniq", Nothing),
    (b"cat notes.txt | grep error | sort | uniq >out.txt", Nothing),
    (b"cat out.txt", Nothing),
    (b"grep -n -i error notes.txt", Nothing),
    (b"grep -r -n ERROR /", Nothing),
    (b"args $?", Nothing),
    (b"wc notes.txt", Nothing),
    (b"head -n 2 notes.txt", Nothing),
    (b"tail -n 1 notes.txt", Nothing),
    (b"diff notes.txt ref.txt", Nothing),
    (b"args $?", Nothing),
    (b"diff ref.txt ref.txt", Nothing),
    (b"args $?", Nothing),
    // Errors.
    (b"cat missing.txt", Nothing),
    (b"args $?", Nothing),
    (b"cat 'a b'", Nothing),
    (b"cat .x", Nothing),
    (b"grep -x a", Nothing),
    (b"args $?", Nothing),
    (b"grep a /t", Nothing),
    (b"grep ok bad.txt", Nothing),
    // Empty input.
    (b"wc empty.txt", Nothing),
    (b"sort empty.txt", Nothing),
    (b"grep x empty.txt", Nothing),
    (b"args $?", Nothing),
    (b"cat empty.txt | sort | uniq | wc", Nothing),
    // Large input: a 64 KiB file, three times through a pipe, and 1 MiB streams.
    (b"sort big.txt | head -n 2", Nothing),
    (b"tail -n 1 big.txt", Nothing),
    (b"cat big.txt big.txt big.txt | sort | uniq | wc -l", Nothing),
    (b"flood 1048576 | wc -c", Nothing),
    (b"flood 1048576 | cat | count", Nothing),
    (b"flood 70000 | grep x", Nothing),
    // Typed input, and a cancel while grep waits for more.
    (b"sort", Type(b"b\na\nb\n")),
    (b"wc -w", Type(b"one two\nthree")),
    (b"grep x", Cancel(b"x1\ny\n", b"x1")),
    (b"args $?", Nothing),
];

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 4 {
        debug(b"ad10: needs <text size> <text crc> <tool size> <tool crc>");
        return 1;
    }
    let mut ok = project_create(b"Pkg") == 0;
    for name in COMMANDS {
        ok &= install(name, TEXT, a[0], a[1]);
    }
    for name in TOOLS {
        ok &= install(name, TOOL, a[2], a[3]);
    }
    let big: Vec<u8> = (0..10922)
        .rev()
        .flat_map(|i| format!("{i:05}\n").into_bytes())
        .collect();
    let files: [(&[u8], &[u8]); 5] = [
        (
            b"t/notes.txt",
            b"error z\nok\nerror a\nerror z\nERROR b\nerror a",
        ),
        (b"t/ref.txt", b"error b\nok\nerror a\nerror b\n"),
        (b"t/bad.txt", b"ok\n\xFF\n"),
        (b"t/empty.txt", b""),
        (b"t/big.txt", &big),
    ];
    ok &= project_create(b"t") == 0;
    for (name, bytes) in files {
        ok &= put(name, bytes);
    }
    debug(if ok {
        b"ad10 setup ok"
    } else {
        b"ad10 setup failed"
    });
    let mut h = [0u64; 4];
    if !ok || spawn(SHELL, SPAWN_STDERR, &mut h) != 0 {
        return 1;
    }
    session::run(h, SCRIPT);
    0
}
