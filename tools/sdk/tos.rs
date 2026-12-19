//! The application SDK of the modern profile, version 1 (AD7, docs/AD7-Services.md): the ABI
//! note, the start block and its arguments, the system calls, the standard streams, files,
//! source-linked diagnostics, windows (AD11, docs/AD11-Windows.md), the clipboard and the
//! shell's launcher calls (AD12, docs/AD12-Shell.md; widgets: `desktop/src/ui.rs`), a global
//! allocator over
//! `map_anon` and a panic handler that reports the panic's source location. A `no_std`
//! application for `x86_64-unknown-none`
//! includes it with `#[path = ".../tools/sdk/tos.rs"] mod tos;`, defines `fn main() -> u32`
//! (its exit status) and is built as a static PIE (D15); no crate is involved.
#![allow(dead_code)]
extern crate alloc;
use alloc::vec::Vec;
use core::arch::asm;
use core::fmt::Write;

pub const E_NOSYS: i64 = -1;
pub const E_FAULT: i64 = -2;
pub const E_BADHANDLE: i64 = -3;
pub const E_RIGHTS: i64 = -4;
pub const E_LIMIT: i64 = -5;
pub const E_CLOSED: i64 = -6;
pub const E_INVAL: i64 = -8;
pub const E_NOENT: i64 = -9;
pub const E_IO: i64 = -10;
pub const E_EXIST: i64 = -11;
/// An install may replay on reboot. Verify the active version before retrying.
pub const E_RECOVERY: i64 = -12;

pub const SPAWN_STDERR: u64 = 1;
pub const LAUNCH_CHECK: u64 = 2;
/// [`launch`] flags of AD16 (docs/AD16-Policy.md): confine the child to the project its current
/// directory `/<project>` names, and with the second, read-only.
pub const LAUNCH_CONFINE: u64 = 4;
pub const LAUNCH_READ_ONLY: u64 = 8;
/// With `LAUNCH_CONFINE`: the confined child keeps [`tcp_connect`], if the launcher has it.
pub const LAUNCH_NET: u64 = 16;
pub const OPEN_READ: u64 = 1;
pub const OPEN_WRITE: u64 = 2;
/// [`open`] a file of the read-only SDK volume by its path from the volume's root (AD17 T6).
pub const OPEN_SDK: u64 = 4;
/// Bytes of a file the service writes at most (X1); a read returns at most `READ_MAX`.
pub const FILE_MAX: usize = 4 << 20;
pub const READ_MAX: usize = 64 << 10;
/// Bytes of one channel message, so of one stream write.
pub const CHUNK: usize = 4096;
pub const INFO: u32 = 0;
pub const WARNING: u32 = 1;
pub const ERROR: u32 = 2;

/// The ABI note the loader requires (I62): name `TempleOS`, type 1, ABI version 1.
#[repr(C, align(4))]
pub struct AbiNote {
    namesz: u32,
    descsz: u32,
    ty: u32,
    name: [u8; 12],
    version: u32,
}

#[used]
#[unsafe(link_section = ".note.templeos.abi")]
pub static ABI_NOTE: AbiNote = AbiNote {
    namesz: 9,
    descsz: 4,
    ty: 1,
    name: *b"TempleOS\0\0\0\0",
    version: 1,
};

/// The start block, version 1: the handles are standard output, input and error, then 0.
#[repr(C)]
pub struct StartBlock {
    pub version: u32,
    pub size: u32,
    pub pid: u32,
    pub syscall_version: u32,
    pub handles: [u64; 4],
    pub argc: u32,
    pub args_len: u32,
}

static mut BLOCK: *const StartBlock = core::ptr::null();

pub fn block() -> &'static StartBlock {
    // SAFETY: `_start` sets it once to the kernel's read-only page, before `main` runs.
    unsafe { &*BLOCK }
}

/// The start block's argument area, split at NUL: the arguments, then for a process that
/// `app_launch` started its current directory and environment; empty when the block is too
/// short to hold them.
fn area() -> (impl Iterator<Item = &'static [u8]>, usize) {
    let b = block();
    let ok = b.version == 1 && b.size as usize >= 56 + b.args_len as usize && b.args_len <= 4040;
    let len = if ok { b.args_len as usize } else { 0 };
    // SAFETY: `size` covers the arguments, which lie in the block's 4 KiB page after byte 56.
    let bytes =
        unsafe { core::slice::from_raw_parts((b as *const StartBlock as *const u8).add(56), len) };
    (
        bytes.split(|&c| c == 0),
        if ok { b.argc as usize } else { 0 },
    )
}

/// The arguments, each without its NUL.
pub fn args() -> impl Iterator<Item = &'static [u8]> {
    let (all, argc) = area();
    all.take(argc)
}

/// The current directory `app_launch` gave; None for a process started otherwise.
pub fn cwd() -> Option<&'static [u8]> {
    let (mut all, argc) = area();
    all.nth(argc).filter(|d| !d.is_empty())
}

/// The environment `app_launch` gave, `NAME=value` each.
pub fn env() -> impl Iterator<Item = &'static [u8]> {
    let (all, argc) = area();
    all.skip(argc + 1).filter(|e| !e.is_empty())
}

/// A system call with up to four arguments; `rcx` and `r11` are clobbered.
pub fn sc(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let r: i64;
    // SAFETY: `syscall` changes only rax, rcx and r11 and touches only the memory the
    // arguments name, which each wrapper passes valid.
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}

pub fn exit(status: u32) -> ! {
    sc(0, status as u64, 0, 0, 0);
    loop {}
}

/// A line in the kernel's log, `proc <pid>: <text>`.
pub fn debug(text: &[u8]) -> i64 {
    sc(1, text.as_ptr() as u64, text.len() as u64, 0, 0)
}

pub fn close(h: u64) -> i64 {
    sc(2, h, 0, 0, 0)
}

pub fn send(h: u64, m: &[u8]) -> i64 {
    sc(5, h, m.as_ptr() as u64, m.len() as u64, 0)
}

/// The next message, its length; `E_CLOSED` once the sender is gone and nothing is queued.
pub fn recv(h: u64, buf: &mut [u8]) -> i64 {
    sc(6, h, buf.as_mut_ptr() as u64, buf.len() as u64, 0)
}

pub fn wait(h: u64) -> i64 {
    sc(7, h, 0, 0, 0)
}

/// Ends the process `h` names (needs the cancel right); 0 at once.
pub fn cancel(h: u64) -> i64 {
    sc(8, h, 0, 0, 0)
}

/// Blocks until one of `handles` is ready (a message or a closed sender to receive, room or
/// a closed receiver to send, an ended process, a window with an event queued) and returns
/// the index of the first such.
pub fn wait_any(handles: &[u64]) -> i64 {
    sc(24, handles.as_ptr() as u64, handles.len() as u64, 0, 0)
}

/// [`wait_any`] without blocking: the index of the first ready handle, or `handles.len()` when
/// none is ready (AD12 terminal).
pub fn wait_poll(handles: &[u64]) -> i64 {
    sc(24, handles.as_ptr() as u64, handles.len() as u64, 1, 0)
}

/// [`wait_any`] that gives up after `ms` milliseconds, 1 to 60,000, and then returns
/// `handles.len()`; `E_INVAL` for another time (GUI27).
pub fn wait_timeout(handles: &[u64], ms: u64) -> i64 {
    sc(24, handles.as_ptr() as u64, handles.len() as u64, 2, ms)
}

/// Supervisor only: `out` gets the process handle, its standard input's send end, its
/// standard output's receive end and, with `SPAWN_STDERR`, its standard error's.
pub fn spawn(index: u64, flags: u64, out: &mut [u64; 4]) -> i64 {
    sc(9, index, out.as_mut_ptr() as u64, flags, 0)
}

/// `process_spawn_grant` (call 39, X2): `spawn` with a memory bound of `mib` MiB, at least 16;
/// the supervisor only.
pub fn spawn_grant(index: u64, flags: u64, out: &mut [u64; 4], mib: u64) -> i64 {
    sc(39, index, out.as_mut_ptr() as u64, flags, mib)
}

/// AD19 updates (U5, docs/AD19-Update.md "The two calls"), the supervisor only:
/// `update_stage` (call 37) with its operation and bytes, and `boot_slot` (call 38) with its
/// operation, slot and the buffer `STATUS` fills with `STATUS_LEN` bytes.
pub const STAGE_BEGIN: u64 = 0;
pub const STAGE_DATA: u64 = 1;
pub const STAGE_END: u64 = 2;
pub const STAGE_ABORT: u64 = 3;
pub const SLOT_STATUS: u64 = 0;
pub const SLOT_ACTIVATE: u64 = 1;
pub const SLOT_CONFIRM: u64 = 2;
pub const STATUS_LEN: usize = 680;

pub fn update_stage(op: u64, data: &[u8]) -> i64 {
    sc(37, op, data.as_ptr() as u64, data.len() as u64, 0)
}

pub fn boot_slot(op: u64, slot: u64, buf: &mut [u8]) -> i64 {
    sc(38, op, slot, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// Live supervisor only. List disk `disk` (0) or install Adam (1) or Eve (2).
/// E_RECOVERY means the protective MBR may have persisted.
pub const SYSTEM_INSTALL: u64 = 54;

pub fn system_install(op: u64, disk: u64, row: &mut [u8]) -> i64 {
    sc(
        SYSTEM_INSTALL,
        op,
        disk,
        row.as_mut_ptr() as u64,
        row.len() as u64,
    )
}

/// Writes all of `bytes` to stream `h` in messages of at most [`CHUNK`] bytes; 0 or an error.
pub fn write_all(h: u64, bytes: &[u8]) -> i64 {
    for c in bytes.chunks(CHUNK) {
        let r = send(h, c);
        if r < 0 {
            return r;
        }
    }
    0
}

pub fn stdout(bytes: &[u8]) -> i64 {
    write_all(block().handles[0], bytes)
}

pub fn stderr(bytes: &[u8]) -> i64 {
    write_all(block().handles[2], bytes)
}

/// The next chunk of standard input; `E_CLOSED` at its end.
pub fn stdin(buf: &mut [u8; CHUNK]) -> i64 {
    recv(block().handles[1], buf)
}

/// Opens `name` in the file service's directory; the handle or an error.
pub fn open(name: &[u8], mode: u64) -> Result<u64, i64> {
    let mut h = 0u64;
    let r = sc(
        12,
        name.as_ptr() as u64,
        name.len() as u64,
        mode,
        &mut h as *mut u64 as u64,
    );
    if r < 0 { Err(r) } else { Ok(h) }
}

/// Reads from the position on, at most `READ_MAX` bytes; 0 at the end.
pub fn read(h: u64, buf: &mut [u8]) -> i64 {
    sc(13, h, buf.as_mut_ptr() as u64, buf.len() as u64, 0)
}

/// Reads at `off`, at most `READ_MAX` bytes; the position stays. 0 at or past the end.
pub fn read_at(h: u64, off: u64, buf: &mut [u8]) -> i64 {
    sc(36, h, off, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// The whole file `name`, read `READ_MAX` bytes at a time; `E_LIMIT` past `max` bytes.
pub fn read_file(name: &[u8], max: usize) -> Result<Vec<u8>, i64> {
    let h = open(name, OPEN_READ)?;
    let mut data = Vec::new();
    let r = loop {
        let len = data.len();
        if len > max {
            break Err(E_LIMIT);
        }
        // Doubling, but never past what `max` needs, so the 16 MiB a process has holds the copy.
        let want = (2 * len).clamp(len + READ_MAX, max + READ_MAX + 1);
        data.reserve_exact(want - len);
        data.resize(len + READ_MAX, 0);
        let n = read(h, &mut data[len..]);
        data.truncate(len + n.max(0) as usize);
        match n {
            0 => break Ok(()),
            n if n < 0 => break Err(n),
            _ => {}
        }
    };
    close(h);
    r.map(|()| data)
}

/// Appends; the file is written when its handle is closed, and only then.
pub fn write(h: u64, bytes: &[u8]) -> i64 {
    sc(14, h, bytes.as_ptr() as u64, bytes.len() as u64, 0)
}

/// Makes the project `name`, a directory of the file service whose files are `name/<file>`
/// (AD8, docs/AD8-Install.md); `E_EXIST` when the name is taken.
pub fn project_create(name: &[u8]) -> i64 {
    sc(16, name.as_ptr() as u64, name.len() as u64, 0, 0)
}

/// Copies the project's files into its next checkpoint; the checkpoint's number, from 1.
pub fn checkpoint(project: &[u8]) -> i64 {
    sc(17, project.as_ptr() as u64, project.len() as u64, 0, 0)
}

/// The project's files become those of its checkpoint `n`.
pub fn restore(project: &[u8], n: u64) -> i64 {
    sc(18, project.as_ptr() as u64, project.len() as u64, n, 0)
}

/// Supervisor only: installs image `index` of `/Modern/Run.TXT` as the application the
/// project's `App.TXT` describes.
pub fn app_install(project: &[u8], index: u64) -> i64 {
    sc(19, project.as_ptr() as u64, project.len() as u64, index, 0)
}

/// Supervisor only: [`spawn`] of the installed application `name`, or of a launcher entry
/// [`shell_take`] gave: a name, a NUL and a file path, which starts the application with the
/// arguments name and path.
pub fn app_spawn(name: &[u8], flags: u64, out: &mut [u64; 4]) -> i64 {
    sc(
        20,
        name.as_ptr() as u64,
        name.len() as u64,
        out.as_mut_ptr() as u64,
        flags,
    )
}

/// Starts the installed application named by the request's first argument (AD9): `req` is
/// `argc: u32` and then the arguments, the current directory and the `NAME=value` environment,
/// each ending in NUL. `out` as for [`spawn`]; with `LAUNCH_CHECK` it only checks that the
/// application is installed.
pub fn launch(req: &[u8], flags: u64, out: &mut [u64; 4]) -> i64 {
    sc(
        22,
        req.as_ptr() as u64,
        req.len() as u64,
        out.as_mut_ptr() as u64,
        flags,
    )
}

/// The entries of the file service's directory (`name` empty) or of the project `name`: a
/// kind byte (`d` or `f`), the name and a NUL each. Their length, or an error.
pub fn dir_list(name: &[u8], buf: &mut [u8]) -> i64 {
    sc(
        23,
        name.as_ptr() as u64,
        name.len() as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
    )
}

/// Removes the file `name` or the project `name` when it holds nothing (AD10); `E_EXIST`
/// for a project that holds an entry.
pub fn remove(name: &[u8]) -> i64 {
    sc(32, name.as_ptr() as u64, name.len() as u64, 0, 0)
}

/// Gives the file or project `from` the path `to` in one transaction (AD10), replacing a file
/// `to`; a project stays in the file service's directory.
pub fn rename(from: &[u8], to: &[u8]) -> i64 {
    sc(
        33,
        from.as_ptr() as u64,
        from.len() as u64,
        to.as_ptr() as u64,
        to.len() as u64,
    )
}

/// Files one [`files_write`] writes at most, and the bytes of their contents together.
pub const FILES_MAX: usize = 8;
pub const FILES_BYTES: usize = 1 << 20;

/// Writes `files`, each a file service path and its new content, in one transaction (call 40,
/// I93): after a crash all or none of them have the new contents. The number written.
pub fn files_write(files: &[(&[u8], &[u8])]) -> i64 {
    let mut r = Vec::new();
    for (p, d) in files {
        r.extend_from_slice(&(p.len() as u16).to_le_bytes());
        r.extend_from_slice(&(d.len() as u32).to_le_bytes());
        r.extend_from_slice(p);
        r.extend_from_slice(d);
    }
    sc(40, r.as_ptr() as u64, r.len() as u64, 0, 0)
}

/// Create the absent parent directory and its initial file together (59/6).
/// The grandparent must exist. An occupied directory name returns E_EXIST.
pub fn directory_init(path: &[u8], data: &[u8]) -> i64 {
    if !(1..=512).contains(&data.len()) {
        return E_INVAL;
    }
    sc(
        59,
        path.as_ptr() as u64,
        path.len() as u64,
        data.as_ptr() as u64,
        6 | ((data.len() as u64) << 8),
    )
}

/// Change one file only if it still has the expected bytes (call 60).
/// None means absence, Some(&[]) an empty file. Returns 0, E_EXIST on
/// conflict, or a service error. A deletion requires a present expectation.
pub fn file_change(path: &[u8], expected: Option<&[u8]>, replacement: Option<&[u8]>) -> i64 {
    let old = expected.unwrap_or_default();
    let new = replacement.unwrap_or_default();
    if old.len() > FILE_MAX || new.len() > FILES_BYTES {
        return E_LIMIT;
    }
    let len = |v: Option<&[u8]>| v.map_or(u32::MAX, |b| b.len() as u32) as u64;
    let word = len(expected) | (len(replacement) << 32);
    let mut data = Vec::new();
    if data.try_reserve_exact(old.len() + new.len()).is_err() {
        return E_LIMIT;
    }
    data.extend_from_slice(old);
    data.extend_from_slice(new);
    sc(60, path.as_ptr() as u64, path.len() as u64, data.as_ptr() as u64, word)
}

/// Supervisor only: removes the installed application `name`.
pub fn app_remove(name: &[u8]) -> i64 {
    sc(21, name.as_ptr() as u64, name.len() as u64, 0, 0)
}

/// Gives up the rest of the time slice.
pub fn yield_now() -> i64 {
    sc(3, 0, 0, 0, 0)
}

/// `clock_time` (34): Unix seconds from the RTC, taken as UTC; `None` when the clock reads no
/// valid date (docs/AD13-TLS.md). The type `tls::config` takes as its clock.
pub fn clock_time() -> Option<u64> {
    u64::try_from(sc(34, 0, 0, 0, 0)).ok()
}

/// `tcp_connect` (35): a TCP connection to `ip:port`, as a channel pair the kernel relays
/// (docs/AD13-TLS.md): [`send`] to the first handle writes to the peer, [`recv`] from the
/// second reads, `E_CLOSED` after the peer's FIN, and [`close`] of the first sends FIN.
pub fn tcp_connect(ip: [u8; 4], port: u16) -> Result<[u64; 2], i64> {
    let mut out = [0u64; 2];
    let r = sc(35, u32::from_be_bytes(ip).into(), port.into(), out.as_mut_ptr() as u64, 0);
    if r < 0 { Err(r) } else { Ok(out) }
}

/// The most addresses `dns_resolve` writes: `klib::sys::DNS_MAX`, part of the ABI.
pub const DNS_MAX: usize = 8;

/// `dns_resolve` (call 44, AD13): the IPv4 addresses of `name` from the lease's DNS server,
/// at most 8; waits up to 7 s. `E_NOENT` when the name has none, `E_LIMIT` before the lease
/// or while another query runs, `E_IO` on a timeout or a truncated answer.
pub fn dns_resolve(name: &[u8]) -> Result<Vec<[u8; 4]>, i64> {
    let mut out = [[0u8; 4]; DNS_MAX];
    let r = sc(44, name.as_ptr() as u64, name.len() as u64, out.as_mut_ptr() as u64, 0);
    if r < 0 { Err(r) } else { Ok(out[..r as usize].to_vec()) }
}

/// The process and resource calls (GUI26, #377); `klib/src/procs.rs`, included by `#[path]`,
/// reads their records. `process_list` (43) writes the list header and as many records as
/// `buf` holds, and returns how many; a confined process sees only itself.
pub fn process_list(buf: &mut [u8]) -> i64 {
    sc(43, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

/// `system_totals` (45): the totals record, 80 bytes in version 1; `E_RIGHTS` when confined.
pub fn system_totals(buf: &mut [u8]) -> i64 {
    sc(45, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

/// `process_end` (46): ends process `pid`; the supervisor, or a process it granted the right.
pub fn process_end(pid: u64) -> i64 {
    sc(46, pid, 0, 0, 0)
}

/// Call 47, supervisor only. Right 1 permits process_end, 4 permits settings_write.
pub fn process_grant(h: u64, right: u64) -> i64 {
    sc(47, h, right, 0, 0)
}

/// The system log (AD25, #445); `klib/src/syslog.rs`, included by `#[path]`, reads its
/// records. `log_read` (48) writes the header and the records from sequence `from` on that
/// `buf` holds, and returns how many; a confined process sees only its own.
pub fn log_read(buf: &mut [u8], from: u64) -> i64 {
    sc(48, buf.as_mut_ptr() as u64, buf.len() as u64, from, 0)
}

/// `app_source` (49): the installed application's source record, `source 1`, `project <name>`
/// and `image project|boot <index>`, into `buf`; its length. `E_RIGHTS` when confined,
/// `E_NOENT` without a record.
pub fn app_source(name: &[u8], buf: &mut [u8]) -> i64 {
    sc(49, name.as_ptr() as u64, name.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// Call 55 returns up to 64 installed names in byte order, each followed by NUL.
/// E_RIGHTS when confined, E_LIMIT on overflow or short output. No partial copy.
pub const APP_LIST_MAX: usize = 64 * 38;
pub fn app_list(buf: &mut [u8]) -> i64 {
    sc(55, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

pub const GRANT_SETTINGS: u64 = 4;
pub const SETTINGS_MAX: usize = 64;

/// Canonical utc_offset_minutes=N line including LF. Returns bytes copied.
pub fn settings_read(buf: &mut [u8]) -> i64 {
    sc(56, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

/// One line with LF. Keys theme and accent return their effective names.
/// For the key `open.<ending>` the application chosen
/// for that file ending (GUI32); E_NOENT when none is chosen. Returns bytes copied.
pub fn settings_get(key: &[u8], buf: &mut [u8]) -> i64 {
    sc(56, buf.as_mut_ptr() as u64, buf.len() as u64, key.as_ptr() as u64, key.len() as u64)
}

/// Change one setting: utc_offset_minutes=N (minutes east of UTC, -720..=840),
/// theme=dark|light|high-contrast, accent=blue|green|orange|purple,
/// or open.<ending>=<app> to choose the application for a file ending that
/// several open, open.<ending>= to clear the choice (GUI32, at most 8 kept).
/// Requires writable journaled C. On E_RECOVERY reboot and reread after
/// replay. Errors leave the current session and window events unchanged.
pub fn settings_write(line: &[u8]) -> i64 {
    sc(57, line.as_ptr() as u64, line.len() as u64, 0, 0)
}

/// Window event kinds, the first `u32` of a record.
pub const EV_KEY: u32 = 1;
pub const EV_POINTER: u32 = 2;
pub const EV_FOCUS: u32 = 3;
pub const EV_RESIZE: u32 = 4;
/// The user asked to close the window; the application decides (GUI3).
pub const EV_CLOSE: u32 = 5;
/// Mouse wheel steps over the window: pointer x, y as `i32` in content coordinates, steps as
/// `i32`, positive toward the user (GUI9).
pub const EV_WHEEL: u32 = 6;
/// Coalesced change. Read the latest settings with settings_read.
pub const EV_SETTINGS: u32 = 7;
/// Modifier bits of a key event, and the arrow codes: copies of `desktop/src/ui.rs`'s, which
/// `tools/fixtures/ad12/notes.rs` checks at build time.
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 2;
pub const MOD_ALT: u32 = 4;
pub const MOD_SUPER: u32 = 8;
pub const K_UP: u32 = 0x100;
pub const K_DOWN: u32 = 0x101;
pub const K_LEFT: u32 = 0x102;
pub const K_RIGHT: u32 = 0x103;

/// A window of `w` by `h` logical pixels, on top and focused; its handle.
pub fn window_create(w: u64, h: u64) -> Result<u64, i64> {
    let mut hd = 0u64;
    let r = sc(25, w, h, &mut hd as *mut u64 as u64, 0);
    if r < 0 { Err(r) } else { Ok(hd) }
}

pub const WS_CHILD: u64 = 3;
pub const WS_MENU: u64 = 4;
pub const WS_MODAL: u64 = 5;

/// [x, y, width, height] relative to the parent's content. Close the handle even after
/// dismissal (outside press for a menu, parent closed for any child), when events return E_BADHANDLE.
pub fn window_child(parent: u64, kind: u64, rect: [i32; 4]) -> Result<u64, i64> {
    if !matches!(kind, WS_CHILD | WS_MENU | WS_MODAL) {
        return Err(E_INVAL);
    }
    let mut hd = 0u64;
    let r = sc(50, parent, kind, rect.as_ptr() as u64, &mut hd as *mut u64 as u64);
    if r < 0 { Err(r) } else { Ok(hd) }
}

/// Copies `px`, `0xRRGGBB` pixels `w` a line, into the window's content at `(x, y)`.
pub fn window_draw(h: u64, x: u32, y: u32, w: u32, px: &[u32]) -> i64 {
    let rows = if w == 0 { 0 } else { px.len() / w as usize };
    let rect = [x, y, w, rows as u32];
    sc(
        26,
        h,
        rect.as_ptr() as u64,
        px.as_ptr() as u64,
        (px.len() * 4) as u64,
    )
}

/// The window's next event as kind and three fields (key: code, modifiers; pointer: x, y as
/// `i32`, buttons; focus: 1 or 0; resize: width, height); `Ok(None)` when none is queued.
pub fn window_event(h: u64) -> Result<Option<[u32; 4]>, i64> {
    let mut rec = [0u32; 4];
    match sc(27, h, rec.as_mut_ptr() as u64, 0, 0) {
        r if r < 0 => Err(r),
        0 => Ok(None),
        _ => Ok(Some(rec)),
    }
}

/// Bytes of a window's title at most.
pub const TITLE_MAX: usize = 64;

/// Sets the window's title (GUI1, docs/AD11-Windows.md): 1 to [`TITLE_MAX`] bytes of printable
/// ASCII, else `E_INVAL` and the title is unchanged. A window starts with its application's name.
pub fn window_title(h: u64, title: &[u8]) -> i64 {
    sc(42, h, title.as_ptr() as u64, title.len() as u64, 0)
}

/// Bytes the clipboard holds at most.
pub const CLIP_MAX: usize = 64 << 10;

/// Puts a copy of `bytes` on the clipboard (AD12, docs/AD12-Shell.md); 0, `E_RIGHTS` unless a
/// window of the caller has the focus, `E_LIMIT` past [`CLIP_MAX`] (the clipboard is unchanged).
pub fn clip_set(bytes: &[u8]) -> i64 {
    sc(28, bytes.as_ptr() as u64, bytes.len() as u64, 0, 0)
}

/// Copies as much of the clipboard as `buf` holds; the clipboard's length, `E_RIGHTS` unless a
/// window of the caller has the focus.
pub fn clip_get(buf: &mut [u8]) -> i64 {
    sc(29, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

/// Supervisor only: blocks until the launcher asks for an application, and returns the
/// length of its entry: the name, or for [`app_open`] the name, a NUL and the file's path.
/// A buffer of `ENTRY_MAX` bytes holds every entry.
pub fn shell_take(buf: &mut [u8]) -> i64 {
    sc(30, buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0)
}

/// [`shell_take`] without blocking: 0 when none is queued.
pub fn shell_poll(buf: &mut [u8]) -> i64 {
    sc(30, buf.as_mut_ptr() as u64, buf.len() as u64, 1, 0)
}

/// Bytes of a launcher entry at most: a 37-byte name, a NUL and a 75-byte file path.
pub const ENTRY_MAX: usize = 113;

pub const POWER_OFF: u64 = 0;
pub const POWER_RESTART: u64 = 1;
/// Saves `C:/Modern/Profile.TXT` `compatibility` first: an installed QEMU system only, `E_IO`
/// elsewhere.
pub const POWER_COMPAT: u64 = 2;

/// Supervisor only (GUI20): commits drive C, then turns the machine off or restarts it. Returns
/// only on failure: `E_RIGHTS` for any other caller, `E_INVAL` for another kind, `E_IO`.
pub fn power(kind: u64) -> i64 {
    sc(64, kind, 0, 0, 0)
}

/// The kind a [`shell_take`] entry from the desk's power menu asks for, `None` for a launch.
pub fn power_request(entry: &[u8]) -> Option<u64> {
    match entry {
        [0, k @ b'0'..=b'2'] => Some(u64::from(k - b'0')),
        _ => None,
    }
}

/// Declares whether window `h` holds unsaved work, which the power menu asks about first.
pub fn window_unsaved(h: u64, unsaved: bool) -> i64 {
    sc(50, h, 6, u64::from(unsaved), 0)
}

/// Unconfined processes: opens the file at the file service path `path` in the installed
/// application whose manifest names its ending (`opens=`), the settings' choice when several
/// do (GUI32). The session supervisor starts it with the path as its argument. E_NOENT
/// when no application opens the ending, E_LIMIT when four launches wait, E_INVAL for a bad
/// path, E_RIGHTS when confined.
pub fn app_open(path: &[u8]) -> i64 {
    sc(58, path.as_ptr() as u64, path.len() as u64, 0, 0)
}

/// Post 1..=32 printable ASCII title bytes and 1..=64 text bytes, once per second.
pub fn notify(title: &[u8], text: &[u8]) -> i64 {
    sc(53, title.as_ptr() as u64, title.len() as u64, text.as_ptr() as u64, text.len() as u64)
}

/// Supervisor only: post a shell notification of at most 64 bytes.
pub fn shell_notice(text: &[u8]) -> i64 {
    sc(31, text.as_ptr() as u64, text.len() as u64, 0, 0)
}

/// Reports a diagnostic at `file:line:column`. The path loses a drive and its separators become
/// `/`; other bytes the record refuses become `_` in the path and `?` in the text, which is cut
/// at 256 bytes.
pub fn diagnose(level: u32, file: &str, line: u32, column: u32, text: &[u8]) -> i64 {
    let mut rec = [0u8; 20 + 128 + 256];
    let file = file.as_bytes();
    let file = match file.iter().position(|&c| c == b':') {
        Some(i) => &file[i + 1..],
        None => file,
    };
    let file = match &file[file.len().saturating_sub(128)..] {
        [] => b"unknown",
        f => f,
    };
    let text = match &text[..text.len().min(256)] {
        [] => b"?",
        t => t,
    };
    for (i, v) in [1, level, line, column].into_iter().enumerate() {
        rec[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    rec[16..18].copy_from_slice(&(file.len() as u16).to_le_bytes());
    rec[18..20].copy_from_slice(&(text.len() as u16).to_le_bytes());
    for (d, &c) in rec[20..].iter_mut().zip(file) {
        *d = match c {
            b'\\' => b'/',
            c if c.is_ascii_alphanumeric() || b"_.-/".contains(&c) => c,
            _ => b'_',
        };
    }
    for (d, &c) in rec[20 + file.len()..].iter_mut().zip(text) {
        *d = if (0x20..=0x7E).contains(&c) { c } else { b'?' };
    }
    let n = 20 + file.len() + text.len();
    sc(15, rec.as_ptr() as u64, n as u64, 0, 0)
}

/// [`diagnose`] at the caller's source location.
#[track_caller]
pub fn report(level: u32, text: &[u8]) -> i64 {
    let at = core::panic::Location::caller();
    diagnose(level, at.file(), at.line(), at.column(), text)
}

/// The global allocator: every allocation is its own `map_anon` region and every free its
/// `unmap`. shortcut: a page per allocation and at most 4 KiB alignment, so at most 4,096
/// live allocations in the 16 MiB bound; a heap inside larger regions when an application
/// needs many small ones.
pub struct Pages;

// SAFETY: `map_anon` returns zero-filled pages of at least `size` bytes that no other
// allocation shares, page-aligned, so any alignment up to 4 KiB holds; larger alignments
// get null. `dealloc` unmaps exactly the length `alloc` mapped, and the kernel unmaps
// whole pages only.
unsafe impl core::alloc::GlobalAlloc for Pages {
    unsafe fn alloc(&self, l: core::alloc::Layout) -> *mut u8 {
        if l.align() > 4096 {
            return core::ptr::null_mut();
        }
        let a = sc(10, l.size().max(1) as u64, 0, 0, 0);
        if a < 0 {
            core::ptr::null_mut()
        } else {
            a as *mut u8
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: core::alloc::Layout) {
        sc(11, p as u64, l.size().max(1) as u64, 0, 0);
    }
}

/// An application built with `--cfg tos_heap` brings its own allocator (the AD17 runtime does,
/// for millions of small allocations); it may build it on [`Pages`].
#[cfg(not(tos_heap))]
#[global_allocator]
static ALLOC: Pages = Pages;

/// A panic ends the application with status 101 after reporting its message at its source
/// location as an error diagnostic.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    struct Buf([u8; 256], usize);
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &c in s.as_bytes() {
                if self.1 < self.0.len() {
                    self.0[self.1] = c;
                    self.1 += 1;
                }
            }
            Ok(())
        }
    }
    let mut b = Buf([0; 256], 0);
    let _ = write!(b, "panic: {}", info.message());
    match info.location() {
        Some(at) => diagnose(ERROR, at.file(), at.line(), at.column(), &b.0[..b.1]),
        None => diagnose(ERROR, "unknown", 0, 0, &b.0[..b.1]),
    };
    exit(101)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: *const StartBlock) -> ! {
    // SAFETY: the only write, before anything reads it.
    unsafe { BLOCK = block };
    exit(crate::main())
}
