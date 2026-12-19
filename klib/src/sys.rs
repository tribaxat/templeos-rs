//! Version 1 of the modern profile's system-call interface (AD6, I54): the call numbers the
//! kernel implements, the error codes, the terminal record codes of `process_wait` and the
//! start block. docs/AD6-Process-Contract.md is the specification.

/// The interface version the start block reports.
pub const VERSION: u32 = 1;

pub const EXIT: u64 = 0;
pub const DEBUG_WRITE: u64 = 1;
pub const HANDLE_CLOSE: u64 = 2;
pub const YIELD: u64 = 3;
pub const CHANNEL_CREATE: u64 = 4;
pub const CHANNEL_SEND: u64 = 5;
pub const CHANNEL_RECV: u64 = 6;
pub const PROCESS_WAIT: u64 = 7;
pub const PROCESS_CANCEL: u64 = 8;
pub const PROCESS_SPAWN: u64 = 9;
pub const MAP_ANON: u64 = 10;
pub const UNMAP: u64 = 11;
/// The services of AD7 (#41, docs/AD7-Services.md), appended to version 1.
pub const FILE_OPEN: u64 = 12;
pub const FILE_READ: u64 = 13;
pub const FILE_WRITE: u64 = 14;
pub const DIAGNOSE: u64 = 15;
/// The workspace and installation services of AD8 (#43, docs/AD8-Install.md), appended to
/// version 1.
pub const PROJECT_CREATE: u64 = 16;
pub const CHECKPOINT: u64 = 17;
pub const RESTORE: u64 = 18;
pub const APP_INSTALL: u64 = 19;
pub const APP_SPAWN: u64 = 20;
pub const APP_REMOVE: u64 = 21;
/// The shell's calls of AD9 (#44, docs/AD9-Shell-Contract.md), appended to version 1.
pub const APP_LAUNCH: u64 = 22;
pub const DIR_LIST: u64 = 23;
pub const HANDLE_WAIT: u64 = 24;
/// The window service of AD11 (#49, docs/AD11-Windows.md), appended to version 1.
pub const WINDOW_CREATE: u64 = 25;
pub const WINDOW_DRAW: u64 = 26;
pub const WINDOW_EVENT: u64 = 27;
/// The clipboard and the desktop shell of AD12 (#50, docs/AD12-Shell.md), appended to version 1.
pub const CLIP_SET: u64 = 28;
pub const CLIP_GET: u64 = 29;
pub const SHELL_TAKE: u64 = 30;
pub const SHELL_NOTICE: u64 = 31;
/// Bytes the clipboard holds at most.
pub const CLIP_MAX: usize = 64 << 10;
/// The file commands' calls of AD10 (#46, docs/AD10-Files-Contract.md), appended to version 1.
pub const FILE_REMOVE: u64 = 32;
pub const FILE_RENAME: u64 = 33;
/// The wall clock and the TCP service of AD13 (#55, docs/AD13-TLS.md), appended to version 1.
pub const CLOCK_TIME: u64 = 34;
pub const TCP_CONNECT: u64 = 35;
/// Large files (X1, #301, docs/AD7-Services.md), appended to version 1: a read at an offset.
pub const FILE_READ_AT: u64 = 36;
/// Staging and activation of AD19 updates (U5, #310, docs/AD19-Update.md), appended to
/// version 1: the supervisor only.
pub const UPDATE_STAGE: u64 = 37;
pub const BOOT_SLOT: u64 = 38;
/// Memory by grant (X2, #321, docs/AD6-Process-Contract.md), appended to version 1:
/// `process_spawn` with the child's memory bound in MiB, the supervisor only.
pub const PROCESS_SPAWN_GRANT: u64 = 39;
/// Several files written in one transaction (I93, docs/AD7-Services.md), appended to
/// version 1: `files_write(request, len)` with `app::files_request`'s request.
pub const FILES_WRITE: u64 = 40;
/// A window's title (GUI1, #352, docs/AD11-Windows.md), appended to version 1:
/// `window_title(h, ptr, len)`.
pub const WINDOW_TITLE: u64 = 42;
/// The process and resource calls (GUI26, #377, docs/AD6-Process-Contract.md), appended to
/// version 1, with `klib::procs`'s records: `process_list(buf, cap)`, `system_totals(out, cap)`,
/// `process_end(pid)` and the supervisor's `process_grant(h, right)`.
pub const PROCESS_LIST: u64 = 43;
pub const SYSTEM_TOTALS: u64 = 45;
pub const PROCESS_END: u64 = 46;
pub const PROCESS_GRANT: u64 = 47;
/// The system log and the source record of an installed application (AD25, #445,
/// docs/AD6-Process-Contract.md, I113), appended to version 1: `log_read(buf, cap, from)` with
/// `klib::syslog`'s records, and `app_source(name, len, buf, cap)`.
pub const LOG_READ: u64 = 48;
pub const APP_SOURCE: u64 = 49;
/// A window's minimum size and text area (GUI8, #359, docs/AD11-Windows.md), appended to
/// version 1: `window_set(h, what, a, b)` with `what` one of these.
pub const WINDOW_SET: u64 = 50;
/// `a` by `b` is the smallest content a resize leaves.
pub const WS_MIN: u64 = 1;
/// The pointer is a text bar over the content's `x | y << 32` (`a`) by `w | h << 32` (`b`).
pub const WS_TEXT: u64 = 2;
/// Create a child of the supplied window. a points to [x, y, width, height], b to the handle.
pub const WS_CHILD: u64 = 3;
pub const WS_MENU: u64 = 4;
pub const WS_MODAL: u64 = 5;
/// The return to the previous version of an installed application (AD18, #63,
/// docs/AD18-Packages.md, I116), appended to version 1: `app_previous(name, len)`, the supervisor
/// only.
pub const APP_PREVIOUS: u64 = 51;
/// The `.XFILE` package of AD18 (D27, I116), appended to version 1: `app_export(name, len, to,
/// tlen)`, the supervisor only, and `app_install`'s index `INSTALL_PACKAGE`, which installs the
/// package its first argument names (`<project>/<file>`).
pub const APP_EXPORT: u64 = 52;
/// Post a desktop notification (title pointer and length, text pointer and length).
pub const NOTIFY: u64 = 53;
/// Live supervisor only. Query a zero-based disk (0), install Adam (1) or Eve (2).
pub const SYSTEM_INSTALL: u64 = 54;
/// Installed application names, for unconfined callers (GUI49).
pub const APP_LIST: u64 = 55;
pub const SETTINGS_READ: u64 = 56;
pub const SETTINGS_WRITE: u64 = 57;
/// Bytes of a line call 57 takes, and of a key call 56 takes, at most (GUI32).
pub const SETTINGS_MAX: usize = 64;
/// Queues a file for the launcher with the application that opens its ending (GUI32):
/// `app_open(path, len)`.
pub const APP_OPEN: u64 = 58;
/// GUI31: workspace(path, len, record, operation). See AD7-Services.
pub const WORKSPACE: u64 = 59;
/// Conditional single-file mutation. Low word: expected length, high: replacement.
/// u32::MAX means absent in either position. Zero means a present empty file.
pub const FILE_CHANGE: u64 = 60;
/// AD22 (#642, docs/AD22-Driver-Agent.md): `device_grant(bdf, out)` grants the one admitted
/// PCI function behind the IOMMU to a process the supervisor granted `GRANT_DEVICE`. It maps
/// the function's BAR at `grant::WINDOW` and writes three words to `out`: the BAR's address,
/// its bytes and, in a development build, the fixture's sentinel page. Returns a handle.
pub const DEVICE_GRANT: u64 = 61;
/// `dma_alloc(handle, pages, out)`: zeroed pages reachable by the granted device and the
/// holder only; writes their user and device addresses to `out`, two words.
pub const DMA_ALLOC: u64 = 62;
/// AD23 (#643, docs/AD23-Workbench.md): `pci_list(out, max)` writes two words per PCI function,
/// at most `max` (at most 256) functions, for a process holding `GRANT_DEVICE`: the address
/// and the identity of `pci::Function::words`. Returns the number of functions found, which may
/// exceed `max`. Reads configuration headers only, which has no side effects.
pub const PCI_LIST: u64 = 63;
/// `process_grant`'s right to ask for a device grant.
pub const GRANT_DEVICE: u64 = 8;
/// The power call (GUI20, #371, docs/AD12-Shell.md#power-menu-gui20), appended to version 1:
/// `power(kind)`, the supervisor only. It commits drive C's journal, then turns the machine
/// off or restarts it through ACPI. It returns only on failure. Kind 2, GUI20's restart into the
/// compatibility profile, was removed with Adam from shipped kernels (#775) and is refused.
/// 64: call 63 is AD23's `pci_list` (#643).
pub const POWER: u64 = 64;
pub const POWER_OFF: u64 = 0;
pub const POWER_RESTART: u64 = 1;
/// The boot profile an installed modern system's next boots use, unless the boot selector's
/// menu forced one (I54, GUI20). Nothing in Eve writes it since #775.
pub const PROFILE_PATH: &[u8] = b"C:/Modern/Profile.TXT";
/// `window_set`'s `what` (GUI20): `a` 1 declares that the window holds unsaved work, 0 that it
/// does not; `b` must be 0. The power menu asks before it powers off such a session.
pub const WS_UNSAVED: u64 = 6;

/// The power call's checks, in order: the caller first, so a process other than the supervisor
/// learns nothing about the kinds (`E_RIGHTS`), then the kind (`E_INVAL`).
pub fn power_kind(kind: u64, supervisor: bool) -> Result<u64, i64> {
    match kind {
        _ if !supervisor => Err(E_RIGHTS),
        POWER_OFF | POWER_RESTART => Ok(kind),
        _ => Err(E_INVAL),
    }
}

/// The launcher entry by which the desk's power menu asks the supervisor for `power(kind)`. No
/// application name starts with NUL, so `shell_take` never confuses it with a launch.
pub fn power_entry(kind: u64) -> [u8; 2] {
    [0, b'0'.wrapping_add(u8::try_from(kind).unwrap_or(u8::MAX))]
}

/// The kind of a launcher entry from `power_entry`, `None` for any other entry.
pub fn power_request(entry: &[u8]) -> Option<u64> {
    match entry {
        [0, k] => power_kind(u64::from(k.wrapping_sub(b'0')), true).ok(),
        _ => None,
    }
}

pub fn change_lengths(word: u64) -> Result<(Option<usize>, Option<usize>), i64> {
    let decode = |n: u32| (n != u32::MAX).then_some(n as usize);
    let old = decode(word as u32);
    let new = decode((word >> 32) as u32);
    if old.is_none() && new.is_none() {
        return Err(E_INVAL);
    }
    if old.is_some_and(|n| n > FILE_MAX) || new.is_some_and(|n| n > 1 << 20) {
        return Err(E_LIMIT);
    }
    Ok((old, new))
}
pub const WS_STAT: u64 = 0;
pub const WS_DELETE: u64 = 1;
pub const WS_COPY: u64 = 2;
pub const WS_MOVE: u64 = 3;
pub const WS_MKDIR: u64 = 4;
pub const WS_LIST: u64 = 5;
/// Create the missing parent of a file and its first 1..=512 bytes together.
pub const WS_INIT: u64 = 6;
/// Kind, size, raw date, first cluster and YYYYMMDD as five little-endian words.
pub type FileInfo = [u8; 40];
pub const GRANT_SETTINGS: u64 = 4;
pub const INSTALL_PACKAGE: u64 = 1 << 62;
/// DNS from applications (AD13, #54, docs/AD13-IP-Stack.md), appended to version 1:
/// `dns_resolve(name, len, out)`.
pub const DNS_RESOLVE: u64 = 44;
/// The most addresses `dns_resolve` writes, as `klib::net` collects at most (asserted there). A
/// literal: applications include this file by `#[path]` without `net`.
pub const DNS_MAX: usize = 8;

/// `process_spawn`'s third argument: also make a standard error channel.
pub const SPAWN_STDERR: u64 = 1;
/// `app_launch`'s flags: `SPAWN_STDERR`, and this one, which only checks that the
/// application is installed and starts nothing.
pub const LAUNCH_CHECK: u64 = 2;
/// `app_launch`'s flags of AD16 (I75, docs/AD16-Policy.md), with `SPAWN_STDERR`: confine the
/// child to the project its current directory names, and with the second, without changes.
pub const LAUNCH_CONFINE: u64 = 4;
pub const LAUNCH_READ_ONLY: u64 = 8;
/// With `LAUNCH_CONFINE`: the confined child may still use `tcp_connect` (AD13, #55,
/// docs/AD13-TLS.md), if its launcher may.
pub const LAUNCH_NET: u64 = 16;
/// Handles one `handle_wait` watches at most.
pub const WAIT_MAX: usize = 8;
/// `handle_wait`'s third argument (AD12 terminal, I73): return at once, with the handle count
/// when none is ready. Any other value waits, as before, since callers written before it may
/// leave `rdx` unset.
pub const WAIT_POLL: u64 = 1;
/// `handle_wait`'s third argument (GUI27): wait as without it, but return the handle count
/// once the fourth argument's milliseconds, 1 to `WAIT_MS_MAX`, have passed with none ready.
pub const WAIT_TIMEOUT: u64 = 2;
pub const WAIT_MS_MAX: u64 = 60_000;

/// When a `handle_wait` with `flags` and `ms` that starts at `now` (in milliseconds) gives up:
/// never (`None`) without `WAIT_TIMEOUT`, `E_INVAL` for a time outside 1 to `WAIT_MS_MAX`.
pub fn wait_deadline(flags: u64, ms: u64, now: u64) -> Result<Option<u64>, i64> {
    match flags {
        WAIT_TIMEOUT if (1..=WAIT_MS_MAX).contains(&ms) => Ok(Some(now.saturating_add(ms))),
        WAIT_TIMEOUT => Err(E_INVAL),
        _ => Ok(None),
    }
}
/// `file_open` modes: read a file that exists, or write a new content that replaces it at close.
pub const OPEN_READ: u64 = 1;
pub const OPEN_WRITE: u64 = 2;
/// 4, not 3: 3 is the unknown mode `test_ad7_services.py` checks is refused.
/// Read a file of the read-only AD17 SDK volume, drive `L`, by its path from the volume's root
/// (`klib::sdk::path_ok`); open to every process, confined or not (T6, docs/AD17-WASI.md).
pub const OPEN_SDK: u64 = 4;
/// Bytes of a file the service writes, and of an installed image, at most (X1): well within
/// one journal transaction (16,131 blocks, docs/AD8-Durability.md). Reads have no bound.
pub const FILE_MAX: usize = 4 << 20;
/// Bytes one `file_read` or `file_read_at` returns at most; a longer read returns this many.
pub const READ_MAX: usize = 64 << 10;
/// The start block's `handles` slots of the standard streams.
pub const STDOUT: usize = 0;
pub const STDIN: usize = 1;
pub const STDERR: usize = 2;

/// A number with no call.
pub const E_NOSYS: i64 = -1;
/// A buffer outside user space or not mapped with the needed access.
pub const E_FAULT: i64 = -2;
/// A forged, closed or stale handle, or another process's value.
pub const E_BADHANDLE: i64 = -3;
pub const E_RIGHTS: i64 = -4;
/// A bound was reached.
pub const E_LIMIT: i64 = -5;
/// The other end of a channel is gone.
pub const E_CLOSED: i64 = -6;
/// Any other bad argument.
pub const E_INVAL: i64 = -8;
/// No file of that name.
pub const E_NOENT: i64 = -9;
/// The disk failed, or no drive serves the file service.
pub const E_IO: i64 = -10;
/// The project, checkpoint or installed version already exists.
pub const E_EXIST: i64 = -11;
/// The install header may have reached disk. Remount before deciding whether to retry.
pub const E_RECOVERY: i64 = -12;

/// `process_wait` of a process that faulted returns this minus the vector.
pub const FAULT_BASE: i64 = -100;
/// `process_wait` of a cancelled process returns this.
pub const CANCELLED: i64 = -200;
/// `process_wait` of a driver the kernel ended for a recorded IOMMU fault returns this (AD22).
pub const DEVICE_FAULT: i64 = -300;

/// Bytes `debug_write` copies at most.
pub const DEBUG_MAX: usize = 256;

/// The read-only page a process finds in `rdi` at its entry point.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartBlock {
    /// [`VERSION`].
    pub version: u32,
    /// Its length in bytes: 48 in version 1.
    pub size: u32,
    pub pid: u32,
    pub syscall_version: u32,
    /// A spawned child's send and receive handles to its parent; unused entries are 0.
    pub handles: [u64; 4],
}
const _: () = assert!(size_of::<StartBlock>() == 48);

/// Bytes of arguments a start block holds: the rest of its 4 KiB page.
pub const ARGS_MAX: usize = 4096 - 56;

impl StartBlock {
    pub fn new(pid: u32, handles: [u64; 4]) -> Self {
        StartBlock {
            version: VERSION,
            size: size_of::<StartBlock>() as u32,
            pid,
            syscall_version: VERSION,
            handles,
        }
    }

    /// The block as the process reads it with its arguments appended (#40): `argc: u32` at 48,
    /// the arguments' length in bytes (`u32`) at 52, and from 56 the `argc` arguments, each
    /// ending in NUL; `size` covers them. None when they do not fit in the block's page.
    pub fn with_args(mut self, args: &[u8], argc: u32) -> Option<alloc::vec::Vec<u8>> {
        if args.len() > ARGS_MAX {
            return None;
        }
        self.size = (56 + args.len()) as u32;
        let mut b = self.bytes().to_vec();
        b.extend_from_slice(&argc.to_le_bytes());
        b.extend_from_slice(&(args.len() as u32).to_le_bytes());
        b.extend_from_slice(args);
        Some(b)
    }

    /// The bytes of the block as the process reads them: little-endian, no padding.
    pub fn bytes(&self) -> [u8; 48] {
        let mut b = [0; 48];
        for (i, v) in [self.version, self.size, self.pid, self.syscall_version]
            .into_iter()
            .enumerate()
        {
            b[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, h) in self.handles.into_iter().enumerate() {
            b[16 + 8 * i..24 + 8 * i].copy_from_slice(&h.to_le_bytes());
        }
        b
    }
}

/// An `app_launch` request: `argc: u32`, then the area `with_args` puts in the start block,
/// which holds the `argc` arguments, the current directory and then the environment
/// (`NAME=value` each), every entry ending in NUL. Returns `argc`, the first argument (the
/// application's name) and the current directory; `E_INVAL` for anything else.
pub fn launch(req: &[u8]) -> Result<(u32, &[u8], &[u8]), i64> {
    let (Some(n), Some(area)) = (req.get(..4), req.get(4..)) else {
        return Err(E_INVAL);
    };
    let argc = u32::from_le_bytes([n[0], n[1], n[2], n[3]]);
    let entries = area.iter().filter(|&&c| c == 0).count();
    if argc == 0 || area.len() > ARGS_MAX || area.last() != Some(&0) || entries <= argc as usize {
        return Err(E_INVAL);
    }
    let mut entries = area[..area.len() - 1].split(|&c| c == 0);
    let name = entries.next().unwrap_or_default();
    // More entries than arguments, so the current directory is there.
    let cwd = entries.nth(argc as usize - 1).unwrap_or_default();
    // Every later entry is `NAME=value`: an argument holding a NUL, which would move the
    // current directory, leaves the caller's own directory as an entry without `=`.
    if entries.any(|e| !e.contains(&b'=')) {
        return Err(E_INVAL);
    }
    Ok((argc, name, cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_rule() {
        // The SDK spells both numbers as literals; #643's `pci_list` holds 63.
        let sdk = include_str!("../../tools/sdk/tos.rs");
        assert_eq!((POWER, WS_UNSAVED), (64, 6));
        assert!(
            sdk.contains("sc(64, kind, 0, 0, 0)")
                && sdk.contains("sc(50, h, 6, u64::from(unsaved), 0)")
        );
        // The caller is checked before the kind: a culprit learns nothing from a bad kind.
        for k in [POWER_OFF, POWER_RESTART, 2, 3, u64::MAX] {
            assert_eq!(power_kind(k, false), Err(E_RIGHTS));
        }
        for k in [POWER_OFF, POWER_RESTART] {
            assert_eq!(power_kind(k, true), Ok(k));
            assert_eq!(power_request(&power_entry(k)), Some(k));
        }
        for k in [2, 3, 256 + POWER_OFF, u64::MAX] {
            assert_eq!(power_kind(k, true), Err(E_INVAL));
        }
        // Launches, files to open and damaged entries are no power request.
        for e in [
            &b"Term"[..],
            b"Edit\0a/b.txt",
            b"\0",
            b"\x003",
            b"\0/",
            b"\0\x30\x30",
            b"",
        ] {
            assert_eq!(power_request(e), None, "{e:?}");
        }
    }

    #[test]
    fn conditional_file_sizes() {
        let missing = u64::from(u32::MAX);
        assert_eq!(FILE_CHANGE, 60);
        assert_eq!(change_lengths(missing), Ok((None, Some(0))));
        assert_eq!(change_lengths(missing << 32), Ok((Some(0), None)));
        assert_eq!(change_lengths(0), Ok((Some(0), Some(0))));
        assert_eq!(change_lengths(u64::MAX), Err(E_INVAL));
        // Apps include this file without `app`; app.rs ties the 1 MiB to FILES_BYTES (#716).
        let max = FILE_MAX as u64 | (1 << 52);
        assert_eq!(change_lengths(max), Ok((Some(FILE_MAX), Some(1 << 20))));
        assert_eq!(change_lengths(max + 1), Err(E_LIMIT));
        assert_eq!(change_lengths(max + (1 << 32)), Err(E_LIMIT));
    }

    #[test]
    fn launch_requests() {
        let req = |argc: u32, area: &[u8]| [&argc.to_le_bytes()[..], area].concat();
        let ok = req(2, b"cat\0-n\0/w\0X=1\0");
        assert_eq!(launch(&ok), Ok((2, &b"cat"[..], &b"/w"[..])));
        let ok = req(1, b"cat\0/\0");
        assert_eq!(
            launch(&ok).map(|r| (r.1, r.2)),
            Ok((&b"cat"[..], &b"/"[..]))
        );
        let ok = req(1, b"cat\0\0X=1\0");
        assert_eq!(launch(&ok).map(|r| r.2), Ok(&b""[..]));
        for bad in [
            req(0, b"/\0"),
            req(1, b"cat\0"),    // no directory
            req(2, b"cat\0/\0"), // too few entries
            req(1, b"cat\0/"),   // no final NUL
            req(1, b""),
            b"\x01\0\0".to_vec(),
            req(1, &[0; ARGS_MAX + 1]),
            req(1, &[0; ARGS_MAX]),
            req(2, b"App\0a\0/Other\0/Demo\0"), // a NUL inside an argument
            req(1, b"cat\0/\0X=1\0Y\0"),
        ] {
            assert_eq!(launch(&bad), Err(E_INVAL), "{bad:?}");
        }
        let full = [&[b'x'; ARGS_MAX - 3][..], b"\0/\0"].concat();
        assert!(launch(&req(1, &full)).is_ok());
    }

    /// `handle_wait`'s time limit (GUI27): only `WAIT_TIMEOUT` reads the time.
    #[test]
    fn wait_deadlines() {
        assert_eq!(WAIT_TIMEOUT, 2);
        assert_eq!(wait_deadline(0, 0, 7), Ok(None));
        assert_eq!(wait_deadline(WAIT_POLL, 0, 7), Ok(None));
        assert_eq!(wait_deadline(3, u64::MAX, 7), Ok(None)); // any other value waits, as before
        assert_eq!(wait_deadline(WAIT_TIMEOUT, 1, 7), Ok(Some(8)));
        assert_eq!(
            wait_deadline(WAIT_TIMEOUT, WAIT_MS_MAX, 0),
            Ok(Some(60_000))
        );
        assert_eq!(wait_deadline(WAIT_TIMEOUT, 5, u64::MAX), Ok(Some(u64::MAX)));
        for bad in [0, WAIT_MS_MAX + 1, u64::MAX] {
            assert_eq!(wait_deadline(WAIT_TIMEOUT, bad, 7), Err(E_INVAL));
        }
    }

    /// Version 1 of the interface, as docs/AD6-Process-Contract.md numbers it.
    #[test]
    fn abi_values() {
        let calls = [
            EXIT,
            DEBUG_WRITE,
            HANDLE_CLOSE,
            YIELD,
            CHANNEL_CREATE,
            CHANNEL_SEND,
            CHANNEL_RECV,
            PROCESS_WAIT,
            PROCESS_CANCEL,
            PROCESS_SPAWN,
            MAP_ANON,
            UNMAP,
            FILE_OPEN,
            FILE_READ,
            FILE_WRITE,
            DIAGNOSE,
        ];
        assert_eq!(calls, core::array::from_fn(|i| i as u64));
        let errors = [
            E_NOSYS,
            E_FAULT,
            E_BADHANDLE,
            E_RIGHTS,
            E_LIMIT,
            E_CLOSED,
            E_INVAL,
            E_NOENT,
            E_IO,
        ];
        assert_eq!(errors, [-1, -2, -3, -4, -5, -6, -8, -9, -10]);
        assert_eq!((STDOUT, STDIN, STDERR), (0, 1, 2));
        assert_eq!(
            (
                OPEN_READ,
                OPEN_WRITE,
                OPEN_SDK,
                SPAWN_STDERR,
                FILE_MAX,
                READ_MAX
            ),
            (1, 2, 4, 1, 4 << 20, 65536)
        );
        assert_eq!((FAULT_BASE - 14, CANCELLED), (-114, -200));
        assert_eq!(
            (
                APP_LAUNCH,
                DIR_LIST,
                HANDLE_WAIT,
                LAUNCH_CHECK,
                WAIT_MAX,
                WAIT_POLL
            ),
            (22, 23, 24, 2, 8, 1)
        );
        assert_eq!(
            (
                FILE_REMOVE,
                FILE_RENAME,
                CLOCK_TIME,
                TCP_CONNECT,
                FILE_READ_AT,
                PROCESS_SPAWN_GRANT
            ),
            (32, 33, 34, 35, 36, 39)
        );
        assert_eq!(
            (UPDATE_STAGE, BOOT_SLOT, FILES_WRITE, DNS_RESOLVE),
            (37, 38, 40, 44)
        );
        assert_eq!((LAUNCH_CONFINE, LAUNCH_READ_ONLY, LAUNCH_NET), (4, 8, 16));
        assert_eq!(
            (PROCESS_LIST, SYSTEM_TOTALS, PROCESS_END, PROCESS_GRANT),
            (43, 45, 46, 47)
        );
        assert_eq!(
            (LOG_READ, APP_SOURCE, APP_PREVIOUS, APP_EXPORT),
            (48, 49, 51, 52)
        );
        assert_eq!((WINDOW_SET, WS_MIN, WS_TEXT), (50, 1, 2));
        assert_eq!(NOTIFY, 53);
        assert_eq!(SYSTEM_INSTALL, 54);
        assert_eq!(APP_LIST, 55);
        assert_eq!((SETTINGS_READ, SETTINGS_WRITE, GRANT_SETTINGS), (56, 57, 4));
        assert_eq!(APP_OPEN, 58);
        assert_eq!(WORKSPACE, 59);
        assert_eq!(
            (DEVICE_GRANT, DMA_ALLOC, GRANT_DEVICE, DEVICE_FAULT),
            (61, 62, 8, -300)
        );
        assert_eq!(PCI_LIST, 63);
    }

    #[test]
    fn start_block_layout() {
        let b = StartBlock::new(7, [0x1_0000_0002, 3, 0, 0]).bytes();
        assert_eq!(&b[..16], &[1, 0, 0, 0, 48, 0, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&b[16..24], &0x1_0000_0002u64.to_le_bytes());
        assert_eq!(&b[24..32], &3u64.to_le_bytes());
        assert!(b[32..].iter().all(|&x| x == 0));
        let block = StartBlock::new(7, [0; 4]);
        let page = block.with_args(b"ab\0c\0", 2).unwrap();
        assert_eq!(&page[4..8], &61u32.to_le_bytes());
        assert_eq!(&page[48..56], &[2, 0, 0, 0, 5, 0, 0, 0]);
        assert_eq!(&page[56..], b"ab\0c\0");
        assert_eq!(block.with_args(&[], 0).unwrap().len(), 56);
        assert_eq!(block.with_args(&[0; ARGS_MAX], 1).unwrap().len(), 4096);
        assert!(block.with_args(&[0; ARGS_MAX + 1], 1).is_none());
    }
}
