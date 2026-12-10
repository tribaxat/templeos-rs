//! The modern profile's file commands, AD10 (#46, docs/AD10-Files-Contract.md): `pwd`, `ls`,
//! `find`, `cp`, `mv`, `rm` and `mkdir`, one image installed under each name, acting by the
//! name it was launched as. `cd` is the shell's built-in (AD9). Paths map onto the file
//! service as in the shell (AD9 "Version 1"): `/` is its directory, `/<p>` a project or a file,
//! `/<p>/<name>` a file of a project; a deeper path is outside what the service reaches.
//!
//! Each command writes records to standard output, a line each, and one line per error to
//! standard error, `<command>: <path>: <class>`, and exits 0, 1 when an operand failed, or 2
//! for a usage error. Every file is written through one write handle, which the kernel puts
//! on the disk at close or not at all, so a command ended at any point (the shell's cancel
//! ends it at once) leaves each file old or new, never partial.
#![no_std]
#![no_main]
extern crate alloc;

// Only `join` and `matches` are used: the rest of the shell's parser is dead code here.
#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[path = "../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use shell::expand::{join, matches};
use tos::*;

/// Bytes of a resolved path at most.
const PATH_MAX: usize = 4096;
/// A listing's bytes at most: `dir_list` gives up to 4,096 entries of each kind, each a kind
/// byte, at most 37 bytes of name and a NUL.
const LIST_MAX: usize = 2 * 4096 * 39;

type Entries = Vec<(Vec<u8>, bool)>;

struct Cmd {
    name: &'static [u8],
    cwd: &'static [u8],
    status: u32,
    out: Vec<u8>,
}

/// A path's place in the file service: its name there (empty for `/`).
type Sp = Vec<u8>;

impl Cmd {
    /// One error line, and status 1.
    fn fail(&mut self, path: &[u8], class: &str) {
        stderr(
            &[
                self.name,
                b": ",
                &escape(path),
                b": ",
                class.as_bytes(),
                b"\n",
            ]
            .concat(),
        );
        self.status = 1;
    }

    fn usage(&mut self, text: &str) -> u32 {
        stderr(&[self.name, b": usage: ", text.as_bytes(), b"\n"].concat());
        2
    }

    /// Queues one output record; written in 4 KiB messages.
    fn record(&mut self, text: &[u8]) {
        self.out.extend_from_slice(text);
        self.out.push(b'\n');
        if self.out.len() >= CHUNK {
            stdout(&self.out);
            self.out.clear();
        }
    }

    /// `path`'s name in the file service, or its error class.
    fn locate(&self, path: &[u8]) -> Result<Sp, &'static str> {
        let p = join(self.cwd, path);
        if p.len() > PATH_MAX {
            return Err("name-too-long");
        }
        let sp = p[1..].to_vec();
        if sp.iter().filter(|&&c| c == b'/').count() > 1 {
            return Err("permission-denied");
        }
        Ok(sp)
    }

    /// Whether `sp` is a directory (Some(true)), a file (Some(false)) or nothing.
    fn kind(&self, sp: &[u8]) -> Result<Option<bool>, &'static str> {
        if sp.is_empty() {
            return Ok(Some(true));
        }
        let (dir, name) = split(sp);
        match list(dir) {
            Ok(es) => Ok(es.iter().find(|e| e.0 == name).map(|e| e.1)),
            // `p/x` where `p` is a file
            Err(E_NOENT) if self.kind(dir)? == Some(false) => Err("not-a-directory"),
            Err(E_NOENT) => Ok(None),
            Err(e) => Err(class(e)),
        }
    }

    /// `kind`, reporting a missing path.
    fn exists(&mut self, op: &[u8], sp: &[u8]) -> Option<bool> {
        match self.kind(sp) {
            Ok(Some(d)) => Some(d),
            Ok(None) => {
                self.fail(op, "not-found");
                None
            }
            Err(c) => {
                self.fail(op, c);
                None
            }
        }
    }
}

/// The directory part (`` or the project) and the last name of a service path.
fn split(sp: &[u8]) -> (&[u8], &[u8]) {
    match sp.iter().rposition(|&c| c == b'/') {
        Some(i) => (&sp[..i], &sp[i + 1..]),
        None => (b"", sp),
    }
}

fn under(dir: &[u8], name: &[u8]) -> Vec<u8> {
    if dir.is_empty() {
        name.to_vec()
    } else {
        [dir, b"/", name].concat()
    }
}

/// The entries of the service's directory (`dir` empty) or a project, in byte order.
fn list(dir: &[u8]) -> Result<Entries, i64> {
    let mut buf = alloc::vec![0u8; LIST_MAX];
    let n = dir_list(dir, &mut buf);
    if n < 0 {
        return Err(n);
    }
    let mut out: Entries = buf[..n as usize]
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| (e[1..].to_vec(), e[0] == b'd'))
        .collect();
    out.sort();
    Ok(out)
}

/// The error class of a service error.
fn class(e: i64) -> &'static str {
    match e {
        E_NOENT => "not-found",
        E_EXIST => "exists",
        E_INVAL => "invalid-name",
        E_RIGHTS => "permission-denied",
        E_LIMIT => "io-error: over 64 KiB or out of resources",
        _ => "io-error",
    }
}

/// Printable ASCII and UTF-8 as they are, a backslash doubled, any other byte `\xHH`.
fn escape(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let hex = |out: &mut Vec<u8>, b: u8| {
        out.extend_from_slice(alloc::format!("\\x{b:02x}").as_bytes());
    };
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.extend_from_slice(b"\\\\"),
                c if c.is_control() && c.is_ascii() => hex(&mut out, c as u8),
                c => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        for &b in chunk.invalid() {
            hex(&mut out, b);
        }
    }
    out
}

/// Options of single letters among `allowed`, combinable, ended by `--` or the first operand;
/// the set and the operands, or the bad option.
fn opts<'a>(args: &[&'a [u8]], allowed: &[u8]) -> Result<(Vec<u8>, Vec<&'a [u8]>), u8> {
    let mut set = Vec::new();
    let mut i = 0;
    while i < args.len() && args[i].len() > 1 && args[i][0] == b'-' {
        i += 1;
        if args[i - 1] == b"--" {
            break;
        }
        for &c in &args[i - 1][1..] {
            if !allowed.contains(&c) {
                return Err(c);
            }
            set.push(c);
        }
    }
    Ok((set, args[i..].to_vec()))
}

/// The whole content of the file `sp`.
fn slurp(sp: &[u8]) -> Result<Vec<u8>, i64> {
    let h = open(sp, OPEN_READ)?;
    let mut data = alloc::vec![0u8; FILE_MAX];
    let n = read(h, &mut data);
    close(h);
    if n < 0 {
        return Err(n);
    }
    data.truncate(n as usize);
    Ok(data)
}

/// Replaces the file `sp` with `data`: on the disk at close, whole or not at all.
fn put(sp: &[u8], data: &[u8]) -> i64 {
    let h = match open(sp, OPEN_WRITE) {
        Ok(h) => h,
        Err(e) => return e,
    };
    let w = write(h, data);
    let c = close(h);
    if w < 0 { w } else { c }
}

fn pwd(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    if !args.is_empty() {
        return c.usage("pwd");
    }
    let d = escape(c.cwd);
    c.record(&d);
    0
}

fn ls(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    let Ok((set, mut ops)) = opts(args, b"ald") else {
        return c.usage("ls [-a] [-l] [-d] [PATH...]");
    };
    let (all, long, dashd) = (
        set.contains(&b'a'),
        set.contains(&b'l'),
        set.contains(&b'd'),
    );
    if ops.is_empty() {
        ops.push(b".");
    }
    let (mut dirs, mut files) = (Vec::new(), false);
    for &op in &ops {
        let Ok(sp) = c.locate(op).map_err(|cl| c.fail(op, cl)) else {
            continue;
        };
        match c.exists(op, &sp) {
            Some(true) if !dashd => dirs.push((op, sp)),
            Some(d) => {
                line(c, op, &sp, d, long);
                files = true;
            }
            None => {}
        }
    }
    let many = ops.len() > 1;
    for (k, (op, sp)) in dirs.iter().enumerate() {
        let es = match list(sp) {
            Ok(es) => es,
            Err(e) => {
                c.fail(op, class(e));
                continue;
            }
        };
        if many {
            if k > 0 || files {
                c.record(b"");
            }
            c.record(&[&escape(op)[..], b":"].concat());
        }
        for (n, d) in es {
            if all || n[0] != b'.' {
                line(c, &n, &under(sp, &n), d, long);
            }
        }
    }
    c.status
}

/// One `ls` record: the name, or with `-l` the type, size, time and name.
fn line(c: &mut Cmd, shown: &[u8], sp: &[u8], dir: bool, long: bool) {
    if !long {
        return c.record(&escape(shown));
    }
    let size = if dir {
        Ok(0)
    } else {
        slurp(sp).map(|d| d.len())
    };
    match size {
        // The file service keeps no time a command can read: `-`.
        Ok(n) => {
            let t = if dir { "d" } else { "-" };
            let rec = alloc::format!("{t} {n} - ");
            c.record(&[rec.as_bytes(), &escape(shown)].concat());
        }
        Err(e) => c.fail(shown, class(e)),
    }
}

fn find(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    const USE: &str = "find [PATH...] [-name PATTERN] [-type f|d] [-maxdepth N]";
    let starts: Vec<&[u8]> = args
        .iter()
        .copied()
        .take_while(|a| a.first() != Some(&b'-'))
        .collect();
    let mut rest = args[starts.len()..].chunks(2);
    let (mut pat, mut ty, mut max) = (None, None, usize::MAX);
    for pair in &mut rest {
        match pair {
            [b"-name", p] if !p.contains(&b'[') => pat = Some(pattern(p)),
            [b"-type", b"f"] => ty = Some(false),
            [b"-type", b"d"] => ty = Some(true),
            [b"-maxdepth", n] => match core::str::from_utf8(n).ok().and_then(|n| n.parse().ok()) {
                Some(n) => max = n,
                None => return c.usage(USE),
            },
            _ => return c.usage(USE),
        }
    }
    let starts = if starts.is_empty() {
        alloc::vec![&b"."[..]]
    } else {
        starts
    };
    for op in starts {
        let Ok(sp) = c.locate(op).map_err(|cl| c.fail(op, cl)) else {
            continue;
        };
        let Some(d) = c.exists(op, &sp) else { continue };
        let trimmed = match op.iter().rposition(|&b| b != b'/') {
            Some(i) => &op[..=i],
            None => &op[..op.len().min(1)], // `/`, `//` or an empty operand
        };
        let base = split(trimmed).1;
        let want = |n: &[u8], d: bool| {
            ty.is_none_or(|t| t == d) && pat.as_ref().is_none_or(|p| matches(p, n))
        };
        if want(if base.is_empty() { trimmed } else { base }, d) {
            c.record(&escape(op));
        }
        if !d || max == 0 {
            continue;
        }
        // The service holds directories at depth 1 only, so a walk is at most two levels.
        let prefix: Vec<u8> = if op.ends_with(b"/") {
            op.to_vec()
        } else {
            [op, b"/"].concat()
        };
        walk(c, &sp, &prefix, 1, max, &want);
    }
    c.status
}

/// Prints the entries of the directory `sp` under `prefix` in pre-order, down to `max`.
fn walk(
    c: &mut Cmd,
    sp: &[u8],
    prefix: &[u8],
    depth: usize,
    max: usize,
    want: &dyn Fn(&[u8], bool) -> bool,
) {
    let es = match list(sp) {
        Ok(es) => es,
        Err(e) => return c.fail(prefix, class(e)),
    };
    for (n, d) in es {
        let shown = [prefix, &n].concat();
        if want(&n, d) {
            c.record(&escape(&shown));
        }
        if d && depth < max {
            walk(
                c,
                &under(sp, &n),
                &[&shown[..], b"/"].concat(),
                depth + 1,
                max,
                want,
            );
        }
    }
}

/// A `find -name` pattern: `*` and `?` match, a backslash makes the next byte literal.
fn pattern(p: &[u8]) -> Vec<(u8, bool)> {
    let mut out = Vec::new();
    let mut it = p.iter();
    while let Some(&b) = it.next() {
        match b {
            b'\\' => out.extend(it.next().map(|&n| (n, false))),
            b'*' | b'?' => out.push((b, true)),
            _ => out.push((b, false)),
        }
    }
    out
}

/// `cp` and `mv`: the sources and the destination, each with its service path, and the
/// target path of each source; None after a reported error that stops the command.
struct Plan<'a> {
    srcs: Vec<(&'a [u8], Sp, bool)>,
    targets: Vec<Sp>,
}

fn plan<'a>(c: &mut Cmd, ops: &[&'a [u8]]) -> Option<Plan<'a>> {
    let (&dest, srcs) = ops.split_last()?;
    let dsp = c.locate(dest).map_err(|cl| c.fail(dest, cl)).ok()?;
    let dkind = c.kind(&dsp).map_err(|cl| c.fail(dest, cl)).ok()?;
    if srcs.len() > 1 && dkind != Some(true) {
        c.fail(dest, "not-a-directory");
        return None;
    }
    let mut p = Plan {
        srcs: Vec::new(),
        targets: Vec::new(),
    };
    for &s in srcs {
        let Ok(sp) = c.locate(s).map_err(|cl| c.fail(s, cl)) else {
            continue;
        };
        let Some(d) = c.exists(s, &sp) else { continue };
        let t = if dkind == Some(true) {
            under(&dsp, split(&sp).1)
        } else {
            dsp.clone()
        };
        p.srcs.push((s, sp, d));
        p.targets.push(t);
    }
    Some(p)
}

/// Checks before anything is written for one source: the root, the same entry, a directory
/// into itself, a directory below depth 1 (outside what the service reaches).
fn refuse(c: &mut Cmd, op: &[u8], sp: &[u8], d: bool, t: &[u8]) -> bool {
    let cl = if sp.is_empty() {
        "refused"
    } else if sp == t {
        "same-file"
    } else if d && t.starts_with(sp) && t.get(sp.len()) == Some(&b'/') {
        "into-self"
    } else if d && t.contains(&b'/') {
        "permission-denied"
    } else {
        return false;
    };
    c.fail(op, cl);
    true
}

fn cp(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    let Ok((set, ops)) = opts(args, b"rn") else {
        return c.usage("cp [-r] [-n] SOURCE... DEST");
    };
    if ops.len() < 2 {
        return c.usage("cp [-r] [-n] SOURCE... DEST");
    }
    let (rec, keep) = (set.contains(&b'r'), set.contains(&b'n'));
    let Some(p) = plan(c, &ops) else {
        return c.status;
    };
    for ((op, sp, d), t) in p.srcs.iter().zip(&p.targets) {
        if *d && !rec {
            c.fail(op, "is-a-directory");
        } else if !refuse(c, op, sp, *d, t) {
            copy(c, sp, t, *d, keep);
        }
    }
    c.status
}

/// Copies the entry `sp` to `t` under `cp`'s collision rules: a file replaces a file (kept
/// with `keep`), a directory merges into a directory.
fn copy(c: &mut Cmd, sp: &[u8], t: &[u8], dir: bool, keep: bool) {
    let shown = [b"/", t].concat();
    let tk = match c.kind(t) {
        Ok(k) => k,
        Err(cl) => return c.fail(&shown, cl),
    };
    if !dir {
        match tk {
            Some(true) => return c.fail(&shown, "is-a-directory"),
            Some(false) if keep => return,
            _ => {}
        }
        let r = slurp(sp).and_then(|data| match put(t, &data) {
            0 => Ok(()),
            e => Err(e),
        });
        if let Err(e) = r {
            c.fail(&shown, class(e));
        }
        return;
    }
    if tk == Some(false) {
        return c.fail(&shown, "not-a-directory");
    }
    if tk.is_none() {
        let r = project_create(t);
        if r != 0 {
            return c.fail(&shown, class(r));
        }
    }
    match list(sp) {
        Ok(es) => {
            for (n, d) in es {
                copy(c, &under(sp, &n), &under(t, &n), d, keep);
            }
        }
        Err(e) => c.fail(&[b"/", sp].concat(), class(e)),
    }
}

fn mv(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    let Ok((_, ops)) = opts(args, b"") else {
        return c.usage("mv SOURCE... DEST");
    };
    if ops.len() < 2 {
        return c.usage("mv SOURCE... DEST");
    }
    let Some(p) = plan(c, &ops) else {
        return c.status;
    };
    for ((op, sp, d), t) in p.srcs.iter().zip(&p.targets) {
        if refuse(c, op, sp, *d, t) {
            continue;
        }
        let shown = [b"/", &t[..]].concat();
        match (c.kind(t), d) {
            (Err(cl), _) => {
                c.fail(&shown, cl);
                continue;
            }
            (Ok(Some(true)), false) => {
                c.fail(&shown, "is-a-directory");
                continue;
            }
            (Ok(Some(false)), true) => {
                c.fail(&shown, "not-a-directory");
                continue;
            }
            _ => {}
        }
        let r = rename(sp, t);
        if r < 0 {
            c.fail(op, class(r));
        }
    }
    c.status
}

fn rm(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    let Ok((set, ops)) = opts(args, b"rf") else {
        return c.usage("rm [-r] [-f] PATH...");
    };
    if ops.is_empty() {
        return c.usage("rm [-r] [-f] PATH...");
    }
    let (rec, force) = (set.contains(&b'r'), set.contains(&b'f'));
    for op in ops {
        let Ok(sp) = c.locate(op).map_err(|cl| c.fail(op, cl)) else {
            continue;
        };
        let cwd = &c.cwd[1..];
        if sp.is_empty() || cwd == sp || (cwd.starts_with(&sp) && cwd.get(sp.len()) == Some(&b'/'))
        {
            c.fail(op, "refused");
            continue;
        }
        match c.kind(&sp) {
            Err(cl) => c.fail(op, cl),
            Ok(None) if force => {}
            Ok(None) => c.fail(op, "not-found"),
            Ok(Some(true)) if !rec => c.fail(op, "is-a-directory"),
            Ok(Some(d)) => {
                let mut ok = true;
                if d {
                    match list(&sp) {
                        Ok(es) => {
                            for (n, _) in es {
                                let r = remove(&under(&sp, &n));
                                if r < 0 {
                                    c.fail(&[op, b"/", &n].concat(), class(r));
                                    ok = false;
                                }
                            }
                        }
                        Err(e) => {
                            c.fail(op, class(e));
                            ok = false;
                        }
                    }
                }
                // A directory whose entry could not be removed stays, with that entry.
                let r = if ok { remove(&sp) } else { 0 };
                if r < 0 {
                    c.fail(op, if r == E_EXIST { "not-empty" } else { class(r) });
                }
            }
        }
    }
    c.status
}

fn mkdir(c: &mut Cmd, args: &[&[u8]]) -> u32 {
    let Ok((set, ops)) = opts(args, b"p") else {
        return c.usage("mkdir [-p] DIR...");
    };
    if ops.is_empty() {
        return c.usage("mkdir [-p] DIR...");
    }
    let parents = set.contains(&b'p');
    for op in ops {
        let Ok(sp) = c.locate(op).map_err(|cl| c.fail(op, cl)) else {
            continue;
        };
        let (dir, _) = split(&sp);
        if !dir.is_empty() {
            // A directory below depth 1 lies outside what the service reaches; nothing is made.
            let cl = match c.kind(dir) {
                Ok(None) if !parents => "not-found",
                Err(cl) => cl,
                _ => "permission-denied",
            };
            c.fail(op, cl);
            continue;
        }
        let r = project_create(&sp);
        let cl = match (r, c.kind(&sp)) {
            (0, _) => continue,
            (E_EXIST, Ok(Some(true))) if parents => continue,
            (E_EXIST, Ok(Some(false))) if parents => "not-a-directory",
            (e, _) => class(e),
        };
        c.fail(op, cl);
    }
    c.status
}

fn main() -> u32 {
    let all: Vec<&'static [u8]> = args().collect();
    let Some((&name, rest)) = all.split_first() else {
        return 2;
    };
    let mut c = Cmd {
        name,
        cwd: cwd().unwrap_or(b"/"),
        status: 0,
        out: Vec::new(),
    };
    let r = match name {
        b"pwd" => pwd(&mut c, rest),
        b"ls" => ls(&mut c, rest),
        b"find" => find(&mut c, rest),
        b"cp" => cp(&mut c, rest),
        b"mv" => mv(&mut c, rest),
        b"rm" => rm(&mut c, rest),
        b"mkdir" => mkdir(&mut c, rest),
        _ => c.usage("pwd, ls, find, cp, mv, rm or mkdir"),
    };
    stdout(&c.out);
    r
}
