//! The AD10 session (#46), image 0 of `test_ad10_files.py`'s `/Modern/Run.TXT`, with the
//! sizes and CRCs of images 2 (`tools/apps/files.rs`), 3 (`tools/fixtures/ad9/tool.rs`)
//! and 4 (this image again for a confined probe). It installs the file commands
//! under their names and the AD9 tool as `args` and `cat`, makes the tree below, checks the
//! refusals of calls 32 and 33, starts the shell (image 1) and types `SCRIPT` into it a line
//! per prompt. Every line it sends and every line the shell writes is logged as
//! `[NN] line|out|err <text>`, NN the number of the line last sent, except that a counted
//! line logs `[NN] count <lines of standard output>`; the test compares the log with its
//! expectations. Call 40 controls follow the shell and run on separate boots too.
//!
//! The tree: `/w` holds `a.txt`, `b.bin` and `with space.txt`; `/sub` holds `c.txt` and
//! `d.txt`; `/empty` is empty; `/t0` to `/t7` hold 50 files `f00` to `f49` of 4,000 bytes each.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../../desktop/src/shell_session.rs"]
mod shell_session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use tos::*;

const SHELL: u64 = 1;
const FILES: u64 = 2;
const TOOL: u64 = 3;
const COMMANDS: [&[u8]; 7] = [b"pwd", b"ls", b"find", b"cp", b"mv", b"rm", b"mkdir"];
const TREES: usize = 8;
const PER: usize = 50;

/// What the session does after sending a line.
#[derive(PartialEq)]
enum Then {
    Nothing,
    /// Logs the number of output lines instead of the lines.
    Count,
    /// Sends the cancel byte at once, so it waits for the shell before the command runs.
    CancelNow,
    /// Sends the cancel byte once the project `c0` exists: the copy is under way.
    CancelCopy,
    /// Sends the cancel byte once the project `t2` holds fewer than its 50 files.
    CancelRm,
}
use Then::*;

const SCRIPT: &[(&[u8], Then)] = &[
    (b"pwd", Nothing),
    (b"cd w", Nothing),
    (b"pwd", Nothing),
    (b"ls", Nothing),
    (b"ls ../empty", Nothing),
    (b"ls missing a.txt", Nothing),
    (b"args $?", Nothing),
    (b"ls -ld \"with space.txt\" ../empty", Nothing),
    (b"ls ../sub a.txt ../empty", Nothing),
    (b"ls -l b.bin", Nothing),
    (b"find ../sub", Nothing),
    (b"find /w -name '*?t'", Nothing),
    (b"find ../empty", Nothing),
    (b"find missing .", Nothing),
    (b"find /t3 -type f -name 'f1?'", Count),
    (b"find / -type f -name 'f*'", Count),
    (b"find / -maxdepth 1 -type d", Nothing),
    (b"find . -name 'a\\.tx?' -type f", Nothing),
    (b"cp a.txt new.txt", Nothing),
    (b"cat <new.txt", Nothing),
    (b"cp b.bin ../sub", Nothing),
    (b"ls ../sub", Nothing),
    (b"cp a.txt ./a.txt", Nothing),
    (b"cp ../sub dst", Nothing),
    (b"cp -r ../sub /copy", Nothing),
    (b"ls /copy", Nothing),
    (b"cp -r ../sub ..", Nothing),
    (b"cp -r ../sub .", Nothing),
    (b"cd sub", Nothing),
    (b"pwd", Nothing),
    (b"cat <c.txt", Nothing),
    (b"cd ..", Nothing),
    (b"mkdir -p sub/src/lib", Nothing),
    (b"mv sub/c.txt sub/src/lib/main", Nothing),
    (b"find sub/src", Nothing),
    (b"cp -r sub/src sub/copy", Nothing),
    (b"cat <sub/copy/lib/main", Nothing),
    // The resolved target of the copy is sub, an ancestor of sub/sub.
    (b"mkdir -p sub/sub/sub", Nothing),
    (b"cp a.txt sub/sub/key", Nothing),
    (b"cp sub/d.txt sub/sub/sub/key", Nothing),
    (b"cp -r sub/sub .", Nothing),
    (b"args $?", Nothing),
    (b"cat <sub/sub/key", Nothing),
    (b"cat <sub/sub/sub/key", Nothing),
    (b"ls sub/key", Nothing),
    (b"cp -r sub sub/src", Nothing),
    (b"rm -r sub", Nothing),
    (b"cp a.txt ../sub/c.txt", Nothing),
    (b"cp -n b.bin ../sub/c.txt", Nothing),
    (b"cat <../sub/c.txt", Nothing),
    (b"cp a.txt b.bin new.txt", Nothing),
    (b"mv \"with space.txt\" \"two words.txt\"", Nothing),
    (b"ls", Nothing),
    (b"cp \"two words.txt\" \"copy two.txt\"", Nothing),
    (b"cat <\"copy two.txt\"", Nothing),
    (b"rm \"copy two.txt\" \"no such.txt\"", Nothing),
    (b"mv new.txt ../empty", Nothing),
    (b"ls ../empty", Nothing),
    (b"mv ../copy ../renamed", Nothing),
    (b"ls ../renamed", Nothing),
    (b"mv ../renamed ../renamed", Nothing),
    (b"mv ../sub ../empty", Nothing),
    (b"mv \"two words.txt\" ../sub/b.bin", Nothing),
    (b"cat <../sub/b.bin", Nothing),
    (b"rm ../empty", Nothing),
    (b"rm -r ../empty ../renamed", Nothing),
    (b"ls ../empty", Nothing),
    (b"rm missing", Nothing),
    (b"rm -f missing new.txt b.bin", Nothing),
    (b"ls", Nothing),
    (b"rm -r / .. /w ./", Nothing),
    (b"mkdir ../sub", Nothing),
    (b"mkdir -p ../sub ../made", Nothing),
    (b"ls -d ../made", Nothing),
    (b"mkdir inner", Nothing),
    (b"mkdir ../nope/inner", Nothing),
    (
        b"mkdir \"../bad*name\" \"../two words\" ../aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        Nothing,
    ),
    (b"mkdir ../aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", Nothing),
    (b"ls -x", Nothing),
    (b"args $?", Nothing),
    (b"cp a.txt /p/q/r", Nothing),
    (b"ls /w/a/b", Nothing),
    (b"rm -r /x/y/z", Nothing),
    (b"rm -r /h", Nothing),
    (b"args $?", Nothing),
    (b"rm -r /t1", CancelNow),
    (b"args $?", Nothing),
    (b"find /t1 -type f", Count),
    (b"cp -r /t0 /c0", CancelCopy),
    (b"args $?", Nothing),
    (b"rm -r /t2", CancelRm),
    (b"args $?", Nothing),
    (b"rm -r /t2", Nothing),
    (b"args $?", Nothing),
    (b"ls /t2", Nothing),
    (b"pwd extra", Nothing),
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

/// The whole file `name`, None when it cannot be read.
fn get(name: &[u8]) -> Option<Vec<u8>> {
    read_file(name, FILE_MAX).ok()
}

/// The content of file `i` of a large tree: 4,000 bytes that name it.
fn content(i: usize) -> Vec<u8> {
    format!("f{i:02} ").into_bytes().repeat(1000)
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
    /// Output lines counted instead of logged.
    count: Option<usize>,
}

impl Shell {
    /// Reads the shell's output until a prompt (true) or until both streams end (false),
    /// logging each line.
    fn read(&mut self, step: usize) -> bool {
        let mut buf = [0u8; CHUNK];
        while self.open[0] || self.open[1] {
            // Standard error first: the shell writes a diagnostic before its next prompt.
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
                match (&mut self.count, s) {
                    (Some(n), 0) => *n += 1,
                    _ => log(step, kind, &line[..p]),
                }
            }
        }
        self.flush(step);
        false
    }

    /// Logs what is left of a line without its newline, and a count.
    fn flush(&mut self, step: usize) {
        for (acc, kind) in [(&mut self.out, "out"), (&mut self.err, "err")] {
            if !acc.is_empty() {
                log(step, kind, acc);
                acc.clear();
            }
        }
        if let Some(n) = self.count.take() {
            log(step, "count", format!("{n}").as_bytes());
        }
    }
}

/// User memory nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;

/// The refusals of calls 32 and 33 on the scratch project `k`, which is gone afterwards:
/// logged as `ad10 calls ok` or the first that differs.
fn calls() {
    let ok = project_create(b"k") == 0 && put(b"k/f", b"1") && put(b"g", b"2");
    // `h` is empty but has a checkpoint, which is never removed (AD8).
    let ok = ok && project_create(b"h") == 0 && checkpoint(b"h") == 1;
    let got = [
        sc(32, UNMAPPED, 4, 0, 0),
        remove(b"nope"),
        remove(b"k/nope"),
        remove(b"../x"),
        remove(b"a/b/c"),
        remove(b"k"),
        sc(33, b"g".as_ptr() as u64, 1, UNMAPPED, 1),
        rename(b"nope", b"x"),
        rename(b"g", b"nope/g"),
        rename(b"g", b"k"),
        rename(b"k", b"g"),
        rename(b"k", b"w/k"),
        rename(b"k", b"k k"),
        project_create(b"k k"),
        rename(b"g", b".g"),
        rename(b"g", b"k/f"),
        rename(b"k/f", b"k/f"),
        rename(b"k/f", b"k/two words"),
        rename(b"k/two words", b"k2"),
        rename(b"k2", b"k/f"),
        (get(b"k/f") != Some(b"2".to_vec())) as i64,
        remove(b"k/f"),
        remove(b"k"),
        remove(b"k"),
        remove(b"h"),
        rename(b"h", b"h2"),
    ];
    let want = [
        E_FAULT, E_NOENT, E_NOENT, E_INVAL, E_NOENT, E_EXIST, E_FAULT, E_NOENT, E_NOENT, E_EXIST,
        E_EXIST, E_INVAL, E_INVAL, E_INVAL, E_INVAL, 0, 0, 0, 0, 0, 0, 0, 0, E_NOENT, E_RIGHTS,
        E_RIGHTS,
    ];
    // `g` replaced `k/f`, which became `k/two words`, then `k2` in the service's directory
    // and `k/f` again, holding `g`'s byte; then everything is removed.
    let ok = ok && get(b"g").is_none() && get(b"k/f").is_none();
    match (0..want.len()).find(|&i| got[i] != want[i]) {
        None if ok => debug(b"ad10 calls ok"),
        None => debug(b"ad10 calls bad: contents"),
        Some(i) => debug(format!("ad10 calls bad {i}: {} not {}", got[i], want[i]).as_bytes()),
    };
}

/// After a cancelled `cp -r /t0 /c0` or `rm -r /t2`: the project `p` still exists and holds
/// fewer than 50 files, each whole. Logged as `ad10 partial ok <p> <n>` or `ad10 partial bad`.
fn partial(p: &[u8]) {
    let mut buf = alloc::vec![0u8; 64 << 10];
    let n = dir_list(p, &mut buf);
    let names: Vec<&[u8]> = buf[..n.max(0) as usize]
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .collect();
    let whole = names.iter().all(|e| {
        let i: usize = core::str::from_utf8(&e[2..])
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(PER);
        e[0] == b'f' && i < PER && get(&[p, b"/", &e[1..]].concat()) == Some(content(i))
    });
    if n >= 0 && whole && names.len() < PER {
        let p = core::str::from_utf8(p).unwrap_or("?");
        debug(format!("ad10 partial ok {p} {}", names.len()).as_bytes());
    } else {
        debug(format!("ad10 partial bad: {} entries", names.len()).as_bytes());
    }
}

// A one-block project has two header slots, five leaves and the terminator.
fn growth_control() -> bool {
    project_create(b"Grow") == 0
        && project_create(b"Tight") == 0
        && (0..5).all(|i| put(format!("Tight/f{i}").as_bytes(), b"keep"))
        && files_write(&[
            (b"Grow/a", b"adjacent"),
            (b"Grow/b", b"b"),
            (b"Grow/c", b"c"),
            (b"Grow/d", b"d"),
            (b"Grow/e", b"e"),
            (b"Grow/f", &[42; 513]),
            (b"Grow/g", b"g"),
            (b"Grow/h", b""),
        ]) == 8
        && get(b"Grow/a").as_deref() == Some(b"adjacent")
        && get(b"Grow/f").as_deref() == Some(&[42; 513])
        && get(b"Grow/h").as_deref() == Some(b"")
}

fn confined(mode: &[u8]) -> bool {
    let req = [
        2u32.to_le_bytes().as_slice(),
        b"Probe\0",
        mode,
        b"\0/Grow\0",
    ]
    .concat();
    let mut h = [0; 4];
    if launch(&req, LAUNCH_CONFINE, &mut h) != 0 {
        return false;
    }
    let status = wait(h[0]);
    for handle in &h[..3] {
        close(*handle);
    }
    status == 0
}

// The supervisor has already read both targets when an ordinary confined
// writer changes one without changing its size and creates the other.
fn conditional() -> bool {
    let p = b"Grow/c";
    let q = b"Grow/race";
    let Some(old) = get(p) else { return false };
    let mut tail = alloc::vec![7; 4097];
    tail[4096] = 8;
    let raw = |sizes| sc(60, p.as_ptr() as u64, p.len() as u64, 0, sizes);
    old == b"c"
        && read_file(q, FILE_MAX) == Err(E_NOENT)
        && confined(b"race")
        && file_change(p, Some(&old), Some(b"late")) == E_EXIST
        && file_change(p, Some(&old), None) == E_EXIST
        && file_change(q, None, Some(b"late")) == E_EXIST
        && get(p).as_deref() == Some(b"C")
        && get(q).as_deref() == Some(b"new")
        && raw(u64::MAX) == E_INVAL
        && raw((FILE_MAX + 1) as u64) == E_LIMIT
        && raw(((FILES_BYTES + 1) as u64) << 32) == E_LIMIT
        && raw(1) == E_FAULT
        && file_change(b"Grow/../bad", None, Some(b"")) == E_INVAL
        // Rewriting identical bytes does not invalidate a content condition.
        && put(p, b"C")
        && file_change(p, Some(b"C"), Some(b"c")) == 0
        && file_change(q, Some(b"new"), Some(&tail)) == 0
        && file_change(q, Some(&[7; 4097]), Some(b"stale")) == E_EXIST
        && file_change(q, Some(&tail), Some(b"")) == 0
        && file_change(q, None, Some(b"occupied")) == E_EXIST
        && file_change(q, Some(b""), None) == 0
        && file_change(q, Some(b""), None) == E_EXIST
        && file_change(q, None, Some(b"")) == 0
        && get(q).as_deref() == Some(b"")
        && file_change(q, Some(b""), None) == 0
        && read_file(q, FILE_MAX) == Err(E_NOENT)
}

fn tight() -> bool {
    // Only a two-block run and isolated singles remain. The payload fits,
    // but the old directory cannot extend into its allocated neighbours.
    confined(b"full")
        && file_change(b"Tight/f0", Some(b"late"), Some(&[7; 1025])) == E_EXIST
        && file_change(b"Tight/new", None, Some(&[7; 513])) == E_IO
        && read_file(b"Tight/new", FILE_MAX) == Err(E_NOENT)
        && file_change(b"Grow/h", Some(b""), Some(&[7; 1025])) == E_IO
        && files_write(&[(b"Grow/i", b""), (b"Tight/new", &[7; 513])]) == E_IO
        && read_file(b"Grow/i", FILE_MAX) == Err(E_NOENT)
        && files_write(&[(b"Tight/new", &[7; 513])]) == E_IO
        && read_file(b"Tight/new", FILE_MAX) == Err(E_NOENT)
        && (0..5).all(|i| get(format!("Tight/f{i}").as_bytes()).as_deref() == Some(b"keep"))
        && get(b"Grow/h").as_deref() == Some(b"")
        && files_write(&[(b"Grow/h", b"ok")]) == 1
        && get(b"Grow/h").as_deref() == Some(b"ok")
        // Best fit consumes the last single for data, preserving the pair
        // for growth. No single run can cover all three blocks.
        && files_write(&[(b"Tight/new", b"fits")]) == 1
        && get(b"Tight/new").as_deref() == Some(b"fits")
        && get(b"Tight/f4").as_deref() == Some(b"keep")
        && get(b"Grow/a").as_deref() == Some(b"adjacent")
        && file_change(b"Grow/h", Some(b"ok"), Some(b"")) == 0
        && get(b"Grow/h").as_deref() == Some(b"")
}

fn drive_free() -> Option<u64> {
    let mut totals = [0; 80];
    if system_totals(&mut totals) != totals.len() as i64 {
        return None;
    }
    Some(u64::from_le_bytes(totals[32..40].try_into().ok()?))
}

fn live_replacement() -> bool {
    // Guard occupies the block after First, so its release needs a new
    // queue node. The debug RAM kernel refuses just that first allocation.
    if files_write(&[(b"First", b"ram"), (b"Guard", b"keep")]) != 2 {
        return false;
    }
    let Some(before) = drive_free() else {
        return false;
    };
    files_write(&[(b"First", b"lost")]) == E_IO
        && get(b"First").as_deref() == Some(b"ram")
        && get(b"Guard").as_deref() == Some(b"keep")
        && drive_free() == Some(before)
        && files_write(&[(b"First", b"retry")]) == 1
        && get(b"First").as_deref() == Some(b"retry")
        && get(b"Guard").as_deref() == Some(b"keep")
        && drive_free() == Some(before)
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.first() == Some(&b"malformed".as_slice()) {
        let Some(before) = drive_free() else { return 1 };
        let Ok(handle) = open(b"Tail/New", OPEN_WRITE) else {
            return 1;
        };
        if write(handle, b"single") != 6 || close(handle) != E_IO || drive_free() != Some(before) {
            return 1;
        }
        debug(b"ad10 single append refused");
        // Next's run is marked free. A comparison against different bytes
        // of the same length must reject ownership before reporting a mismatch.
        if file_change(b"Claim/Next", Some(b"mismatch"), None) != E_IO
            || drive_free() != Some(before)
        {
            return 1;
        }
        debug(b"ad10 bad extent refused");
        if directory_init(b"Claim/New/Format", b"x") != E_IO
            || directory_init(b"Tail/New/Format", b"x") != E_LIMIT
            || dir_list(b"Claim/New", &mut [0; 64]) != E_NOENT
            || dir_list(b"Tail/New", &mut [0; 64]) != E_NOENT
            || drive_free() != Some(before)
        {
            return 1;
        }
        debug(b"ad10 stale initialization refused");
        if files_write(&[(b"Claim/Saved", b"change")]) == E_IO
            && files_write(&[(b"Tail/New", b"first"), (b"Tail/More", b"second")]) == E_IO
            && read_file(b"Tail/New", FILE_MAX) == Err(E_NOENT)
            && read_file(b"Tail/More", FILE_MAX) == Err(E_NOENT)
            && get(b"Tail/Keep").as_deref() == Some(b"safe")
            && get(b"Claim/Saved").as_deref() == Some(b"saved")
            && get(b"Claim/Next").as_deref() == Some(b"neighbor")
            && files_write(&[(b"Good/Empty", b"")]) == 1
            && get(b"Good/Empty").as_deref() == Some(b"")
            && put(b"Good/Valid", &[7; 513])
            && get(b"Good/Valid").as_deref() == Some(&[7; 513])
            && get(b"Claim/Next").as_deref() == Some(b"neighbor")
        {
            debug(b"ad10 malformed ok");
            return 0;
        }
        return 1;
    }
    if a.first() == Some(&b"change-abort".as_slice()) {
        if file_change(b"First", None, Some(b"staged")) == E_IO
            && read_file(b"First", FILE_MAX) == Err(E_NOENT)
        {
            debug(b"ad10 change-abort ok");
            return 0;
        }
        return 1;
    }
    if a.first() == Some(&b"change-remount".as_slice()) {
        if read_file(b"First", FILE_MAX) == Err(E_NOENT)
            && file_change(b"First", None, Some(b"retry")) == 0
            && get(b"First").as_deref() == Some(b"retry")
        {
            debug(b"ad10 change-remount ok");
            return 0;
        }
        return 1;
    }
    if a.first() == Some(&b"abort".as_slice()) {
        if files_write(&[(b"First", b"staged"), (b"Second", b"later")]) == E_IO
            && read_file(b"First", FILE_MAX) == Err(E_NOENT)
        {
            debug(b"ad10 abort ok");
            return 0;
        }
        return 1;
    }
    if a.first() == Some(&b"remount".as_slice()) {
        if read_file(b"First", FILE_MAX) == Err(E_NOENT)
            && files_write(&[(b"First", b"retry"), (b"Second", b"new")]) == 2
            && get(b"First").as_deref() == Some(b"retry")
            && get(b"Second").as_deref() == Some(b"new")
        {
            debug(b"ad10 remount ok");
            return 0;
        }
        return 1;
    }
    if a.first() == Some(&b"Probe".as_slice()) {
        if a.get(1) == Some(&b"race".as_slice()) {
            return u32::from(
                file_change(b"Tight/f0", Some(b"keep"), None) != E_RIGHTS
                    || directory_init(b"Grow/New/Format", b"x") != E_RIGHTS
                    || file_change(b"Tight/x", None, Some(b"x")) != E_RIGHTS
                    || !put(b"Grow/c", b"C")
                    || !put(b"Grow/race", b"new"),
            );
        }
        let want = if a.get(1) == Some(&b"full".as_slice()) {
            E_IO
        } else {
            1
        };
        return u32::from(
            files_write(&[(b"Tight/x", b"x")]) != E_RIGHTS
                || (want == E_IO && file_change(b"Grow/b", Some(b"probe"), Some(b"x")) != E_IO)
                || files_write(&[(b"Grow/b", b"probe")]) != want,
        );
    }
    if a.first() == Some(&b"live".as_slice()) {
        if directory_init(b"Live/Format", b"x") == E_NOSYS
            && live_replacement()
            && file_change(b"First", Some(b"retry"), Some(b"live")) == 0
            && file_change(b"First", Some(b"retry"), None) == E_EXIST
            && get(b"First").as_deref() == Some(b"live")
            && file_change(b"First", Some(b"live"), None) == 0
            && read_file(b"First", FILE_MAX) == Err(E_NOENT)
        {
            debug(b"ad10 live replacement retry ok");
            debug(b"ad10 live ok");
        }
        return 0;
    }
    if a.first() == Some(&b"budget".as_slice()) {
        // The workspace reservation includes every possible bitmap block.
        if directory_init(b"Grow/New/Format", b"x") != E_LIMIT
            || dir_list(b"Grow/New", &mut [0; 64]) != E_NOENT
        {
            return 1;
        }
        // DirNew writes the terminator (slot 10) even after reusing a
        // deleted slot. Slot 3 needs another block, slot 8 shares it.
        if files_write(&[(b"Grow/b", &[8; 77 * 512])]) != E_IO
            || get(b"Grow/b").as_deref() != Some(b"probe")
        {
            debug(b"ad10 two directory blocks failed");
            return 1;
        }
        // One directory and one bitmap block leave exactly 77 data slots.
        if file_change(b"Grow/b", Some(b"stale"), Some(&[8; 77 * 512])) != E_EXIST {
            return 1;
        }
        if files_write(&[(b"Grow/g", &[8; 77 * 512])]) != 1
            || get(b"Grow/g").as_deref() != Some(&[8; 77 * 512])
        {
            debug(b"ad10 exact fit failed");
            return 1;
        }
        debug(b"ad10 exact fit ok");
        if files_write(&[(b"Grow/g", &[9; 78 * 512])]) == E_IO
            && get(b"Grow/g").as_deref() == Some(&[8; 77 * 512])
            && get(b"Grow/a").as_deref() == Some(b"adjacent")
            && files_write(&[(b"Grow/g", b"next")]) == 1
            && get(b"Grow/g").as_deref() == Some(b"next")
        {
            debug(b"ad10 budget ok");
            // The writer creates and deletes entries. Run it only after the
            // journal control has measured the original directory layout.
            if conditional() {
                debug(b"ad10 conditional ok");
            }
        }
        return 0;
    }
    if a.first() == Some(&b"tight".as_slice()) {
        if tight() {
            debug(b"ad10 tight ok");
            return 0;
        }
        return 1;
    }
    if a.len() < 6 {
        debug(b"ad10: needs sizes and CRCs of files, tool and probe");
        return 1;
    }
    let mut ok = project_create(b"Pkg") == 0;
    for name in COMMANDS {
        ok &= install(name, FILES, a[0], a[1]);
    }
    ok &= install(b"args", TOOL, a[2], a[3]) && install(b"cat", TOOL, a[2], a[3]);
    ok &= remove(b"Pkg/App.TXT") == 0 && remove(b"Pkg") == 0;
    for p in [&b"w"[..], b"sub", b"empty"] {
        ok &= project_create(p) == 0;
    }
    ok &= put(b"w/a.txt", b"alpha\n")
        && put(b"w/b.bin", b"\x00\xff\n")
        && put(b"w/with space.txt", b"x\n")
        && put(b"sub/c.txt", b"c\n")
        && put(b"sub/d.txt", b"d\n");
    for t in 0..TREES {
        let p = format!("t{t}");
        ok &= project_create(p.as_bytes()) == 0;
        for i in 0..PER {
            ok &= put(format!("{p}/f{i:02}").as_bytes(), &content(i));
        }
    }
    debug(if ok {
        b"ad10 setup ok"
    } else {
        b"ad10 setup failed"
    });
    calls();
    let mut h = [0u64; 4];
    if !ok || spawn(SHELL, SPAWN_STDERR, &mut h) != 0 {
        return 1;
    }
    let mut sh = Shell {
        out: Vec::new(),
        err: Vec::new(),
        open: [true, true],
        h,
        count: None,
    };
    // Consume startup. The first scripted command must wait for clear's
    // real completion and prompt, skipping both control messages.
    if !sh.read(0) || send(h[1], b"clear") != 0 {
        debug(b"clear setup failed");
        return 1;
    }
    for (i, (line, then)) in SCRIPT.iter().enumerate() {
        let step = i + 1;
        if !sh.read(step - 1) {
            debug(b"ad10: the shell ended early");
            break;
        }
        match SCRIPT.get(i.wrapping_sub(1)).map(|s| &s.1) {
            Some(CancelCopy) => partial(b"c0"),
            Some(CancelRm) => partial(b"t2"),
            _ => {}
        }
        log(step, "line", line);
        if *then == Count {
            sh.count = Some(0);
        }
        send(h[1], line);
        match then {
            CancelNow => {
                send(h[1], &[3]);
            }
            CancelCopy => {
                let mut buf = [0u8; 256];
                // The copy makes `c0`, then writes its 50 files one by one, a transaction each:
                // cancelling once `c0` exists leaves all 50 writes as margin.
                while dir_list(b"c0", &mut buf) < 0 {
                    yield_now();
                }
                send(h[1], &[3]);
            }
            CancelRm => {
                // `rm -r` removes the 50 files one by one, a transaction each, then the project.
                let mut buf = [0u8; 4096];
                loop {
                    let n = dir_list(b"t2", &mut buf);
                    if n < 0 || buf[..n as usize].iter().filter(|&&c| c == 0).count() < PER {
                        break;
                    }
                    yield_now();
                }
                send(h[1], &[3]);
            }
            _ => {}
        }
    }
    close(h[1]);
    let n = SCRIPT.len();
    while sh.read(n) {}
    let status = wait(h[0]);
    close(h[0]);
    close(h[2]);
    close(h[3]);
    debug(format!("shell exit {status}").as_bytes());
    if growth_control()
        && project_create(b"Pkg") == 0
        && install(b"Probe", 4, a[4], a[5])
        && confined(b"room")
        && get(b"Grow/b").as_deref() == Some(b"probe")
        // Seed the exact-fit target in a run that can hold the replacement.
        // An isolated one-block file and a distant 77-block allocation can
        // touch two bitmap blocks as the installed images change size.
        && files_write(&[(b"Grow/g", &[7; 77 * 512])]) == 1
        && get(b"Grow/g").as_deref() == Some(&[7; 77 * 512])
    {
        debug(b"ad10 growth ok");
    }
    0
}
