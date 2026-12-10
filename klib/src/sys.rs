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
/// The window service of AD11 (#49, docs/AD11-Windows.md), appended to version 1.
pub const WINDOW_CREATE: u64 = 25;
pub const WINDOW_DRAW: u64 = 26;
pub const WINDOW_EVENT: u64 = 27;

/// `process_spawn`'s third argument: also make a standard error channel.
pub const SPAWN_STDERR: u64 = 1;
/// `file_open` modes: read a file that exists, or write a new content that replaces it at close.
pub const OPEN_READ: u64 = 1;
pub const OPEN_WRITE: u64 = 2;
/// Bytes of a file the service reads or writes at most.
pub const FILE_MAX: usize = 64 << 10;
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

/// `process_wait` of a process that faulted returns this minus the vector.
pub const FAULT_BASE: i64 = -100;
/// `process_wait` of a cancelled process returns this.
pub const CANCELLED: i64 = -200;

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

#[cfg(test)]
mod tests {
    use super::*;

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
            (OPEN_READ, OPEN_WRITE, SPAWN_STDERR, FILE_MAX),
            (1, 2, 1, 65536)
        );
        assert_eq!((FAULT_BASE - 14, CANCELLED), (-114, -200));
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
