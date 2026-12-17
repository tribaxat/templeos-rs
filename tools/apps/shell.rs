//! The modern profile's command shell, AD9 (#44, docs/AD9-Shell-Contract.md). `klib::shell`
//! parses and expands a line; this file resolves its commands to installed applications,
//! opens its redirections in the file service, runs the stages one after another (bounded
//! sequential pipelines) and reports the status.
//!
//! Standard input carries the session's messages, one command line each. While a command
//! runs, a message is the command's terminal input, except the single bytes 3 (cancel the
//! command line) and 4 (end of the command's input). A boundary and the directory
//! prompt precede each read. The shell exits with `$?` when its standard input ends.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../klib/src/procs.rs"]
mod procs;
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[allow(dead_code)]
#[path = "../../desktop/src/shell_session.rs"]
mod shell_session;
#[path = "../sdk/tos.rs"]
mod tos;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec::Vec;
use shell::Op;
use shell::expand::{self, BUILTINS, Cmd, Entries, Vars};
use tos::*;

const CANCEL: &[u8] = &[3];
const EOF: &[u8] = &[4];
/// Collected output of one stage in a sequential pipeline.
const PIPE_MAX: usize = 1 << 20;
/// Terminal input waiting for a stage, and lines waiting for the shell: past these the shell
/// stops reading its input, so the session's channel holds the rest (backpressure).
const FEED_MAX: usize = 64 << 10;
const LINES_MAX: usize = 16;
/// Bytes of an `app_launch` request: its count and the start block's argument area.
const REQ_MAX: usize = 4 + 4040;

struct Sh {
    reports: bool,
    elapsed: Option<u64>,
    vars: Vars,
    cwd: Vec<u8>,
    status: u8,
    /// Lines that arrived while a command with other input ran.
    lines: VecDeque<Vec<u8>>,
    consumed: u64,
    open: bool,
}

/// Where a stream of a stage goes.
#[derive(Clone, Copy, PartialEq)]
enum Dest {
    Out,
    Err,
    File(usize),
    Pipe,
}

/// A file opened to write by a redirection; it is replaced when its handle is closed.
struct Wfile {
    h: u64,
    name: Vec<u8>,
    failed: bool,
}

/// How a stage ended.
enum End {
    Code(i64),
    Cancelled,
    Overflow,
    /// The launch failed: the status (126 or 127) and the reason.
    Launch(u8, &'static [u8]),
}

fn main() -> u32 {
    let mut sh = Sh {
        reports: args().eq([b"shell".as_slice(), shell_session::STATUS_ARG]),
        elapsed: None,
        vars: Vars::new(),
        cwd: match cwd() {
            Some(d) if d.first() == Some(&b'/') => d.to_vec(),
            _ => Vec::from(&b"/"[..]),
        },
        status: 0,
        lines: VecDeque::new(),
        consumed: 0,
        open: true,
    };
    for e in env() {
        if let Some(i) = e.iter().position(|&c| c == b'=') {
            sh.vars.insert(e[..i].to_vec(), e[i + 1..].to_vec());
        }
    }
    while let Some(line) = sh.line() {
        sh.consumed = 1;
        let start = if sh.reports { clock_time() } else { None };
        sh.run(&line);
        sh.elapsed = start.and_then(|s| clock_time()?.checked_sub(s));
    }
    sh.status as u32
}

fn say(text: &[u8]) {
    stderr(&[b"shell: ", text, b"\n"].concat());
}

/// A system error as the shell names it.
fn why(e: i64) -> &'static [u8] {
    match e {
        E_NOENT => b"no such file or directory",
        E_EXIST => b"is a directory",
        E_LIMIT => b"too large or out of resources",
        E_IO => b"input/output error",
        E_INVAL => b"not a name the file service admits",
        _ => b"error",
    }
}

/// Resolve a non-root path. The service validates its components.
fn service(cwd: &[u8], path: &[u8]) -> Option<Vec<u8>> {
    let p = expand::join(cwd, path);
    let rel = &p[1..];
    (!rel.is_empty()).then(|| rel.to_vec())
}

/// `expand`'s directory reads: the empty service name lists `/`.
fn list(path: &[u8]) -> Option<Entries> {
    let name = &path[1..];
    // shortcut: a listing past 64 KiB (about 1,700 names) is refused with a diagnostic; grow
    // the buffer on E_LIMIT when a directory can hold that many.
    let mut buf = alloc::vec![0u8; 64 << 10];
    let n = dir_list(name, &mut buf);
    if n == E_LIMIT {
        say(&[path, b": directory listing exceeds 64 KiB"].concat());
    }
    if n < 0 {
        return None;
    }
    let mut out = Vec::new();
    for e in buf[..n as usize]
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
    {
        out.push((e[1..].to_vec(), e[0] == b'd'));
    }
    Some(out)
}

/// Reads all of the file `name`; the content or an error.
fn slurp(name: &[u8]) -> Result<Vec<u8>, i64> {
    read_file(name, FILE_MAX)
}

/// The `app_launch` request of `cmd`: None past the start block's 4,040 bytes.
fn request(cmd: &Cmd, cwd: &[u8]) -> Option<Vec<u8>> {
    let mut r = (cmd.args.len() as u32).to_le_bytes().to_vec();
    for a in &cmd.args {
        r.extend_from_slice(a);
        r.push(0);
    }
    r.extend_from_slice(cwd);
    r.push(0);
    for (n, v) in &cmd.env {
        r.extend_from_slice(&[&n[..], b"=", v, b"\0"].concat());
    }
    (r.len() <= REQ_MAX).then_some(r)
}

impl Sh {
    /// A failed announcement ends the session before even a queued line can run.
    fn line(&mut self) -> Option<Vec<u8>> {
        let errors = (block().handles[2] != 0
            && (self.reports || shell_session::wants_stderr_markers(args())))
        .then_some(stderr);
        let count = if self.reports {
            shell_session::report(self.consumed, self.status, self.elapsed)
        } else {
            self.consumed
        };
        if !shell_session::announce(count, &self.cwd, errors, stdout) {
            return None;
        }
        loop {
            if let Some(l) = self.lines.pop_front() {
                return Some(l);
            }
            if !self.open {
                return None;
            }
            let mut buf = [0u8; CHUNK];
            let n = stdin(&mut buf);
            if n < 0 {
                self.open = false;
                continue;
            }
            let m = &buf[..n as usize];
            if m != CANCEL && m != EOF {
                self.lines
                    .push_back(m.strip_suffix(b"\n").unwrap_or(m).to_vec());
            }
        }
    }

    fn run(&mut self, line: &[u8]) {
        let stages = match shell::parse(line) {
            Ok(s) if s.is_empty() => return, // a blank line leaves `$?`
            Ok(s) => s,
            Err(e) => return self.fail(line, 1, e),
        };
        let mut cmds = match expand::expand(&stages, &self.vars, self.status, &self.cwd, &mut list)
        {
            Ok(c) => c,
            Err(e) => return self.fail(line, stages.len(), e),
        };
        if cmds.len() == 1 && cmds[0].args.is_empty() {
            self.vars = cmds.remove(0).env;
            self.status = 0;
            return;
        }
        // Phase 5's last limit and phase 6: every stage fits a start block and resolves.
        let mut reqs = Vec::new();
        let builtin = BUILTINS.contains(&cmds[0].args[0].as_slice());
        for (k, c) in cmds.iter().enumerate() {
            if builtin {
                break;
            }
            let Some(r) = request(c, &self.cwd) else {
                say(&label(
                    &cmds,
                    k,
                    b"arguments and environment exceed 4040 bytes",
                ));
                self.status = 2;
                return;
            };
            let name = &c.args[0];
            let mut out = [0u64; 4];
            // Only a missing application is "not found"; any other refusal shows at launch.
            if name.is_empty()
                || name.contains(&b'/')
                || launch(&r, LAUNCH_CHECK, &mut out) == E_NOENT
            {
                let message: &[u8] = if self.reports {
                    b"command not found. Try help or Tab for installed names."
                } else {
                    b"command not found"
                };
                say(&label(&cmds, k, message));
                self.status = 127;
                return;
            }
            reqs.push(r);
        }
        // Phase 7: every redirection, stage by stage, left to right.
        let mut files: Vec<Wfile> = Vec::new();
        let mut plan = Vec::new();
        let n = cmds.len();
        for (k, c) in cmds.iter().enumerate() {
            match self.open_redirs(c, k, n, &mut files) {
                Ok(p) => plan.push(p),
                Err(msg) => {
                    say(&msg);
                    close_all(&mut files);
                    self.status = 1;
                    return;
                }
            }
        }
        self.status = if builtin {
            let (_, out, err) = plan.remove(0);
            self.builtin(&cmds[0], out, err, &mut files)
        } else {
            self.pipeline(&cmds, &reqs, plan, &mut files)
        };
        if !close_all(&mut files) && builtin && self.status == 0 {
            self.status = 1;
        }
    }

    /// Reports a shell error of a line of `n` stages: its message, its stage in a pipeline, and
    /// what it names, or else the word of the line it was found at.
    fn fail(&mut self, line: &[u8], n: usize, e: shell::Error) {
        let at = e.at.min(line.len());
        let word = match (&e.detail[..], e.kind) {
            ([], _) => line[at..]
                .split(|&c| c == b' ' || c == b'\t')
                .next()
                .unwrap_or_default()
                .to_vec(),
            (d, shell::ErrorKind::Unset) => [b"$", d].concat(),
            (d, _) => d.to_vec(),
        };
        let word = &word[..word.len().min(64)];
        let sep: &[u8] = if word.is_empty() { b"" } else { b": " };
        let stage = match e.stage {
            k if k > 0 && n > 1 => format!(" (stage {k})"),
            _ => alloc::string::String::new(),
        };
        say(&[e.kind.message().as_bytes(), stage.as_bytes(), sep, word].concat());
        self.status = 2;
    }

    /// Opens a stage's redirections: its input (None for the terminal or the pipe), output and
    /// error. An error names the target and the reason.
    fn open_redirs(
        &self,
        c: &Cmd,
        k: usize,
        n: usize,
        files: &mut Vec<Wfile>,
    ) -> Result<(Option<Vec<u8>>, Dest, Dest), Vec<u8>> {
        let mut input = None;
        let mut out = if k + 1 < n { Dest::Pipe } else { Dest::Out };
        let mut err = Dest::Err;
        for (op, target) in &c.redirs {
            if *op == Op::ErrToOut {
                err = out;
                continue;
            }
            let bad = |e: &[u8]| [&target[..], b": ", e].concat();
            let name = service(&self.cwd, target).ok_or_else(|| bad(b"is a directory"))?;
            match op {
                Op::In => input = Some(slurp(&name).map_err(|e| bad(why(e)))?),
                _ => {
                    let old = if matches!(op, Op::Append | Op::ErrAppend) {
                        match slurp(&name) {
                            Ok(d) => d,
                            Err(E_NOENT) => Vec::new(),
                            Err(e) => return Err(bad(why(e))),
                        }
                    } else {
                        Vec::new()
                    };
                    let h = open(&name, OPEN_WRITE).map_err(|e| bad(why(e)))?;
                    if write(h, &old) < 0 {
                        close(h);
                        return Err(bad(b"cannot append"));
                    }
                    files.push(Wfile {
                        h,
                        name: target.clone(),
                        failed: false,
                    });
                    let d = Dest::File(files.len() - 1);
                    if matches!(op, Op::Out | Op::Append) {
                        out = d;
                    } else {
                        err = d;
                    }
                }
            }
        }
        Ok((input, out, err))
    }

    /// Only the clear request goes directly to the terminal, like the prompt.
    fn builtin(&mut self, c: &Cmd, out: Dest, err: Dest, files: &mut [Wfile]) -> u8 {
        let mut no = |m: &[u8], status| {
            deliver(
                err,
                &[b"shell: ", m, b"\n"].concat(),
                files,
                &mut Vec::new(),
            );
            status
        };
        let args = &c.args[1..];
        match c.args[0].as_slice() {
            b"help" => {
                let text = shell::help_with_keys(&args.join(&b' '), settings_get);
                return u8::from(!deliver(out, &text, files, &mut Vec::new()));
            }
            b"echo" => return u8::from(!deliver(out, &shell::echo(args), files, &mut Vec::new())),
            b"clear" => {
                if !args.is_empty() {
                    return no(b"usage: clear", 2);
                }
                return u8::from(!shell_session::clear(stderr, |marker| {
                    let result = stdout(marker);
                    if result != 0 {
                        // Never continue a session with just the stderr marker.
                        close(block().handles[0]);
                    }
                    result
                }));
            }
            b"ps" => {
                if !args.is_empty() {
                    return no(b"usage: ps", 2);
                }
                let mut buf = [0; procs::LIST_BYTES];
                let count = process_list(&mut buf);
                let Some((rows, _)) = procs::parse_list(&buf)
                    .filter(|(r, total)| count == r.len() as i64 && *total == r.len() as u32)
                else {
                    return no(b"ps: cannot list processes", 1);
                };
                let mut text = b"PID NAME\n".to_vec();
                for row in rows {
                    text.extend_from_slice(format!("{} ", row.pid).as_bytes());
                    text.extend_from_slice(row.name());
                    text.push(b'\n');
                }
                return u8::from(!deliver(out, &text, files, &mut Vec::new()));
            }
            b"kill" => {
                let Some(pid) = shell::kill_pid(args) else {
                    return no(b"usage: kill <id>", 2);
                };
                return match process_end(pid.into()) {
                    0 => 0,
                    E_RIGHTS => no(b"kill: permission denied", 1),
                    E_NOENT => no(b"kill: no such process", 1),
                    E_INVAL => no(b"kill: invalid process", 1),
                    _ => no(b"kill: process end failed", 1),
                };
            }
            b"unset" => {
                for a in args {
                    self.vars.remove(a);
                }
                return 0;
            }
            b"cd" => {}
            _ => return no(b"unknown built-in", 2),
        }
        let target = match (c.args.len(), self.vars.get(&b"HOME"[..])) {
            (1, None) => return no(b"cd: HOME not set", 1),
            (1, Some(h)) => h.clone(),
            (2, _) => c.args[1].clone(),
            _ => return no(b"cd: too many arguments", 2),
        };
        let p = expand::join(&self.cwd, &target);
        if p == b"/" || list(&p).is_some() {
            self.cwd = p;
            return 0;
        }
        no(&[b"cd: ", &target[..], b": not a directory"].concat(), 1)
    }

    /// Phase 8: the stages one after another, each one's output the next one's input.
    fn pipeline(
        &mut self,
        cmds: &[Cmd],
        reqs: &[Vec<u8>],
        plan: Vec<(Option<Vec<u8>>, Dest, Dest)>,
        files: &mut [Wfile],
    ) -> u8 {
        let mut piped = Vec::new();
        let mut status = 0;
        for (k, (input, out, err)) in plan.into_iter().enumerate() {
            let input = if k > 0 {
                Some(core::mem::take(&mut piped))
            } else {
                input
            };
            let end = self.stage(&reqs[k], input, out, err, files, &mut piped);
            let name = |m: &[u8]| label(cmds, k, m);
            status = match end {
                End::Code(c) if (0..=125).contains(&c) => c as u8,
                End::Code(c) if c >= 0 => {
                    say(&name(format!("exited with {c}").as_bytes()));
                    125
                }
                End::Code(c) => {
                    say(&name(format!("fault {}", vector(c)).as_bytes()));
                    131
                }
                End::Cancelled => return 130,
                End::Overflow => {
                    say(&name(b"output exceeds the 1 MiB pipe buffer"));
                    return 132;
                }
                End::Launch(s, m) => {
                    say(&name(m));
                    return s;
                }
            };
        }
        status
    }

    /// Runs one stage: launches it, feeds its input, routes its output and error, and waits.
    fn stage(
        &mut self,
        req: &[u8],
        input: Option<Vec<u8>>,
        out: Dest,
        err: Dest,
        files: &mut [Wfile],
        piped: &mut Vec<u8>,
    ) -> End {
        let mut h = [0u64; 4];
        match launch(req, SPAWN_STDERR, &mut h) {
            0 => {}
            E_NOENT => return End::Launch(127, b"command not found"),
            E_LIMIT => return End::Launch(126, b"out of resources"),
            _ => return End::Launch(126, b"the loader refused it"),
        }
        let [proc, to, from, errs] = h;
        // Terminal input is forwarded as it comes; a file or the pipe is all there at once.
        let term = input.is_none();
        let mut feed = input.unwrap_or_default();
        let mut fed = 0;
        let mut eof = !term;
        let mut to_open = true;
        let (mut out_open, mut err_open, mut code) = (true, true, None);
        let (mut cancelled, mut overflow) = (false, false);
        let mut buf = [0u8; CHUNK];
        while out_open || err_open || code.is_none() {
            if to_open && eof && fed == feed.len() {
                close(to);
                to_open = false;
            }
            let mut hs = [0u64; 5];
            let mut what = [0u8; 5];
            let mut n = 0;
            if fed == feed.len() {
                feed.clear();
                fed = 0;
            }
            let room = feed.len() < FEED_MAX && self.lines.len() < LINES_MAX;
            // The shell's input first, so a cancel is read while output floods in.
            for (on, hh, w) in [
                (self.open && room, block().handles[1], b'i'),
                (out_open, from, b'o'),
                (err_open, errs, b'e'),
                (code.is_none(), proc, b'p'),
                (to_open && fed < feed.len(), to, b'f'),
            ] {
                if on {
                    hs[n] = hh;
                    what[n] = w;
                    n += 1;
                }
            }
            let i = wait_any(&hs[..n]);
            if i < 0 {
                // Never while every handle is ours and open; end the stage rather than leave it.
                cancel(proc);
                code = Some(wait(proc));
                break;
            }
            match what[i as usize] {
                b'o' | b'e' => {
                    let (hh, d) = if what[i as usize] == b'o' {
                        (from, out)
                    } else {
                        (errs, err)
                    };
                    let r = recv(hh, &mut buf);
                    if r < 0 {
                        if hh == from {
                            out_open = false;
                        } else {
                            err_open = false;
                        }
                    } else if !overflow
                        && !deliver(d, &buf[..r as usize], files, piped)
                        && d == Dest::Pipe
                    {
                        overflow = true;
                        cancel(proc);
                    }
                }
                b'p' => code = Some(wait(proc)),
                b'i' => {
                    let r = stdin(&mut buf);
                    let m = &buf[..r.max(0) as usize];
                    if r < 0 {
                        self.open = false;
                        eof = true;
                    } else if m == CANCEL {
                        // A stage that has ended keeps its own status.
                        if !cancelled && code.is_none() {
                            cancelled = true;
                            cancel(proc);
                        }
                    } else if term && m == EOF {
                        eof = true;
                    } else if term && !eof {
                        self.consumed += 1;
                        feed.extend_from_slice(m);
                    } else if m != EOF {
                        self.lines
                            .push_back(m.strip_suffix(b"\n").unwrap_or(m).to_vec());
                    }
                }
                _ => {
                    let end = (fed + CHUNK).min(feed.len());
                    if send(to, &feed[fed..end]) < 0 {
                        fed = feed.len(); // the reader is gone: drop the rest
                        eof = true;
                    } else {
                        fed = end;
                    }
                }
            }
        }
        for hh in [proc, from, errs] {
            close(hh);
        }
        if to_open {
            close(to);
        }
        match code {
            _ if cancelled => End::Cancelled,
            _ if overflow => End::Overflow,
            Some(c) => End::Code(c),
            None => End::Code(E_CLOSED),
        }
    }
}

/// The fault vector of a terminal record code.
fn vector(code: i64) -> i64 {
    if (-131..=-100).contains(&code) {
        -100 - code
    } else {
        code
    }
}

/// `name: message` for stage `k`, with its number in a pipeline.
fn label(cmds: &[Cmd], k: usize, m: &[u8]) -> Vec<u8> {
    let name = &cmds[k].args[0];
    if cmds.len() > 1 {
        [
            name,
            &format!(" (stage {})", k + 1).into_bytes()[..],
            b": ",
            m,
        ]
        .concat()
    } else {
        [&name[..], b": ", m].concat()
    }
}

/// False on a failed write or when the pipe buffer would pass its bound.
fn deliver(d: Dest, data: &[u8], files: &mut [Wfile], piped: &mut Vec<u8>) -> bool {
    match d {
        Dest::Out | Dest::Err => {
            let send = if d == Dest::Out { stdout } else { stderr };
            let mut ok = true;
            for chunk in data.chunks(CHUNK) {
                shell_session::relay(chunk, |part| ok &= send(part) == 0);
                if !ok {
                    return false;
                }
            }
        }
        Dest::Pipe => {
            if piped.len() + data.len() > PIPE_MAX {
                return false;
            }
            piped.extend_from_slice(data);
        }
        Dest::File(i) => {
            let f = &mut files[i];
            if !f.failed && write(f.h, data) < 0 {
                f.failed = true;
                say(&[&f.name[..], b": write failed; the rest is dropped"].concat());
            }
            return !f.failed;
        }
    }
    true
}

/// Closes every file a redirection opened, which writes it.
fn close_all(files: &mut Vec<Wfile>) -> bool {
    let mut ok = true;
    for f in files.drain(..) {
        if close(f.h) < 0 {
            say(&[&f.name[..], b": ", why(E_IO)].concat());
            ok = false;
        }
    }
    ok
}
