//! AD12 terminal session supervisor (#51), image 0 of `test_ad12_terminal.py`'s
//! `/Modern/Run.TXT`, with the arguments `<size> <crc>` of images 1 to 6: the shell
//! (`tools/apps/shell.rs`), the terminal (`tools/apps/term.rs`), the text commands
//! (`tools/apps/text.rs`), the AD9 tool (`tools/fixtures/ad9/tool.rs`) and `notes.rs`. It
//! installs them as `shell`, `Term`, `cat`, `grep`, `sort`, `uniq`, `args`, `spin` and
//! `Notes`, writes `t/src/notes.txt`, logs the kernel's counts (`counts before`), reports
//! `ready ad12term` and serves the panel's launcher: `Term` starts through `app_launch` with
//! the argument `log`, so the terminal writes its transcript to the log, and anything else
//! through `app_spawn`. Once both have ended it logs `counts after` and the screen's hash and
//! exits.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../../klib/src/procs.rs"]
mod procs;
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

fn catalogue_checks() -> bool {
    let expected = b"Notes\0Term\0args\0cat\0grep\0shell\0sort\0spin\0uniq\0";
    let mut buf = [0xcc; APP_LIST_MAX];
    let n = expected.len();
    if app_list(&mut buf[..n - 1]) != E_LIMIT
        || buf != [0xcc; APP_LIST_MAX]
        || app_list(&mut buf[..n]) != n as i64
        || &buf[..n] != expected
        || buf[n..].iter().any(|&c| c != 0xcc)
    {
        return false;
    }
    // A valid first byte and an unmapped second page. A partial copy would change it.
    let Ok(base) = u64::try_from(sc(10, 8192, 0, 0, 0)) else {
        return false;
    };
    if sc(11, base + 4096, 4096, 0, 0) != 0 {
        return false;
    }
    let last = base + 4095;
    let result = sc(55, last, n as u64, 0, 0);
    // SAFETY: the last byte of our zero-filled first page is mapped until the unmap below.
    let unchanged = unsafe { (last as *const u8).read_volatile() == 0 };
    sc(11, base, 4096, 0, 0) == 0 && result == E_FAULT && unchanged
}

/// Two launcher requests for Notes synchronize the test with the running terminal.
fn change_apps(size: &[u8], crc: &[u8]) -> bool {
    let mut name = [0; 64];
    let mut requested = || shell_take(&mut name) == 5 && &name[..5] == b"Notes";
    if !requested() || !install(b"env", TOOL, size, crc) {
        return false;
    }
    debug(b"installed env");
    if !requested() || app_remove(b"env") != 0 {
        return false;
    }
    debug(b"removed env");
    true
}

/// Run one line in a fresh installed shell. Its exit status is the line's
/// status. Only these test shells can receive the supervisor's grant.
fn check_line(line: &[u8], grant: bool, status: i64, error: &[u8]) -> bool {
    let mut h = [0; 4];
    let req = [&2u32.to_le_bytes()[..], b"shell\0--term-stderr-v1\0/\0"].concat();
    if launch(&req, SPAWN_STDERR, &mut h) != 0
        || (grant && process_grant(h[0], procs::GRANT_END) != 0)
        || send(h[1], line) != 0
        || close(h[1]) != 0
        || wait(h[0]) != status
    {
        return false;
    }
    let mut buf = [0; CHUNK];
    let mut next = |stream, expected: &[u8]| {
        recv(stream, &mut buf) == expected.len() as i64 && &buf[..expected.len()] == expected
    };
    let ok = next(h[2], &[0; 9])
        && next(h[2], b"/ $ ")
        && next(h[2], &[0, 1, 0, 0, 0, 0, 0, 0, 0])
        && next(h[2], b"/ $ ")
        && next(h[3], &[0; 9])
        && (error.is_empty() || next(h[3], error))
        && next(h[3], &[0; 9])
        && recv(h[2], &mut buf) == E_CLOSED
        && recv(h[3], &mut buf) == E_CLOSED;
    close(h[0]);
    close(h[2]);
    close(h[3]);
    ok
}

/// The old Term launch. Leave stderr unread past channel capacity, or close
/// it outright. Each silent command must still produce the next prompt.
fn legacy_shell(closed: bool) -> bool {
    let req = [&1u32.to_le_bytes()[..], b"shell\0/\0"].concat();
    let mut h = [0; 4];
    if launch(&req, SPAWN_STDERR, &mut h) != 0 {
        return false;
    }
    let [proc, input, output, errors] = h;
    let mut buf = [0; CHUNK];
    let mut prompt = |n| {
        recv(output, &mut buf) == 9
            && buf[..9] == [0, n, 0, 0, 0, 0, 0, 0, 0]
            && recv(output, &mut buf) == 4
            && &buf[..4] == b"/ $ "
    };
    let ok = prompt(0)
        && (!closed || close(errors) == 0)
        && (0..17).all(|_| {
            send(input, b"cd /") == 0 && prompt(1) && (closed || wait_poll(&[errors]) == 1)
        });
    close(input);
    if !closed {
        close(errors);
    }
    close(output);
    let status = wait(proc);
    close(proc);
    ok && status == 0
}

/// Close the reader after startup. An unsuccessful echo must not exit zero.
fn broken_output() -> bool {
    let mut h = [0; 4];
    let mut buf = [0; CHUNK];
    if app_spawn(b"shell", 0, &mut h) != 0
        || recv(h[2], &mut buf) != 9
        || recv(h[2], &mut buf) != 4
        || close(h[2]) != 0
        || send(h[1], b"echo lost") != 0
        || close(h[1]) != 0
    {
        return false;
    }
    wait(h[0]) == 1 && close(h[0]) == 0
}

fn process_checks() -> bool {
    // Keep sort waiting for input until the shell ends it.
    let mut target = [0; 4];
    let mut buf = [0; procs::LIST_BYTES];
    let req = [&1u32.to_le_bytes()[..], b"sort\0/\0"].concat();
    if launch(&req, 0, &mut target) != 0 || process_list(&mut buf) < 0 {
        return false;
    }
    let Some(row) = procs::parse_list(&buf)
        .and_then(|(rows, _)| rows.into_iter().find(|p| p.name() == b"sort"))
    else {
        return false;
    };
    let cmd = alloc::format!("kill {}", row.pid);
    let kill = cmd.as_bytes();
    let denied = b"shell: kill: permission denied\n";
    check_line(kill, false, 1, denied)
        && check_line(b"kill 1", true, 1, denied)
        && check_line(b"kill 4294967296", true, 2, b"shell: usage: kill <id>\n")
        && wait_poll(&target[..1]) == 1
        && check_line(kill, true, 0, b"")
        && wait(target[0]) == -200
        && check_line(kill, true, 0, b"") // ended record is still held
        && target[..3].iter().all(|&h| close(h) == 0)
        && check_line(kill, true, 1, b"shell: kill: no such process\n")
}

/// After Term quits with a split whose second pane runs `spin`, no shell or stage of
/// either pane may remain. Cancellation completes asynchronously, so poll a bounded number
/// of turns.
fn panes_ended() -> bool {
    let mut buf = [0; procs::LIST_BYTES];
    for _ in 0..1000 {
        if process_list(&mut buf) < 0 {
            return false;
        }
        let Some((rows, _)) = procs::parse_list(&buf) else {
            return false;
        };
        if !rows.iter().any(|p| matches!(p.name(), b"shell" | b"spin")) {
            return true;
        }
        yield_now();
    }
    false
}

/// Reuse the previous boot's installs and drive C. The second terminal must neither
/// inherit nor modify the first one's disk history.
fn reboot((size, crc): (&[u8], &[u8]), edit: (&[u8], &[u8])) -> u32 {
    let history = || read_file(b"TermHistory.TXT", 8192);
    if !history().is_ok_and(|data| {
        data.ends_with(&[b"args small\nargs ".as_slice(), &[b'w'; 90], b"\n"].concat())
            && data.len() <= 7727
            && data.iter().filter(|&&b| b == b'\n').count() == 33
            && !data.starts_with(b"Term history 1\nseed0\n")
    }) {
        debug(b"missing saved history");
        return 1;
    }
    if !catalogue_checks() {
        debug(b"catalogue checks failed");
        return 1;
    }
    debug(b"catalogue and history bounds ok");
    debug(b"ready termreboot");
    for (flags, dir) in [(0, b"/".as_slice()), (LAUNCH_CONFINE, b"/t")] {
        let before = history();
        let req = [&2u32.to_le_bytes()[..], b"Term\0log\0", dir, b"\0"].concat();
        let mut out = [0; 4];
        if launch(&req, flags, &mut out) != 0 {
            return 1;
        }
        close(out[1]);
        close(out[2]);
        if flags == 0 && (!change_apps(size, crc) || !install(b"Edit", 6, edit.0, edit.1)) {
            return 1;
        }
        if wait(out[0]) != 0 {
            return 1;
        }
        close(out[0]);
        if flags == 0 {
            if !history().is_ok_and(|data| data.ends_with(b"args missing\nspin\n")) {
                return 1;
            }
            if !panes_ended() {
                debug(b"quit left a pane's shell running");
                return 1;
            }
            debug(b"quit ended every pane");
            debug(b"starting confined terminal");
        } else if before != history() {
            return 1;
        }
    }
    debug(b"history intact");
    if !legacy_shell(false) || !legacy_shell(true) {
        debug(b"legacy shell checks failed");
        return 1;
    }
    debug(b"legacy stderr unread and closed ok");
    if !broken_output()
        || !check_line(b"echo 'a b' '' -n >t/msg", false, 0, b"")
        || !read_file(b"t/msg", 32).is_ok_and(|bytes| bytes == b"a b  -n\n")
        || !check_line(b"kill 0 2>t/err", false, 2, b"")
        || !read_file(b"t/err", 64).is_ok_and(|bytes| bytes == b"shell: usage: kill <id>\n")
    {
        debug(b"echo checks failed");
        return 1;
    }
    debug(b"echo file and closed reader ok");
    if !process_checks() {
        debug(b"process checks failed");
        return 1;
    }
    debug(b"kill denied, granted, ended and stale ok");
    debug(b"screen");
    0
}

/// At the end of the fixture only, stand in for the shell to force a split
/// stderr line across window events. The real shell sends the same records.
fn split_output() -> bool {
    let mut buf = [0; CHUNK];
    let marker = [0; 9];
    let mut done = marker;
    done[1] = 1;
    done[8] = 0x80;
    if stderr(&marker) != 0 || stdout(&marker) != 0 || stdout(b"/ $ ") != 0
        || stdin(&mut buf) != 6 || &buf[..6] != b"probe\n"
        || stdout(&done) != 0 || stderr(b"partial") != 0 || stdout(b"/ $ ") != 0
    {
        return false;
    }
    // Any input before the supervisor's launcher barrier is a failure.
    for _ in 0..500 {
        if read_file(b"t/release", 1).is_ok() {
            break;
        }
        if wait_timeout(&[block().handles[1]], 50) != 1 {
            return false;
        }
    }
    if !read_file(b"t/release", 1).is_ok() || stderr(b" error") != 0 || stderr(&marker) != 0 {
        return false;
    }
    for line in [b"cat msg\n".as_slice(), b"echo check\n", b"done\n"] {
        if stdin(&mut buf) != line.len() as i64 || &buf[..line.len()] != line
            || stdout(b"accepted\n") != 0 || stderr(&marker) != 0
            || stdout(&done) != 0 || stdout(b"/ $ ") != 0
        {
            return false;
        }
    }
    debug(b"held input once");
    // Die without the matching stderr boundary after the window filled its
    // queue. No queued line should be published when the streams close.
    if stdin(&mut buf) != 5 || &buf[..5] != b"lost\n"
        || stdout(&done) != 0 || stderr(b"unfinished") != 0 || stdout(b"/ $ ") != 0
    {
        return false;
    }
    for _ in 0..500 {
        if read_file(b"t/exit", 1).is_ok() {
            debug(b"exit during held prompt");
            return true;
        }
        if wait_timeout(&[block().handles[1]], 50) != 1 {
            return false;
        }
    }
    false
}

/// A further boot of the installed disk. Use launcher requests only as barriers.
fn help_session(writer: (&[u8], &[u8]), shell: (&[u8], &[u8])) -> u32 {
    let mut h = [0; 4];
    if launch(b"\x02\0\0\0Term\0log\0/\0", 0, &mut h) != 0 {
        return 1;
    }
    close(h[1]);
    close(h[2]);
    debug(b"ready termhelp");
    for line in [b"key.terminal=Super+J".as_slice(), b"key.terminal="] {
        // As in GUI55, only a granted test writer can change a binding.
        let mut writer = [0; 4];
        if shell_take(&mut [0; 64]) <= 0
            || spawn(7, 0, &mut writer) != 0
            || process_grant(writer[0], GRANT_SETTINGS) != 0
            || send(writer[1], line) != 0
            || wait(writer[0]) != 0
        {
            debug(b"help remap failed");
            return 1;
        }
        for handle in &writer[..3] {
            close(*handle);
        }
        debug(line);
    }
    if wait(h[0]) != 0 || !read_file(b"t/src/msg", 64).is_ok_and(|b| b == b"saved\n")
        || !read_file(b"TermHistory.TXT", 8192).is_ok_and(|b| b.ends_with(b"nosuch\n")) {
        return 1;
    }
    debug(b"help draft and history intact");
    close(h[0]);
    if !panes_ended() || app_remove(b"shell") != 0 || !install(b"shell", 7, writer.0, writer.1)
        || launch(b"\x02\0\0\0Term\0log\0/\0", 0, &mut h) != 0 {
        return 1;
    }
    close(h[1]);
    close(h[2]);
    if shell_take(&mut [0; 64]) <= 0 || !put(b"t/release", b"1")
        || shell_take(&mut [0; 64]) <= 0 || !put(b"t/exit", b"1") || wait(h[0]) != 0
        || !panes_ended() || app_remove(b"shell") != 0 || !install(b"shell", SHELL, shell.0, shell.1)
        || !read_file(b"TermHistory.TXT", 8192).is_ok_and(|b| b.ends_with(b"probe\ncat msg\necho check\ndone\nlost\n"))
    {
        return 1;
    }
    debug(b"held input history intact");
    debug(b"screen");
    0
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a == [b"remap".as_slice()] {
        let mut buf = [0; CHUNK];
        let n = stdin(&mut buf);
        return u32::from(!buf.get(..n as usize).is_some_and(|line| settings_write(line) == 0));
    }
    if a.first() == Some(&b"shell".as_slice()) {
        return u32::from(!split_output());
    }
    if a.len() < 14 {
        debug(b"session: needs the size and crc of images 1 to 7");
        return 1;
    }
    let img = |i: u64| (a[2 * i as usize - 2], a[2 * i as usize - 1]);
    if read_file(b"t/msg", 32).is_ok() {
        return help_session(img(7), img(SHELL));
    }
    if read_file(b"t/src/notes.txt", 128).is_ok() {
        return reboot(img(TOOL), img(6));
    }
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
    let mut ok =
        project_create(b"Pkg") == 0 && project_create(b"t") == 0 && project_create(b"t/src") == 0;
    for (name, i) in apps {
        let (size, crc) = img(i);
        ok &= install(name, i, size, crc);
    }
    ok &= put(b"t/src/notes.txt", b"error b\nok\nerror a\nerror b\n");
    ok &= put(b"t/src/new file.txt", b"spaced name\n");
    ok &= put(
        b"colour",
        b"plain   build output   ...............................................\x1b[32mGREENREADY\x1b[0m plain\nbefore\x1b[2Jafter\n",
    );
    let mut history = b"Term history 1\n".to_vec();
    for i in 0..32 {
        history.extend_from_slice(alloc::format!("seed{i}\n").as_bytes());
    }
    ok &= put(b"TermHistory.TXT", &history);
    debug(if ok {
        b"session setup ok"
    } else {
        b"session setup failed"
    });
    debug(b"counts before");
    debug(b"ready ad12term");
    // Blocking in `shell_take` and `wait` lets the idle desk halt the processor (#508).
    let mut name = [0u8; 64];
    let mut running: Vec<u64> = Vec::new();
    while running.len() < 2 {
        let n = shell_take(&mut name);
        if n <= 0 {
            continue;
        }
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
            debug(&[b"launched ", name].concat());
        } else {
            debug(&[b"launch failed: ", name].concat());
        }
    }
    // An ended application's record goes with its handle.
    for p in running {
        let m = alloc::format!("ended with {}", wait(p));
        debug(m.as_bytes());
        close(p);
    }
    debug(b"counts after");
    debug(b"screen");
    0
}
