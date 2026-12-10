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
        ];
        assert_eq!(errors, [-1, -2, -3, -4, -5, -6, -8]);
        assert_eq!((FAULT_BASE - 14, CANCELLED), (-114, -200));
    }

    #[test]
    fn start_block_layout() {
        let b = StartBlock::new(7, [0x1_0000_0002, 3, 0, 0]).bytes();
        assert_eq!(&b[..16], &[1, 0, 0, 0, 48, 0, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&b[16..24], &0x1_0000_0002u64.to_le_bytes());
        assert_eq!(&b[24..32], &3u64.to_le_bytes());
        assert!(b[32..].iter().all(|&x| x == 0));
    }
}
