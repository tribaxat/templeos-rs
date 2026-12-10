//! What the AD6 fixtures share: the version-1 system calls of docs/AD6-Process-Contract.md,
//! the start block and four-word messages. Included by `sup.rs`, `peer.rs` and `culprit.rs`
//! with `#[path]`; built by tools/scripts/test_ad6_memory.py for x86_64-unknown-none.
#![allow(dead_code)]
use core::arch::asm;

pub const E_NOSYS: i64 = -1;
pub const E_FAULT: i64 = -2;
pub const E_BADHANDLE: i64 = -3;
pub const E_RIGHTS: i64 = -4;
pub const E_LIMIT: i64 = -5;
pub const E_CLOSED: i64 = -6;
pub const E_INVAL: i64 = -8;

/// First user address and the start block's page, the last one.
pub const USER_START: u64 = 0x0000_0080_0000_0000;
pub const BLOCK: u64 = 0x0000_7FFF_FFFF_E000;
/// The unmapped page below the 64 KiB stack.
pub const GUARD: u64 = BLOCK - 0x1_0000 - 0x1000;

#[repr(C)]
pub struct StartBlock {
    pub version: u32,
    pub size: u32,
    pub pid: u32,
    pub syscall_version: u32,
    pub handles: [u64; 4],
}

/// A system call with up to three arguments; `rcx` and `r11` are clobbered.
pub fn sc(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    // SAFETY: `syscall` changes only rax, rcx and r11 and touches no memory of ours except
    // through the pointers the arguments name, which each wrapper passes valid or on purpose.
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a, in("rsi") b, in("rdx") c,
             lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}

pub fn exit(status: u64) -> ! {
    sc(0, status, 0, 0);
    loop {}
}

pub fn write(text: &[u8]) -> i64 {
    sc(1, text.as_ptr() as u64, text.len() as u64, 0)
}

pub fn close(h: u64) -> i64 {
    sc(2, h, 0, 0)
}

pub fn channel(pair: &mut [u64; 2]) -> i64 {
    sc(4, pair.as_mut_ptr() as u64, 0, 0)
}

pub fn send(h: u64, m: &[u64; 4]) -> i64 {
    sc(5, h, m.as_ptr() as u64, 32)
}

pub fn recv(h: u64, m: &mut [u64; 4]) -> i64 {
    sc(6, h, m.as_mut_ptr() as u64, 32)
}

pub fn wait(h: u64) -> i64 {
    sc(7, h, 0, 0)
}

pub fn spawn(index: u64, out: &mut [u64; 3]) -> i64 {
    sc(9, index, out.as_mut_ptr() as u64, 0)
}

/// Writes `prefix` and `v` in hexadecimal, for a readable log.
pub fn write_hex(prefix: &[u8], v: u64) {
    let mut buf = [0u8; 80];
    let n = prefix.len().min(60);
    buf[..n].copy_from_slice(&prefix[..n]);
    for i in 0..16 {
        let d = (v >> (60 - 4 * i) & 15) as u8;
        buf[n + i] = if d < 10 { b'0' + d } else { b'a' + d - 10 };
    }
    write(&buf[..n + 16]);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(255)
}
