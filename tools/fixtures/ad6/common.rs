//! What the AD6 fixtures share: the version-1 system calls of docs/AD6-Process-Contract.md,
//! the start block, the ABI note and four-word messages. Included with `#[path]` by the AD6
//! fixtures and those of tools/fixtures/ad7; built by the AD6 and AD7 tests for
//! x86_64-unknown-none.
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

/// The ABI note the loader requires (I62): name `TempleOS`, type 1, ABI version 1. A section
/// whose name starts with `.note` becomes a `PT_NOTE` segment.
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

pub fn yield_now() -> i64 {
    sc(3, 0, 0, 0)
}

pub fn cancel(h: u64) -> i64 {
    sc(8, h, 0, 0)
}

/// The time stamp counter; the test converts it with the kernel's logged frequency.
pub fn tsc() -> u64 {
    // SAFETY: `rdtsc` reads a counter; CR4.TSD is clear, so ring 3 may.
    unsafe { core::arch::x86_64::_rdtsc() }
}

pub fn spawn(index: u64, out: &mut [u64; 3]) -> i64 {
    sc(9, index, out.as_mut_ptr() as u64, 0)
}

/// `process_spawn_grant` (call 39, X2): `spawn` with a bound of `mib` MiB, the fourth argument
/// in `r10`.
pub fn spawn_grant(index: u64, out: &mut [u64; 3], mib: u64) -> i64 {
    let r: i64;
    // SAFETY: as in `sc`; the kernel writes only `out`, three words.
    unsafe {
        asm!("syscall", inlateout("rax") 39u64 => r, in("rdi") index, in("rsi") out.as_mut_ptr(),
             in("rdx") 0u64, in("r10") mib, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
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

/// The images of `/Modern/Run.TXT` a supervisor spawns, and the culprit's end-of-results mark.
pub const PEER: u64 = 1;
pub const CULPRIT: u64 = 2;
pub const END: u64 = 99;

/// The supervisor's view of the peer P.
pub struct Peer {
    pub to: u64,
    pub from: u64,
    pub hash: u64,
    pub n: u64,
}

impl Peer {
    /// A numbered challenge; true when P answers it with its sentinel unchanged.
    pub fn alive(&mut self) -> bool {
        self.n += 1;
        let mut m = [0u64; 4];
        send(self.to, &[1, self.n, 0, 0]) == 0
            && recv(self.from, &mut m) == 32
            && m[0] == self.n + 1
            && m[1] == self.hash
    }
}

/// A fresh culprit given `cmd`: its process handle, send and receive handles.
pub fn culprit(cmd: [u64; 4]) -> Option<[u64; 3]> {
    let mut h = [0u64; 3];
    (spawn(CULPRIT, &mut h) == 0 && send(h[1], &cmd) == 0).then_some(h)
}

pub fn close3(h: [u64; 3]) {
    for x in h {
        close(x);
    }
}

/// Runs `cmd` in a culprit that must exit 0, and collects its results.
pub fn results(cmd: [u64; 4], out: &mut [i64]) -> usize {
    culprit(cmd).map_or(0, |h| collect(h, out))
}

/// Collects the results of the culprit `h` until its end mark, then its record, which must be
/// 0; closes its handles.
pub fn collect(h: [u64; 3], out: &mut [i64]) -> usize {
    let mut n = 0;
    let mut m = [0u64; 4];
    while recv(h[2], &mut m) == 32 && m[0] != END && n < out.len() {
        out[n] = m[1] as i64;
        n += 1;
    }
    let code = wait(h[0]);
    close3(h);
    if code != 0 {
        write_hex(b"culprit record ", code as u64);
        return 0;
    }
    n
}

pub fn same(name: &[u8], got: &[i64], want: &[i64]) -> bool {
    let ok = got == want;
    if !ok {
        write(name);
        for &v in got {
            write_hex(b"  got ", v as u64);
        }
    }
    ok
}

/// Writes `test <name> pass|fail`, which the kernel turns into an AD2 test event.
pub fn verdict(name: &[u8], ok: bool) {
    let mut buf = [0u8; 32];
    let mut n = 0;
    for part in [
        b"test " as &[u8],
        name,
        if ok { b" pass" } else { b" fail" },
    ] {
        buf[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    write(&buf[..n]);
}

/// Spawns the peer and reads its sentinel's address and hash; None after a bad start block.
pub fn start_peer(block: &StartBlock) -> Option<([u64; 3], u64, Peer)> {
    let header = block.version == 1 && block.size >= 48 && block.syscall_version == 1;
    let mut ph = [0u64; 3];
    let mut m = [0u64; 4];
    if !header || spawn(PEER, &mut ph) != 0 || recv(ph[2], &mut m) != 32 {
        return None;
    }
    let p = Peer {
        to: ph[1],
        from: ph[2],
        hash: m[1],
        n: 0,
    };
    Some((ph, m[0], p))
}

/// Ends the peer and reports whether it exited 0.
pub fn end_peer(ph: [u64; 3], p: &Peer) {
    send(p.to, &[0, 0, 0, 0]);
    verdict(b"peer", wait(ph[0]) == 0);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(255)
}
