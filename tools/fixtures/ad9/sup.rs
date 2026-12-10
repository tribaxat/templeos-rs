//! The AD9 session (#44), image 0 of `test_ad9_shell.py`'s `/Modern/Run.TXT`, with the
//! arguments `<tool size> <tool crc> <big size> <big crc>` of images 2 (`tool.rs`) and 3
//! (`big.rs`). It installs the tool under each of its command names and `big`, makes the
//! project `w` with `a.txt` and `b.txt`, starts the shell (image 1, `tools/apps/shell.rs`)
//! with standard error, and types `SCRIPT` into it a line per prompt, cancelling `spin` once
//! it has written its line. Every line it sends and every line the shell writes is logged as
//! `[NN] line|out|err <text>`, with NN the number of the line last sent; the test compares the
//! log with its expectations. Ends with `shell exit <status>`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use tos::*;

const SHELL: u64 = 1;
const TOOL: u64 = 2;
const BIG: u64 = 3;
const COMMANDS: [&[u8]; 7] = [
    b"args", b"warn", b"env", b"cat", b"status", b"spin", b"fault",
];

/// What the session does after sending a line.
#[derive(PartialEq)]
enum Then {
    Nothing,
    /// Types `typed`, then ends the command's input.
    Type,
    /// Cancels the command once it has written `spinning`.
    Cancel,
}
use Then::*;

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
    (b"cat", Type),
    (b"spin", Cancel),
    (b"args $?", Nothing),
    (b"cd /nope", Nothing),
    (b"args $?", Nothing),
    (b">f", Nothing),
    (b"args a ; b", Nothing),
    (b"", Nothing),
    (b"args $?", Nothing),
];

fn log(step: usize, kind: &str, text: &[u8]) {
    let head = format!("[{step:02}] {kind} ");
    debug(&[head.as_bytes(), text].concat());
}

/// Replaces the file `name` with `bytes`.
fn put(name: &[u8], bytes: &[u8]) -> bool {
    match open(name, OPEN_WRITE) {
        Ok(h) => write(h, bytes) == bytes.len() as i64 && close(h) == 0,
        Err(_) => false,
    }
}

/// Installs image `index` as `name` from the project `Pkg`.
fn install(name: &[u8], index: u64, size: &[u8], crc: &[u8]) -> bool {
    let m = [
        b"name=",
        name,
        b"\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
    ]
    .concat();
    put(b"Pkg/App.TXT", &m) && app_install(b"Pkg", index) == 0
}

/// The shell's streams: lines in progress, and whether each is still open.
struct Shell {
    out: Vec<u8>,
    err: Vec<u8>,
    open: [bool; 2],
    h: [u64; 4],
}

impl Shell {
    /// Reads the shell's output until a prompt (true) or until both streams end (false),
    /// logging each line; with `until`, stops early once a line of standard output equals it.
    fn read(&mut self, step: usize, until: Option<&[u8]>) -> bool {
        let mut buf = [0u8; CHUNK];
        while self.open[0] || self.open[1] {
            // Standard error first: the shell writes a diagnostic before the prompt that
            // follows it, and the first ready handle wins.
            let hs: Vec<u64> = [1, 0]
                .into_iter()
                .filter(|&i| self.open[i])
                .map(|i| self.h[2 + i])
                .collect();
            let i = wait_any(&hs);
            if i < 0 {
                return false;
            }
            let s = if hs[i as usize] == self.h[2] { 0 } else { 1 };
            let n = recv(self.h[2 + s], &mut buf);
            if n < 0 {
                self.open[s] = false;
                continue;
            }
            let m = &buf[..n as usize];
            if s == 0 && m == b"$ " {
                self.flush(step);
                return true;
            }
            let (acc, kind) = if s == 0 {
                (&mut self.out, "out")
            } else {
                (&mut self.err, "err")
            };
            acc.extend_from_slice(m);
            while let Some(p) = acc.iter().position(|&c| c == b'\n') {
                let line: Vec<u8> = acc.drain(..=p).collect();
                let line = &line[..p];
                log(step, kind, line);
                if s == 0 && Some(line) == until {
                    return true;
                }
            }
        }
        self.flush(step);
        false
    }

    /// Logs what is left of a line without its newline.
    fn flush(&mut self, step: usize) {
        for (acc, kind) in [(&mut self.out, "out"), (&mut self.err, "err")] {
            if !acc.is_empty() {
                log(step, kind, acc);
                acc.clear();
            }
        }
    }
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
    let mut h = [0u64; 4];
    if !ok || spawn(SHELL, SPAWN_STDERR, &mut h) != 0 {
        return 1;
    }
    let mut sh = Shell {
        out: Vec::new(),
        err: Vec::new(),
        open: [true, true],
        h,
    };
    for (i, (line, then)) in SCRIPT.iter().enumerate() {
        let step = i + 1;
        if !sh.read(step - 1, None) {
            debug(b"ad9: the shell ended early");
            break;
        }
        log(step, "line", line);
        send(h[1], line);
        match then {
            Nothing => {}
            Type => {
                send(h[1], b"typed\n");
                send(h[1], &[4]);
            }
            Cancel => {
                if sh.read(step, Some(b"spinning")) {
                    send(h[1], &[3]);
                }
            }
        }
    }
    close(h[1]);
    let n = SCRIPT.len();
    while sh.read(n, None) {}
    let status = wait(h[0]);
    close(h[0]);
    close(h[2]);
    close(h[3]);
    debug(format!("shell exit {status}").as_bytes());
    0
}
