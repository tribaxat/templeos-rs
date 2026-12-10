//! AD10's text commands (#47, docs/AD10-Text-Contract.md): `cat`, `grep`, `head`, `tail`,
//! `wc`, `sort`, `uniq` and `diff`, run by [`main`] over the caller's [`Io`]. The application
//! `tools/apps/text.rs` gives them the file service and the standard streams; the tests here
//! give them a fixture tree. It uses `alloc` only, so an application includes it by `#[path]`.
//!
//! Text is strict UTF-8 without NUL, split into records at LF; `cat` and `wc -c` take any
//! bytes. A record is checked whole before it is given out, so a split character needs no
//! decoder state. Cancellation is the process service's: the kernel ends the process.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Bytes of one read, and of standard output held before it is written.
pub const CHUNK: usize = 4096;
/// Raw bytes and text records of one input.
pub const INPUT_MAX: u64 = 64 << 20;
pub const RECORDS_MAX: u32 = 1 << 20;
/// Bytes of one record without its LF.
pub const PAYLOAD_MAX: usize = 64 << 10;
/// The largest `-n`, and the bytes `tail` keeps.
pub const N_MAX: u32 = 4096;
pub const TAIL_BYTES: usize = 8 << 20;
/// Raw bytes and records `sort` holds, and `diff` on each side.
pub const HELD_BYTES: u64 = 1 << 20;
pub const HELD_RECORDS: u32 = 65536;
/// Directory depth `grep -r` never reads at, entries of one directory, bytes of a path.
pub const DEPTH_MAX: usize = 256;
pub const ENTRIES_MAX: usize = 4096;
pub const PATH_MAX: usize = 4096;
/// The shell's argument bounds (docs/AD9-Shell-Contract.md), the command name included.
pub const ARGS_MAX: usize = 256;
pub const ARG_MAX: usize = 4096;
pub const ARGS_BYTES: usize = 64 << 10;

/// Why an input, a path or the run failed: its diagnostic's class and detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    NotFound,
    IsDir,
    InvalidName,
    NameTooLong,
    TooDeep,
    Read,
    Text,
    Limit,
    /// Standard output or error failed: the run stops.
    Write,
    /// A bad command line, found before any input is read: the run stops with 2.
    Usage,
}

impl Fail {
    fn text(self) -> &'static [u8] {
        match self {
            Fail::NotFound => b"not-found",
            Fail::IsDir => b"is-a-directory",
            Fail::InvalidName => b"invalid-name",
            Fail::NameTooLong => b"name-too-long",
            Fail::TooDeep => b"too-deep",
            Fail::Read => b"io-error: read",
            Fail::Text => b"io-error: invalid-text",
            Fail::Limit => b"io-error: resource-limit",
            Fail::Write => b"io-error: write",
            Fail::Usage => b"usage",
        }
    }
}

/// An input: standard input, or a file [`Io::open`] gave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Src {
    Stdin,
    File(u64),
}

/// What the commands need of their process. Paths are as the user gave them.
pub trait Io {
    /// Opens the regular file `path` to read; `IsDir` for a directory.
    fn open(&mut self, path: &[u8]) -> Result<u64, Fail>;
    /// Reads the next bytes of `src` into `buf`; 0 at its end.
    fn read(&mut self, src: Src, buf: &mut [u8]) -> Result<usize, Fail>;
    fn close(&mut self, h: u64);
    /// The directory `path` as `dir_list` gives it: a kind byte (`d` a directory), the name
    /// and a NUL each, in any order; `None` when `path` names no directory.
    fn list(&mut self, path: &[u8]) -> Result<Option<Vec<u8>>, Fail>;
    /// Writes all of `bytes` to standard output or error; false when that failed.
    fn out(&mut self, bytes: &[u8]) -> bool;
    fn err(&mut self, bytes: &[u8]) -> bool;
}

/// Splits text into records at LF and checks each before it is given out: UTF-8, no NUL, at
/// most `PAYLOAD_MAX` bytes; at most `bytes` raw bytes and `records` records in all.
pub struct Lines {
    rec: Vec<u8>,
    seen: u64,
    count: u32,
    bytes: u64,
    records: u32,
}

/// Takes each record's payload and whether an LF ended it; false stops the input.
type Each<'a> = &'a mut dyn FnMut(&[u8], bool) -> Result<bool, Fail>;

impl Lines {
    pub fn new(bytes: u64, records: u32) -> Self {
        Lines {
            rec: Vec::new(),
            seen: 0,
            count: 0,
            bytes,
            records,
        }
    }

    /// Gives `f` each record `chunk` completes; Ok(false) once `f` stopped.
    pub fn feed(&mut self, chunk: &[u8], f: Each) -> Result<bool, Fail> {
        let room = usize::try_from(self.bytes - self.seen).unwrap_or(usize::MAX);
        let over = chunk.len() > room;
        let mut rest = &chunk[..chunk.len().min(room)];
        self.seen += rest.len() as u64;
        while let Some(p) = rest.iter().position(|&c| c == b'\n') {
            if !self.record(&rest[..p], true, f)? {
                return Ok(false);
            }
            rest = &rest[p + 1..];
        }
        if self.rec.len() + rest.len() > PAYLOAD_MAX {
            return Err(Fail::Limit);
        }
        self.rec.extend_from_slice(rest);
        if over { Err(Fail::Limit) } else { Ok(true) }
    }

    /// The input ended: gives `f` the record after the last LF, if any.
    pub fn end(&mut self, f: Each) -> Result<(), Fail> {
        if !self.rec.is_empty() {
            self.record(&[], false, f)?;
        }
        Ok(())
    }

    fn record(&mut self, part: &[u8], lf: bool, f: Each) -> Result<bool, Fail> {
        if self.rec.len() + part.len() > PAYLOAD_MAX || self.count == self.records {
            return Err(Fail::Limit);
        }
        self.count += 1;
        let payload: &[u8] = if self.rec.is_empty() {
            part
        } else {
            self.rec.extend_from_slice(part);
            &self.rec
        };
        if payload.contains(&0) || core::str::from_utf8(payload).is_err() {
            return Err(Fail::Text);
        }
        let r = f(payload, lf);
        self.rec.clear();
        r
    }
}

/// Appends `name` as diagnostics and `grep` prefixes show it (the Files contract): valid
/// UTF-8 stays, `\` doubles, and control bytes and bytes outside UTF-8 become `\xhh`.
pub fn display(name: &[u8], out: &mut Vec<u8>) {
    let hex = |b: u8, out: &mut Vec<u8>| {
        let d = b"0123456789abcdef";
        out.extend_from_slice(&[b'\\', b'x', d[b as usize >> 4], d[b as usize & 15]]);
    };
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.extend_from_slice(b"\\\\"),
                c if (c as u32) < 0x20 || c == '\x7f' => hex(c as u8, out),
                c => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        for &b in chunk.invalid() {
            hex(b, out);
        }
    }
}

fn push_dec(out: &mut Vec<u8>, v: u64) {
    if v >= 10 {
        push_dec(out, v / 10);
    }
    out.push(b'0' + (v % 10) as u8);
}

fn nl(lf: bool) -> &'static [u8] {
    if lf { b"\n" } else { b"" }
}

struct Run<'a, I: Io> {
    io: &'a mut I,
    cmd: &'a [u8],
    out: Vec<u8>,
    failed: bool,
}

impl<I: Io> Run<'_, I> {
    fn emit(&mut self, parts: &[&[u8]]) -> Result<(), Fail> {
        for p in parts {
            self.out.extend_from_slice(p);
        }
        if self.out.len() >= CHUNK {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Fail> {
        let ok = self.out.is_empty() || self.io.out(&self.out);
        self.out.clear();
        if ok { Ok(()) } else { Err(Fail::Write) }
    }

    fn diag(&mut self, path: &[u8], f: Fail) -> bool {
        let mut d = Vec::new();
        display(self.cmd, &mut d);
        d.extend_from_slice(b": ");
        display(path, &mut d);
        d.extend_from_slice(&[b": ", f.text(), b"\n"].concat());
        self.io.err(&d)
    }

    /// Reports that `path` failed and goes on; standard output first gets what came before.
    fn fail(&mut self, path: &[u8], f: Fail) -> Result<(), Fail> {
        if f == Fail::Write || f == Fail::Usage {
            return Err(f);
        }
        self.failed = true;
        self.flush()?;
        if self.diag(path, f) {
            Ok(())
        } else {
            Err(Fail::Write)
        }
    }

    fn status(&self, s: u32) -> u32 {
        if self.failed { 1 } else { s }
    }

    /// Runs `f` on the input `operand` names (`-` is standard input) and reports its failure.
    fn input(
        &mut self,
        operand: &[u8],
        f: impl FnOnce(&mut Self, Src) -> Result<(), Fail>,
    ) -> Result<(), Fail> {
        let src = if operand == b"-" {
            Ok(Src::Stdin)
        } else {
            self.io.open(operand).map(Src::File)
        };
        let r = src.and_then(|src| {
            let r = f(self, src);
            if let Src::File(h) = src {
                self.io.close(h);
            }
            r
        });
        match r {
            Err(e) => self.fail(operand, e),
            Ok(()) => Ok(()),
        }
    }

    /// Gives `f` each record of `src` until its end or until `f` stops.
    fn records(
        &mut self,
        src: Src,
        lines: &mut Lines,
        mut f: impl FnMut(&mut Self, &[u8], bool) -> Result<bool, Fail>,
    ) -> Result<(), Fail> {
        let mut buf = [0u8; CHUNK];
        loop {
            // What came before is written before a read waits, so a typed line comes back.
            self.flush()?;
            let n = self.io.read(src, &mut buf)?.min(CHUNK);
            if n == 0 {
                return lines.end(&mut |p, lf| f(self, p, lf));
            }
            if !lines.feed(&buf[..n], &mut |p, lf| f(self, p, lf))? {
                return Ok(());
            }
        }
    }

    /// Gives `f` the bytes of `src`, at most `INPUT_MAX` of them.
    fn bytes(
        &mut self,
        src: Src,
        mut f: impl FnMut(&mut Self, &[u8]) -> Result<(), Fail>,
    ) -> Result<(), Fail> {
        let mut buf = [0u8; CHUNK];
        let mut seen = 0u64;
        loop {
            self.flush()?;
            let n = self.io.read(src, &mut buf)?.min(CHUNK);
            if n == 0 {
                return Ok(());
            }
            let take = (INPUT_MAX - seen).min(n as u64) as usize;
            f(self, &buf[..take])?;
            seen += take as u64;
            if take < n {
                return Err(Fail::Limit);
            }
        }
    }
}

/// Splits `a` (the arguments after the command's name) into the option letters given, the
/// value of the letter `value` (the next argument) and the operands. Options are bundled
/// single letters, each at most once, before the operands; `--` ends them.
type Parsed<'a, 'b> = (Vec<u8>, Option<&'a [u8]>, &'b [&'a [u8]]);
fn options<'a, 'b>(
    a: &'b [&'a [u8]],
    letters: &[u8],
    value: Option<u8>,
) -> Result<Parsed<'a, 'b>, Fail> {
    let (mut seen, mut val, mut i) = (Vec::new(), None, 0);
    while let Some(&arg) = a.get(i) {
        if arg == b"--" {
            i += 1;
            break;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            break;
        }
        i += 1;
        for (k, &c) in arg[1..].iter().enumerate() {
            if !letters.contains(&c) || seen.contains(&c) {
                return Err(Fail::Usage);
            }
            seen.push(c);
            if Some(c) == value {
                // The value is the next argument, never the rest of the bundle.
                if k + 2 != arg.len() {
                    return Err(Fail::Usage);
                }
                val = Some(*a.get(i).ok_or(Fail::Usage)?);
                i += 1;
            }
        }
    }
    Ok((seen, val, &a[i..]))
}

/// The input operands of `cat`, `grep`: standard input when there are none, `-` at most once.
fn inputs<'a>(ops: &[&'a [u8]]) -> Result<Vec<&'a [u8]>, Fail> {
    if ops.iter().filter(|&&o| o == b"-").count() > 1 {
        return Err(Fail::Usage);
    }
    Ok(if ops.is_empty() {
        Vec::from([&b"-"[..]])
    } else {
        ops.to_vec()
    })
}

/// The single optional input operand of the other commands.
fn one<'a>(ops: &[&'a [u8]]) -> Result<&'a [u8], Fail> {
    match ops {
        [] => Ok(b"-"),
        [o] => Ok(o),
        _ => Err(Fail::Usage),
    }
}

/// `-n`'s value: decimal digits, leading zeroes allowed, at most `N_MAX`.
fn count(v: &[u8]) -> Result<u32, Fail> {
    let n = v.iter().try_fold(0u32, |n, &d| {
        let d = d.is_ascii_digit().then(|| u32::from(d - b'0'))?;
        n.checked_mul(10)?.checked_add(d)
    });
    n.filter(|&n| !v.is_empty() && n <= N_MAX)
        .ok_or(Fail::Usage)
}

/// Runs the command `args[0]` with its arguments; its exit status.
pub fn main<I: Io>(io: &mut I, args: &[&[u8]]) -> u32 {
    let cmd = args.first().copied().unwrap_or(b"-");
    let mut run = Run {
        io,
        cmd,
        out: Vec::new(),
        failed: false,
    };
    let fits = args.len() <= ARGS_MAX
        && args.iter().all(|a| a.len() <= ARG_MAX)
        && args.iter().map(|a| a.len() + 1).sum::<usize>() <= ARGS_BYTES;
    let a = &args[args.len().min(1)..];
    let r = match cmd {
        _ if !fits => Err(Fail::Usage),
        b"cat" => cat(&mut run, a),
        b"grep" => grep(&mut run, a),
        b"head" => head(&mut run, a, false),
        b"tail" => head(&mut run, a, true),
        b"wc" => wc(&mut run, a),
        b"sort" => sort(&mut run, a),
        b"uniq" => uniq(&mut run, a),
        b"diff" => diff(&mut run, a),
        _ => Err(Fail::Usage),
    };
    match r.and_then(|s| run.flush().map(|()| s)) {
        Ok(s) => s,
        Err(f) => {
            run.out.clear();
            run.diag(b"-", f);
            if f == Fail::Usage { 2 } else { 1 }
        }
    }
}

fn cat<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (_, _, ops) = options(a, b"", None)?;
    for op in inputs(ops)? {
        run.input(op, |run, src| run.bytes(src, |run, b| run.emit(&[b])))?;
    }
    Ok(run.status(0))
}

struct Grep<'a> {
    pat: &'a [u8],
    fold: bool,
    num: bool,
    matched: bool,
}

impl Grep<'_> {
    /// Literal search, ASCII letters folded with `-i`. shortcut: compares at every offset,
    /// at most 64 KiB by 4 KiB per record; a two-way search if long patterns get slow.
    fn hit(&self, hay: &[u8]) -> bool {
        let p = self.pat;
        p.is_empty()
            || hay.windows(p.len()).any(|w| {
                if self.fold {
                    w.eq_ignore_ascii_case(p)
                } else {
                    w == p
                }
            })
    }

    /// Writes the matching records of `src`, after `name:` when there is a name.
    fn search<I: Io>(
        &mut self,
        run: &mut Run<I>,
        src: Src,
        name: Option<&[u8]>,
    ) -> Result<(), Fail> {
        let mut head = Vec::new();
        if let Some(n) = name {
            display(n, &mut head);
            head.push(b':');
        }
        let mut line = 0u64;
        let mut lines = Lines::new(INPUT_MAX, RECORDS_MAX);
        run.records(src, &mut lines, |run, p, lf| {
            line += 1;
            if self.hit(p) {
                self.matched = true;
                run.out.extend_from_slice(&head);
                if self.num {
                    push_dec(&mut run.out, line);
                    run.out.push(b':');
                }
                run.emit(&[p, nl(lf)])?;
            }
            Ok(true)
        })
    }

    /// `grep -r` at `path`: a file, or a directory's entries in byte order, depth first.
    /// `dir` is what the parent's listing says `path` is, `None` for an operand.
    fn walk<I: Io>(
        &mut self,
        run: &mut Run<I>,
        path: &mut Vec<u8>,
        dir: Option<bool>,
        depth: usize,
    ) -> Result<(), Fail> {
        let listing = match dir {
            Some(false) => None,
            _ if depth >= DEPTH_MAX => return run.fail(path, Fail::TooDeep),
            _ => match run.io.list(path) {
                Ok(l) => l,
                Err(e) => return run.fail(path, e),
            },
        };
        let Some(listing) = listing else {
            let p = path.clone();
            return run.input(&p, |run, src| self.search(run, src, Some(&p)));
        };
        let named = listing.split(|&c| c == 0).filter(|e| e.len() > 1);
        if named.clone().nth(ENTRIES_MAX).is_some() {
            return run.fail(path, Fail::Limit);
        }
        let mut entries: Vec<(&[u8], bool)> = named.map(|e| (&e[1..], e[0] == b'd')).collect();
        entries.sort_unstable();
        let base = path.len();
        for (name, d) in entries {
            if path.last() != Some(&b'/') {
                path.push(b'/');
            }
            path.extend_from_slice(name);
            if path.len() > PATH_MAX {
                run.fail(path, Fail::NameTooLong)?;
            } else {
                self.walk(run, path, Some(d), depth + 1)?;
            }
            path.truncate(base);
        }
        Ok(())
    }
}

fn grep<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (flags, _, ops) = options(a, b"rin", None)?;
    let (&pat, ops) = ops.split_first().ok_or(Fail::Usage)?;
    if pat.contains(&b'\n') || pat.contains(&0) || core::str::from_utf8(pat).is_err() {
        return Err(Fail::Usage);
    }
    let recursive = flags.contains(&b'r');
    let ops = if !recursive {
        inputs(ops)?
    } else if ops.is_empty() || ops.contains(&&b"-"[..]) {
        return Err(Fail::Usage);
    } else {
        ops.to_vec()
    };
    let named = recursive || ops.len() > 1;
    let mut g = Grep {
        pat,
        fold: flags.contains(&b'i'),
        num: flags.contains(&b'n'),
        matched: false,
    };
    for op in ops {
        if recursive {
            g.walk(run, &mut op.to_vec(), None, 0)?;
        } else {
            run.input(op, |run, src| g.search(run, src, named.then_some(op)))?;
        }
    }
    Ok(run.status(if g.matched { 0 } else { 1 }))
}

/// `head` and `tail`.
fn head<I: Io>(run: &mut Run<I>, a: &[&[u8]], tail: bool) -> Result<u32, Fail> {
    let (_, n, ops) = options(a, b"n", Some(b'n'))?;
    let n = n.map_or(Ok(10), count)? as usize;
    let op = one(ops)?;
    run.input(op, |run, src| {
        let mut lines = Lines::new(INPUT_MAX, RECORDS_MAX);
        if n == 0 {
            Ok(()) // opened, so a missing file still fails, but not read
        } else if !tail {
            let mut left = n;
            run.records(src, &mut lines, |run, p, lf| {
                run.emit(&[p, nl(lf)])?;
                left -= 1;
                Ok(left > 0)
            })
        } else {
            // The last n records, their LFs included, in one buffer.
            let (mut data, mut lens) = (VecDeque::new(), VecDeque::new());
            run.records(src, &mut lines, |_, p, lf| {
                let len = p.len() + usize::from(lf);
                // Doubling, but never past what the bound can hold, so 8 MiB stays 8 MiB.
                let (old, cap) = (data.len(), TAIL_BYTES + PAYLOAD_MAX + 1);
                if old + len > data.capacity() {
                    let want = (2 * old).clamp(old + len, cap.max(old + len));
                    data.try_reserve_exact(want - old)
                        .map_err(|_| Fail::Limit)?;
                }
                data.extend(p);
                data.extend(nl(lf));
                lens.push_back(len);
                if lens.len() > n {
                    let old = lens.pop_front().unwrap_or(0);
                    data.drain(..old);
                }
                if data.len() > TAIL_BYTES {
                    Err(Fail::Limit)
                } else {
                    Ok(true)
                }
            })?;
            let (x, y) = data.as_slices();
            for c in x.chunks(CHUNK).chain(y.chunks(CHUNK)) {
                run.emit(&[c])?;
            }
            Ok(())
        }
    })?;
    Ok(run.status(0))
}

fn wc<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (flags, _, ops) = options(a, b"lwc", None)?;
    if flags.len() > 1 {
        return Err(Fail::Usage);
    }
    let op = one(ops)?;
    run.input(op, |run, src| {
        let (mut l, mut w, mut c) = (0u64, 0u64, 0u64);
        if flags == b"c" {
            run.bytes(src, |_, b| {
                c += b.len() as u64;
                Ok(())
            })?;
        } else {
            let mut lines = Lines::new(INPUT_MAX, RECORDS_MAX);
            run.records(src, &mut lines, |_, p, lf| {
                let ws = |b: &u8| b"\t\n\x0B\x0C\r ".contains(b);
                l += u64::from(lf);
                w += p.split(ws).filter(|w| !w.is_empty()).count() as u64;
                c += (p.len() + usize::from(lf)) as u64;
                Ok(true)
            })?;
        }
        let mut o = Vec::new();
        for (f, v) in [(b'l', l), (b'w', w), (b'c', c)] {
            if flags.is_empty() || flags == [f] {
                if !o.is_empty() {
                    o.push(b' ');
                }
                push_dec(&mut o, v);
            }
        }
        o.push(b'\n');
        run.emit(&[&o])
    })?;
    Ok(run.status(0))
}

/// The input `src` whole, each record checked, within `HELD_BYTES` and `HELD_RECORDS`; with
/// `at`, also where each payload starts and its length.
fn hold<I: Io>(
    run: &mut Run<I>,
    src: Src,
    mut at: Option<&mut Vec<(usize, usize)>>,
) -> Result<Vec<u8>, Fail> {
    let mut data = Vec::new();
    let mut lines = Lines::new(HELD_BYTES, HELD_RECORDS);
    run.records(src, &mut lines, |_, p, lf| {
        data.try_reserve(p.len() + 1).map_err(|_| Fail::Limit)?;
        if let Some(at) = at.as_deref_mut() {
            at.try_reserve(1).map_err(|_| Fail::Limit)?;
            at.push((data.len(), p.len()));
        }
        data.extend_from_slice(p);
        data.extend_from_slice(nl(lf));
        Ok(true)
    })?;
    Ok(data)
}

fn sort<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (_, _, ops) = options(a, b"", None)?;
    let op = one(ops)?;
    run.input(op, |run, src| {
        let mut at = Vec::new();
        let data = hold(run, src, Some(&mut at))?;
        at.sort_unstable_by(|&(s, l), &(t, m)| data[s..s + l].cmp(&data[t..t + m]));
        for (s, l) in at {
            run.emit(&[&data[s..s + l], b"\n"])?;
        }
        Ok(())
    })?;
    Ok(run.status(0))
}

fn uniq<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (_, _, ops) = options(a, b"", None)?;
    let op = one(ops)?;
    run.input(op, |run, src| {
        let mut prev: Option<Vec<u8>> = None;
        let mut lines = Lines::new(INPUT_MAX, RECORDS_MAX);
        run.records(src, &mut lines, |run, p, lf| {
            if prev.as_deref() != Some(p) {
                run.emit(&[p, nl(lf)])?;
                let v = prev.get_or_insert_with(Vec::new);
                v.clear();
                v.extend_from_slice(p);
            }
            Ok(true)
        })
    })?;
    Ok(run.status(0))
}

fn diff<I: Io>(run: &mut Run<I>, a: &[&[u8]]) -> Result<u32, Fail> {
    let (_, _, ops) = options(a, b"", None)?;
    if ops.len() != 2 || ops.iter().all(|&o| o == b"-") {
        return Err(Fail::Usage);
    }
    let mut sides = [None, None];
    for (side, op) in sides.iter_mut().zip(ops) {
        run.input(op, |run, src| {
            *side = Some(hold(run, src, None)?);
            Ok(())
        })?;
    }
    match sides {
        [Some(l), Some(r)] if l != r => {
            run.emit(&[b"files differ\n"])?;
            Ok(1)
        }
        _ => Ok(run.status(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::vec;

    /// A fixture tree, standard input in reads of at most `step` bytes, and both outputs.
    struct Fix {
        files: BTreeMap<Vec<u8>, Vec<u8>>,
        dirs: BTreeMap<Vec<u8>, Vec<u8>>,
        stdin: Vec<u8>,
        pos: usize,
        step: usize,
        /// Standard input fails instead of ending.
        stdin_fails: bool,
        open: Vec<(Vec<u8>, usize)>,
        out: Vec<u8>,
        /// Standard output takes this many bytes, then fails.
        out_cap: usize,
        err: Vec<u8>,
        reads: usize,
    }

    impl Io for Fix {
        fn open(&mut self, path: &[u8]) -> Result<u64, Fail> {
            if self.dirs.contains_key(path) {
                return Err(Fail::IsDir);
            }
            let data = self.files.get(path).ok_or(Fail::NotFound)?.clone();
            self.open.push((data, 0));
            Ok(self.open.len() as u64 - 1)
        }
        fn read(&mut self, src: Src, buf: &mut [u8]) -> Result<usize, Fail> {
            self.reads += 1;
            let (data, pos, step) = match src {
                Src::Stdin => (&self.stdin, &mut self.pos, self.step),
                Src::File(h) => {
                    let (d, p) = &mut self.open[h as usize];
                    (&*d, p, usize::MAX)
                }
            };
            if data == b"\xEE closed" {
                return Err(Fail::Read);
            }
            let n = (data.len() - *pos).min(buf.len()).min(step);
            buf[..n].copy_from_slice(&data[*pos..*pos + n]);
            *pos += n;
            if n == 0 && src == Src::Stdin && self.stdin_fails {
                return Err(Fail::Read);
            }
            Ok(n)
        }
        fn close(&mut self, _: u64) {}
        fn list(&mut self, path: &[u8]) -> Result<Option<Vec<u8>>, Fail> {
            Ok(self
                .dirs
                .get(path.strip_suffix(b"/").unwrap_or(path))
                .cloned())
        }
        fn out(&mut self, bytes: &[u8]) -> bool {
            let n = bytes.len().min(self.out_cap - self.out.len());
            self.out.extend_from_slice(&bytes[..n]);
            n == bytes.len()
        }
        fn err(&mut self, bytes: &[u8]) -> bool {
            self.err.extend_from_slice(bytes);
            true
        }
    }

    fn fix(stdin: &[u8]) -> Fix {
        let files: [(&[u8], &[u8]); 15] = [
            (b"empty", b""),
            (
                b"notes.txt",
                b"error z\nok\nerror a\nerror z\nERROR b\nerror a",
            ),
            (b"file with spaces.txt", b"a\n\nb\na"),
            (b"bad", b"ok\n\xFF\n"),
            (b"bom", b"\xEF\xBB\xBFx\n"),
            (b"closed", b"\xEE closed"),
            (b"x", b"x"),
            (b"xn", b"x\n"),
            (b"tree/.hidden", b"hit\n"),
            (b"tree/a.txt", b"no\nhit A\n"),
            (b"tree/sub/b space.txt", b"HIT B\nhit B"),
            (b"good", b"x\n"),
            (b"q/a\nb", b"hit\n"),
            (b"r/\xFF", b"hit\n"),
            (b"d/z.txt", b"x\n"),
        ];
        let dirs: [(&[u8], &[u8]); 4] = [
            (b"tree", b"dsub\0fa.txt\0f.hidden\0"),
            (b"tree/sub", b"fb space.txt\0"),
            (b"q", b"fa\nb\0"),
            (b"r", b"f\xFF\0"),
        ];
        Fix {
            files: files
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
            dirs: dirs.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect(),
            stdin: stdin.to_vec(),
            pos: 0,
            step: CHUNK,
            stdin_fails: false,
            open: Vec::new(),
            out: Vec::new(),
            out_cap: usize::MAX,
            err: Vec::new(),
            reads: 0,
        }
    }

    fn go(f: &mut Fix, argv: &[&[u8]]) -> (Vec<u8>, Vec<u8>, u32) {
        let s = main(f, argv);
        (f.out.clone(), f.err.clone(), s)
    }

    fn run(argv: &[&str], stdin: &[u8]) -> (Vec<u8>, Vec<u8>, u32) {
        let a: Vec<&[u8]> = argv.iter().map(|a| a.as_bytes()).collect();
        go(&mut fix(stdin), &a)
    }

    type Vector<'a> = (&'a str, &'a [&'a str], &'a [u8], &'a [u8], u32, &'a [u8]);

    fn check(vectors: &[Vector]) {
        for &(id, argv, stdin, out, status, err) in vectors {
            let got = run(argv, stdin);
            assert_eq!(got, (out.to_vec(), err.to_vec(), status), "{id} {argv:?}");
        }
    }

    const NOTES: &[u8] = b"error z\nok\nerror a\nerror z\nERROR b\nerror a";
    const UTF8: &[u8] = b"\xC3\xA9 A\n\xC3\x89 a\n";

    /// The contract's ordinary and text-policy vectors; T43's split read is `split_reads`.
    #[test]
    fn text_vectors() {
        check(&[
            ("T01", &["cat"], b"", b"", 0, b""),
            (
                "T02",
                &["cat", "file with spaces.txt", "empty"],
                b"",
                b"a\n\nb\na",
                0,
                b"",
            ),
            ("T03", &["cat"], b"ok\n\xFF\n", b"ok\n\xFF\n", 0, b""),
            (
                "T04",
                &["cat", "empty", "missing"],
                b"",
                b"",
                1,
                b"cat: missing: not-found\n",
            ),
            (
                "T05",
                &["grep", "error"],
                NOTES,
                b"error z\nerror a\nerror z\nerror a",
                0,
                b"",
            ),
            (
                "T06",
                &["grep", "-n", "-i", "error"],
                NOTES,
                b"1:error z\n3:error a\n4:error z\n5:ERROR b\n6:error a",
                0,
                b"",
            ),
            ("T07", &["grep", "absent"], NOTES, b"", 1, b""),
            ("T08", &["grep", ""], b"", b"", 1, b""),
            (
                "T09",
                &["grep", "-n", ""],
                b"a\n\nb\na",
                b"1:a\n2:\n3:b\n4:a",
                0,
                b"",
            ),
            ("T10", &["grep", "."], b"a.b\naxb\n", b"a.b\n", 0, b""),
            ("T11", &["grep", "-i", "A"], UTF8, UTF8, 0, b""),
            ("T12", &["grep", "-i", "é"], UTF8, b"\xC3\xA9 A\n", 0, b""),
            (
                "T13",
                &["grep", "ok"],
                b"ok\n\xFF\n",
                b"ok\n",
                1,
                b"grep: -: io-error: invalid-text\n",
            ),
            (
                "T14",
                &["grep", "a"],
                b"a\x00b\n",
                b"",
                1,
                b"grep: -: io-error: invalid-text\n",
            ),
            ("T15", &["head", "-n", "1"], b"ok\n\xFF\n", b"ok\n", 0, b""),
            (
                "T16",
                &["head", "-n", "9"],
                b"a\n\nb\na",
                b"a\n\nb\na",
                0,
                b"",
            ),
            ("T17", &["tail", "-n", "2"], b"a\n\nb\na", b"b\na", 0, b""),
            ("T18", &["head", "-n", "0"], b"ok\n\xFF\n", b"", 0, b""),
            (
                "T19",
                &["tail", "-n", "0", "missing"],
                b"",
                b"",
                1,
                b"tail: missing: not-found\n",
            ),
            ("T20", &["wc"], b"a\tb\r\nc", b"1 3 6\n", 0, b""),
            ("T21", &["wc", "-l"], b"last", b"0\n", 0, b""),
            ("T22", &["wc", "-c"], b"a\x00b\n", b"4\n", 0, b""),
            ("T23", &["wc"], b"", b"0 0 0\n", 0, b""),
            ("T24", &["wc", "-w"], b"a\xC2\xA0b", b"1\n", 0, b""),
            (
                "T25",
                &["sort"],
                b"b\n\nA\na\n\xC3\xA9\naa\n",
                b"\nA\na\naa\nb\n\xC3\xA9\n",
                0,
                b"",
            ),
            ("T26", &["sort"], b"x\r\nx\nx\r", b"x\nx\r\nx\r\n", 0, b""),
            ("T27", &["sort"], b"b\na", b"a\nb\n", 0, b""),
            ("T28", &["uniq"], b"a\na\nb\na", b"a\nb\na", 0, b""),
            ("T29", &["uniq"], b"a\na", b"a\n", 0, b""),
            ("T30", &["diff", "empty", "empty"], b"", b"", 0, b""),
            (
                "T31",
                &["diff", "-", "empty"],
                b"\n",
                b"files differ\n",
                1,
                b"",
            ),
            (
                "T32",
                &["diff", "-", "bom"],
                b"x\n",
                b"files differ\n",
                1,
                b"",
            ),
            (
                "T33",
                &["diff", "-", "bad"],
                b"different\n",
                b"",
                1,
                b"diff: bad: io-error: invalid-text\n",
            ),
            (
                "T34",
                &["tail"],
                b"\xC3",
                b"",
                1,
                b"tail: -: io-error: invalid-text\n",
            ),
            (
                "T35",
                &["grep", "x"],
                b"\xEF\xBB\xBFx\n",
                b"\xEF\xBB\xBFx\n",
                0,
                b"",
            ),
            (
                "T36",
                &["grep", "-n", "a", "file with spaces.txt", "empty"],
                b"",
                b"file with spaces.txt:1:a\nfile with spaces.txt:4:a",
                0,
                b"",
            ),
            ("T37", &["diff", "-", "empty"], b"", b"", 0, b""),
            ("T38", &["wc", "-c"], UTF8, b"10\n", 0, b""),
            (
                "T39",
                &["wc", "-l"],
                b"ok\n\xFF\n",
                b"",
                1,
                b"wc: -: io-error: invalid-text\n",
            ),
            ("T40", &["grep", "x"], b"xx\nx", b"xx\nx", 0, b""),
            (
                "T41",
                &["sort"],
                b"ok\n\xFF\n",
                b"",
                1,
                b"sort: -: io-error: invalid-text\n",
            ),
            (
                "T42",
                &["uniq"],
                b"ok\n\xFF\n",
                b"ok\n",
                1,
                b"uniq: -: io-error: invalid-text\n",
            ),
            // The contract's extra vectors: empty input, default counts, a missing final LF.
            ("head empty", &["head"], b"", b"", 0, b""),
            ("tail empty", &["tail"], b"", b"", 0, b""),
            ("sort empty", &["sort"], b"", b"", 0, b""),
            ("uniq empty", &["uniq"], b"", b"", 0, b""),
            (
                "diff x x\\n",
                &["diff", "x", "xn"],
                b"",
                b"files differ\n",
                1,
                b"",
            ),
            ("diff x x", &["diff", "-", "x"], b"x", b"", 0, b""),
        ]);
        let eleven = b"x\n".repeat(11);
        for cmd in ["head", "tail"] {
            assert_eq!(
                run(&[cmd], &eleven),
                (b"x\n".repeat(10), vec![], 0),
                "{cmd}"
            );
        }
    }

    /// T43: a character split across reads, and every vector's input one byte a read.
    #[test]
    fn split_reads() {
        let mut f = fix(b"\xC3\xA9\n");
        f.step = 1;
        assert_eq!(
            go(&mut f, &[b"grep", "é".as_bytes()]),
            (b"\xC3\xA9\n".to_vec(), vec![], 0)
        );
        let mut f = fix(NOTES);
        f.step = 1;
        assert_eq!(
            go(&mut f, &[b"sort"]).0,
            b"ERROR b\nerror a\nerror a\nerror z\nerror z\nok\n"
        );
    }

    /// The traversal and argument vectors. The file service has no symbolic links and no
    /// permissions, so R02, R12 and R18's link have no case here.
    #[test]
    fn traversal_and_argument_vectors() {
        check(&[
            (
                "R01",
                &["grep", "-r", "-i", "-n", "hit", "tree"],
                b"",
                b"tree/.hidden:1:hit\ntree/a.txt:2:hit A\ntree/sub/b space.txt:1:HIT B\ntree/sub/b space.txt:2:hit B",
                0,
                b"",
            ),
            ("R03", &["grep", "hit", "tree"], b"", b"", 1, b"grep: tree: is-a-directory\n"),
            ("R04", &["grep", "-r", "hit"], b"", b"", 2, b"grep: -: usage\n"),
            ("R05", &["grep", "-r", "hit", "-"], b"", b"", 2, b"grep: -: usage\n"),
            ("R06", &["head", "-n", "-1"], b"", b"", 2, b"head: -: usage\n"),
            ("R06b", &["head", "-n", "4097"], b"", b"", 2, b"head: -: usage\n"),
            ("R07", &["wc", "-l", "-c"], b"", b"", 2, b"wc: -: usage\n"),
            ("R07b", &["wc", "-lc"], b"", b"", 2, b"wc: -: usage\n"),
            ("R08", &["diff", "-", "-"], b"", b"", 2, b"diff: -: usage\n"),
            ("R09", &["grep", "-E", "x"], b"", b"", 2, b"grep: -: usage\n"),
            ("R10", &["grep", "--", "-x"], b"-x\nx\n", b"-x\n", 0, b""),
            ("R11", &["cat", "-", "-"], b"", b"", 2, b"cat: -: usage\n"),
            ("R13", &["cat", "closed"], b"", b"", 1, b"cat: closed: io-error: read\n"),
            ("R14", &["grep", "-in", "hit"], b"HIT\nhit", b"1:HIT\n2:hit", 0, b""),
            (
                "R15",
                &["cat", "missing", "file with spaces.txt", "missing2", "bom"],
                b"",
                b"a\n\nb\na\xEF\xBB\xBFx\n",
                1,
                b"cat: missing: not-found\ncat: missing2: not-found\n",
            ),
            (
                "R16",
                &["grep", "-n", "ok", "bad", "missing", "notes.txt"],
                b"",
                b"bad:1:ok\nnotes.txt:2:ok\n",
                1,
                b"grep: bad: io-error: invalid-text\ngrep: missing: not-found\n",
            ),
            (
                "R17",
                &["diff", "missing", "missing2"],
                b"",
                b"",
                1,
                b"diff: missing: not-found\ndiff: missing2: not-found\n",
            ),
            (
                "R18 without the link",
                &["grep", "-r", "hit", "tree", "tree/a.txt"],
                b"",
                b"tree/.hidden:hit\ntree/a.txt:hit A\ntree/sub/b space.txt:hit Btree/a.txt:hit A\n",
                0,
                b"",
            ),
            ("escaped LF", &["grep", "-r", "hit", "q"], b"", b"q/a\\x0ab:hit\n", 0, b""),
            ("escaped byte", &["grep", "-r", "hit", "r"], b"", b"r/\\xff:hit\n", 0, b""),
            ("trailing /", &["grep", "-r", "A", "tree/"], b"", b"tree/a.txt:hit A\n", 0, b""),
            ("unknown command", &["nope"], b"", b"", 2, b"nope: -: usage\n"),
            ("escaped command", &["a\tb"], b"", b"", 2, b"a\\x09b: -: usage\n"),
            ("-n bundled", &["head", "-n5"], b"", b"", 2, b"head: -: usage\n"),
            ("-n twice", &["head", "-n", "1", "-n", "1"], b"", b"", 2, b"head: -: usage\n"),
            ("-n 0004096", &["head", "-n", "0004096"], b"a\n", b"a\n", 0, b""),
            ("-n no value", &["tail", "-n"], b"", b"", 2, b"tail: -: usage\n"),
            ("two files", &["sort", "x", "x"], b"", b"", 2, b"sort: -: usage\n"),
            ("diff one", &["diff", "x"], b"", b"", 2, b"diff: -: usage\n"),
            ("grep no pattern", &["grep"], b"", b"", 2, b"grep: -: usage\n"),
            ("grep pattern LF", &["grep", "a\nb"], b"", b"", 2, b"grep: -: usage\n"),
            ("cat -x", &["cat", "-x"], b"", b"", 2, b"cat: -: usage\n"),
            ("cat -- -", &["cat", "--", "-"], b"in", b"in", 0, b""),
            ("head -n 0 missing", &["head", "-n", "0", "missing"], b"", b"", 1, b"head: missing: not-found\n"),
            ("is a directory", &["cat", "tree"], b"", b"", 1, b"cat: tree: is-a-directory\n"),
            ("-r file root", &["grep", "-r", "o", "bad"], b"", b"bad:ok\n", 1, b"grep: bad: io-error: invalid-text\n"),
            ("-r missing", &["grep", "-r", "o", "missing"], b"", b"", 1, b"grep: missing: not-found\n"),
        ]);
        let mut f = fix(b"");
        f.files.insert(b"tree/z".to_vec(), b"\xEE closed".to_vec());
        f.files.insert(b"tree/zz".to_vec(), b"hit\n".to_vec());
        f.dirs.insert(
            b"tree".to_vec(),
            b"dsub\0fa.txt\0f.hidden\0fz\0fzz\0".to_vec(),
        );
        let (out, err, s) = go(&mut f, &[b"grep", b"-r", b"-i", b"-n", b"hit", b"tree"]);
        assert!(out.ends_with(b"2:hit Btree/zz:1:hit\n"), "{out:?}");
        assert_eq!((err, s), (b"grep: tree/z: io-error: read\n".to_vec(), 1));
        // A head that has its records reads no further; head -n 0 does not read.
        let mut f = fix(&b"x\n".repeat(10_000));
        assert_eq!(go(&mut f, &[b"head", b"-n", b"2"]).0, b"x\nx\n");
        assert_eq!(f.reads, 1);
        let mut f = fix(b"x\n");
        go(&mut f, &[b"head", b"-n", b"0"]);
        assert_eq!(f.reads, 0);
    }

    /// B18: the shell's argument bounds, for a caller that is not the shell.
    #[test]
    fn argument_bounds() {
        let mut argv = vec![&b"cat"[..]];
        argv.extend([&b"empty"[..]; 255]);
        assert_eq!(go(&mut fix(b""), &argv), (vec![], vec![], 0));
        argv.push(b"empty");
        assert_eq!(
            go(&mut fix(b""), &argv),
            (vec![], b"cat: -: usage\n".to_vec(), 2)
        );
        let long = vec![b'a'; ARG_MAX + 1];
        assert_eq!(go(&mut fix(b""), &[b"cat", &long]).2, 2);
        let arg = vec![b'a'; 300];
        let mut argv = vec![&b"cat"[..]];
        argv.extend([&arg[..]; 220]); // 4 + 220 * 301 > 64 KiB
        assert_eq!(go(&mut fix(b""), &argv).2, 2);
    }

    fn record_of(n: usize) -> Vec<u8> {
        [vec![b'x'; n], vec![b'\n']].concat()
    }

    /// The limit vectors B01 to B09, B12, B13, B16, B17, B19 and B20. Cancellation (B10,
    /// B11, B14) is the kernel ending the process, which the QEMU scenario shows.
    #[test]
    fn limit_vectors() {
        let lim = |c: &str| format!("{c}: -: io-error: resource-limit\n").into_bytes();
        let x = b"x\n".repeat(65536);
        assert_eq!(run(&["sort"], &x), (x.clone(), vec![], 0), "B01");
        let x1 = b"x\n".repeat(65537);
        assert_eq!(run(&["sort"], &x1), (vec![], lim("sort"), 1), "B02");
        let mib = record_of(65535).repeat(16);
        assert_eq!(mib.len(), 1 << 20);
        assert_eq!(run(&["sort"], &mib), (mib.clone(), vec![], 0), "B03");
        let over = [&mib[..], b"z"].concat();
        assert_eq!(run(&["sort"], &over), (vec![], lim("sort"), 1), "B03+1");
        let r = record_of(65536);
        assert_eq!(run(&["grep", "x"], &r), (r.clone(), vec![], 0), "B04");
        assert_eq!(
            run(&["grep", "x"], &record_of(65537)),
            (vec![], lim("grep"), 1),
            "B04+1"
        );
        let big = vec![b'x'; 64 << 20];
        assert_eq!(
            run(&["wc", "-c"], &big),
            (b"67108864\n".to_vec(), vec![], 0),
            "B05"
        );
        let big1 = [&big[..], b"x"].concat();
        assert_eq!(run(&["wc", "-c"], &big1), (vec![], lim("wc"), 1), "B05+1");
        assert_eq!(run(&["cat"], &big1), (big, lim("cat"), 1), "B06");
        drop(big1);
        let t = record_of(65535).repeat(128);
        assert_eq!(
            run(&["tail", "-n", "128"], &t),
            (t.clone(), vec![], 0),
            "B07"
        );
        let t1 = record_of(65535).repeat(129);
        assert_eq!(
            run(&["tail", "-n", "129"], &t1),
            (vec![], lim("tail"), 1),
            "B07+1"
        );
        let lf = vec![b'\n'; 1 << 20];
        assert_eq!(run(&["grep", ""], &lf), (lf.clone(), vec![], 0), "B19");
        let lf1 = vec![b'\n'; (1 << 20) + 1];
        assert_eq!(run(&["grep", ""], &lf1), (lf, lim("grep"), 1), "B19+1");
        // B12: standard output takes one byte, then fails.
        let mut f = fix(b"abc");
        f.out_cap = 1;
        assert_eq!(
            go(&mut f, &[b"cat"]),
            (b"a".to_vec(), b"cat: -: io-error: write\n".to_vec(), 1)
        );
        // B13: a read error instead of the end.
        let mut f = fix(b"ok\n");
        f.stdin_fails = true;
        assert_eq!(
            go(&mut f, &[b"tail"]),
            (vec![], b"tail: -: io-error: read\n".to_vec(), 1)
        );
    }

    #[test]
    fn tree_limits() {
        // B08: 4,096 entries are read; one more refuses the directory.
        let mut f = fix(b"");
        let mut list = Vec::new();
        for i in 0..4096 {
            let name = format!("{i:04}");
            list.extend_from_slice(format!("f{name}\0").as_bytes());
            f.files.insert(format!("big/{name}").into_bytes(), vec![]);
        }
        f.dirs.insert(b"big".to_vec(), list.clone());
        assert_eq!(
            go(&mut f, &[b"grep", b"-r", b"x", b"big"]),
            (vec![], vec![], 1),
            "B08"
        );
        list.extend_from_slice(b"f4096\0");
        f.dirs.insert(b"big".to_vec(), list);
        let want = b"grep: big: io-error: resource-limit\n".to_vec();
        assert_eq!(
            go(&mut f, &[b"grep", b"-r", b"x", b"big"]),
            (vec![], want, 1),
            "B08+1"
        );
        // B09 and B16: a chain of directories `a` below `d` down to depth 255, then 256.
        let mut f = fix(b"");
        let mut p = b"d".to_vec();
        for _ in 0..255 {
            f.dirs.insert(p.clone(), b"da\0".to_vec());
            p.extend_from_slice(b"/a");
        }
        f.dirs.insert(p.clone(), vec![]);
        assert_eq!(
            go(&mut f, &[b"grep", b"-r", b"x", b"d"]),
            (vec![], vec![], 1),
            "B09"
        );
        f.dirs.insert(p, b"da\0".to_vec());
        f.dirs.insert(b"d".to_vec(), b"da\0fz.txt\0".to_vec());
        let deep = [
            b"grep: d".to_vec(),
            b"/a".repeat(256),
            b": too-deep\n".to_vec(),
        ]
        .concat();
        assert_eq!(
            go(&mut f, &[b"grep", b"-r", b"x", b"d"]),
            (b"d/z.txt:x\n".to_vec(), deep.clone(), 1),
            "B09+1"
        );
        let mut f2 = fix(b"");
        f2.dirs = f.dirs.clone();
        f2.dirs.insert(b"d".to_vec(), b"da\0".to_vec());
        assert_eq!(
            go(&mut f2, &[b"grep", b"-r", b"x", b"d", b"good"]),
            (b"good:x\n".to_vec(), deep, 1),
            "B16"
        );
        // B17: a 4,096-byte root whose child's path is 4,098 bytes.
        let mut f = fix(b"");
        let root = b"/a".repeat(2048);
        f.dirs.insert(root.clone(), b"fb\0".to_vec());
        let want = [
            b"grep: ".to_vec(),
            root.clone(),
            b"/b: name-too-long\n".to_vec(),
        ]
        .concat();
        assert_eq!(
            go(&mut f, &[b"grep", b"-r", b"x", &root, b"good"]),
            (b"good:x\n".to_vec(), want, 1),
            "B17"
        );
    }

    #[test]
    fn diff_limits() {
        // B20: 1 MiB a side compares; one more byte on the right is refused, with no verdict.
        let mib = record_of(65535).repeat(16);
        let mut f = fix(&mib);
        f.files.insert(b"RIGHT".to_vec(), mib.clone());
        assert_eq!(
            go(&mut f, &[b"diff", b"-", b"RIGHT"]),
            (vec![], vec![], 0),
            "B20"
        );
        let mut f = fix(&mib);
        f.files.insert(b"RIGHT".to_vec(), [&mib[..], b"z"].concat());
        let want = b"diff: RIGHT: io-error: resource-limit\n".to_vec();
        assert_eq!(
            go(&mut f, &[b"diff", b"-", b"RIGHT"]),
            (vec![], want, 1),
            "B20+1"
        );
    }

    /// The reference pipeline's stages on both fixtures, each fed the one before.
    #[test]
    fn reference_pipeline() {
        for (input, want) in [
            (
                NOTES,
                &[
                    &b"error z\nerror a\nerror z\nerror a"[..],
                    b"error a\nerror a\nerror z\nerror z\n",
                    b"error a\nerror z\n",
                ],
            ),
            (
                b"error b\nok\nerror a\nerror b\n",
                &[
                    b"error b\nerror a\nerror b\n",
                    b"error a\nerror b\nerror b\n",
                    b"error a\nerror b\n",
                ],
            ),
        ] {
            let mut data = run(&["cat"], input).0;
            assert_eq!(data, input);
            for (argv, want) in [&["grep", "error"][..], &["sort"], &["uniq"]]
                .iter()
                .zip(want)
            {
                let (out, err, s) = run(argv, &data);
                assert_eq!((&out[..], &err[..], s), (*want, &b""[..], 0), "{argv:?}");
                data = out;
            }
        }
    }

    #[test]
    fn display_names() {
        let mut o = Vec::new();
        display("a\\b\u{7f}\té \u{9f}".as_bytes(), &mut o);
        display(b"\xC3", &mut o);
        assert_eq!(o, "a\\\\b\\x7f\\x09é \u{9f}\\xc3".as_bytes());
    }
}
