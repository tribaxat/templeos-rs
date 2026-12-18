//! What the shell sessions of `test_ad9_shell.py` and `test_ad10_text.py` share: files and
//! installs in the file service, and typing a script into the shell (`tools/apps/shell.rs`) a
//! line per prompt. Every line sent and every line the shell writes is logged as
//! `[NN] line|out|err <text>`, with NN the number of the line last sent; the tests compare
//! the log with their expectations. Included by `#[path]`.
use crate::tos::*;
#[allow(dead_code)]
#[path = "../../desktop/src/shell_session.rs"]
mod shell_session;
use alloc::format;
use alloc::vec::Vec;

/// What the session does after sending a line.
#[derive(PartialEq)]
pub enum Then {
    Nothing,
    /// Types the text, then ends the command's input.
    Type(&'static [u8]),
    /// Types the text, then cancels the command once it has written the line.
    Cancel(&'static [u8], &'static [u8]),
}

pub fn log(step: usize, kind: &str, text: &[u8]) {
    let head = format!("[{step:02}] {kind} ");
    debug(&[head.as_bytes(), text].concat());
}

/// Replaces the file `name` with `bytes`.
pub fn put(name: &[u8], bytes: &[u8]) -> bool {
    match open(name, OPEN_WRITE) {
        Ok(h) => write(h, bytes) == bytes.len() as i64 && close(h) == 0,
        Err(_) => false,
    }
}

/// Installs image `index` as `name` from the project `Pkg`.
pub fn install(name: &[u8], index: u64, size: &[u8], crc: &[u8]) -> bool {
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
    /// logging each line; with `until`, stops early once a line of either stream equals it.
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
            if shell_session::is_clear(m) || (s == 1 && shell_session::is_stderr_end(m)) {
                continue;
            }
            if s == 0 && shell_session::completed(m).is_some() {
                self.flush(step);
                // Check that the next message is a prompt, never another control.
                let n = recv(self.h[2], &mut buf);
                return n > 0 && buf[0] != 0;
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
                if Some(line) == until {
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

/// Types `script` into the shell `h` (as `spawn` gave it, with standard error), ends its
/// input, and logs `shell exit <status>`.
pub fn run(h: [u64; 4], script: &[(&[u8], Then)]) {
    let mut sh = Shell {
        out: Vec::new(),
        err: Vec::new(),
        open: [true, true],
        h,
    };
    // Consume startup. The first scripted command must wait for clear's
    // real completion and prompt, skipping both control messages.
    if !sh.read(0, None) || send(h[1], b"clear") != 0 {
        debug(b"clear setup failed");
        return;
    }
    for (i, (line, then)) in script.iter().enumerate() {
        let step = i + 1;
        if !sh.read(step - 1, None) {
            debug(b"session: the shell ended early");
            break;
        }
        log(step, "line", line);
        send(h[1], line);
        match *then {
            Then::Nothing => {}
            Then::Type(text) => {
                send(h[1], text);
                send(h[1], &[4]);
            }
            Then::Cancel(text, until) => {
                if !text.is_empty() {
                    send(h[1], text);
                }
                if sh.read(step, Some(until)) {
                    send(h[1], &[3]);
                }
            }
        }
    }
    close(h[1]);
    let n = script.len();
    while sh.read(n, None) {}
    let status = wait(h[0]);
    close(h[0]);
    close(h[2]);
    close(h[3]);
    debug(format!("shell exit {status}").as_bytes());
}
