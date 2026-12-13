//! AD6 culprit C: waits for one command from the supervisor, carries it out and ends. A command
//! is [op, a, b, 0]: 0 exits with status a; 1 reads (b = 0), writes (1) or executes (2) address
//! a; 2, 3 and 4 run the system-call, buffer and handle cases of S3, S4 and S5 and send every
//! result as [index, value] followed by [END]; 5 raises fault a of S6. For #39: 6 blocks in a
//! second receive and exits with the error it returns, negated; 7 runs the channel cases of S9;
//! 8 sends numbered messages until one fails and exits with the count plus the negated error
//! shifted left 16; 9 sends [1] and spins with no system call. A closed command channel ends it
//! with status 0.
#![no_std]
#![no_main]

#[path = "common.rs"]
mod common;
use common::*;
use core::arch::asm;

/// A user address nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;

unsafe extern "C" {
    /// The end of the image, which the linker defines.
    static _end: u8;
}

struct Out {
    to: u64,
    n: u64,
}

impl Out {
    fn put(&mut self, v: i64) {
        send(self.to, &[self.n, v as u64, 0, 0]);
        self.n += 1;
    }
}

fn probe(addr: u64, how: u64) {
    // SAFETY: each access faults on purpose; the kernel ends this process.
    unsafe {
        match how {
            0 => {
                asm!("mov al, [{}]", in(reg) addr, out("al") _);
            }
            1 => asm!("mov byte ptr [{}], 0x5A", in(reg) addr),
            _ => asm!("call {}", in(reg) addr),
        }
    }
}

fn fault(kind: u64) {
    // SAFETY: each instruction faults on purpose; the kernel ends this process.
    unsafe {
        match kind {
            0 => asm!("ud2"),
            1 => asm!("div {0}", in(reg) 0u64, inout("rax") 1u64 => _, inout("rdx") 0u64 => _),
            2 => asm!("cli"),
            3 => asm!("hlt"),
            4 => asm!("in al, dx", in("dx") 0x60u16, out("al") _),
            5 => asm!("mov al, [{}]", in(reg) 0u64, out("al") _),
            6 => asm!("2:", "push rax", "jmp 2b"),
            // TF armed by `popfq` traps after the next instruction, `syscall`, at the kernel's
            // entry on some CPUs (dropped there) or after `sysret`; either way the restored TF
            // ends this process with #DB.
            7 => asm!("pushfq", "or qword ptr [rsp], 0x100", "popfq", "syscall", "nop",
                      inout("rax") 10u64 => _, lateout("rcx") _, lateout("r11") _),
            // NT set, then a normal exit: `syscall` must clear it, or the next process's first
            // `iretq` faults in the kernel.
            _ => asm!("pushfq", "or qword ptr [rsp], 0x4000", "popfq"),
        }
    }
}

/// S3: `map_anon` and `unmap` (#40), the AD7 services (#41), the AD8 services (#43), the
/// AD9 calls (#44), the AD11 window calls (#49), the AD12 clipboard and shell calls (#50), the
/// AD10 file calls (#46) and unassigned numbers with every argument on unmapped memory, and
/// `process_spawn`.
fn numbers(o: &mut Out) {
    for n in [
        10,
        11,
        12,
        13,
        14,
        15,
        16,
        17,
        18,
        19,
        20,
        21,
        22,
        23,
        24,
        25,
        26,
        27,
        28,
        29,
        30,
        31,
        32,
        33,
        40,
        53,
        41,
        1 << 63,
        u64::MAX,
    ] {
        o.put(sc(n, UNMAPPED, UNMAPPED, UNMAPPED));
    }
    let mut out = [0u64; 3];
    o.put(spawn(1, &mut out));
}

/// S4: buffers that overflow, are not canonical, cross into the kernel half, lie on the guard
/// page, run from a mapped into an unmapped page or name a read-only page as output; then
/// valid buffers in the same run.
fn buffers(o: &mut Out) {
    let end = (&raw const _end as u64).next_multiple_of(4096);
    o.put(sc(1, u64::MAX, 2, 0));
    o.put(sc(1, 0x8000_0000_0000_0000, 8, 0));
    o.put(sc(1, USER_START - 8, 16, 0));
    o.put(sc(1, GUARD, 8, 0));
    o.put(sc(1, end - 8, 16, 0));
    // SAFETY: the last 8 bytes of the image's last page are mapped and unused.
    let tail = unsafe { &mut *((end - 8) as *mut [u8; 8]) };
    *tail = *b"sentinel";
    // SAFETY: the start block is mapped and readable.
    let block = || unsafe { *(BLOCK as *const [u8; 48]) };
    let before = block();
    o.put(sc(4, BLOCK, 0, 0));
    o.put(sc(4, end - 8, 0, 0));
    o.put(sc(4, GUARD, 0, 0));
    o.put((block() == before && *tail == *b"sentinel") as i64);
    o.put(write(b"culprit: a valid buffer"));
    let mut pair = [0u64; 2];
    o.put(channel(&mut pair));
    o.put(send(pair[0], &[1, 2, 3, 4]));
    o.put(sc(6, pair[1], BLOCK, 32));
    o.put((block() == before) as i64);
    let mut m = [0u64; 4];
    o.put(recv(pair[1], &mut m));
    o.put((m == [1, 2, 3, 4]) as i64);
}

/// S5: a forged handle, the peer's value, a closed and a stale handle, a channel handle used as
/// a process, a receive handle used to send, a second close and channels until the bound.
fn handles(o: &mut Out, peers: u64) {
    let msg = [7u64; 4];
    let (mut a, mut b) = ([0u64; 2], [0u64; 2]);
    o.put(channel(&mut a));
    o.put(close(0xDEAD_0000_0000_0007));
    o.put(send(peers, &msg));
    o.put(close(a[0]));
    o.put(send(a[0], &msg));
    o.put(close(a[0]));
    o.put(channel(&mut b));
    o.put((b[0] & 63 == a[0] & 63) as i64);
    o.put(send(a[0], &msg));
    o.put(send(b[0], &msg));
    o.put(wait(a[1]));
    o.put(send(a[1], &msg));
    let mut made = 0;
    let last = loop {
        let mut c = [0u64; 2];
        let r = channel(&mut c);
        if r != 0 {
            break r;
        }
        made += 1;
    };
    o.put(made);
    o.put(last);
}

/// One byte more than a message may hold.
static BIG: [u8; 4097] = [0x42; 4097];

/// S9 on channels of C's own: the size bound, order and content of 16 queued messages, a short
/// receive buffer, closing either end with messages queued, and the 16-channel bound.
fn limits(o: &mut Out) {
    let (mut a, mut b, mut m) = ([0u64; 2], [0u64; 2], [0u64; 4]);
    o.put(channel(&mut a));
    o.put(sc(5, a[0], BIG.as_ptr() as u64, 4097));
    o.put(sc(5, a[0], BIG.as_ptr() as u64, 4096));
    let mut big = [0u8; 4096];
    o.put(sc(6, a[1], big.as_mut_ptr() as u64, 4096));
    let mut ok = big == BIG[..4096];
    for i in 0..16u64 {
        ok &= send(a[0], &[i, i * 3, !i, 7]) == 0;
    }
    for i in 0..16u64 {
        ok &= recv(a[1], &mut m) == 32 && m == [i, i * 3, !i, 7];
    }
    o.put(ok as i64);
    send(a[0], &[1, 2, 3, 4]);
    let mut short = [0u64; 2];
    o.put(sc(6, a[1], short.as_mut_ptr() as u64, 16));
    o.put(recv(a[1], &mut m));
    o.put((m == [1, 2, 3, 4]) as i64);
    for i in 0..3 {
        send(a[0], &[i; 4]);
    }
    close(a[1]);
    o.put(send(a[0], &[9; 4]));
    close(a[0]);
    o.put(channel(&mut b));
    let mut ok = true;
    for i in 0..3 {
        ok &= send(b[0], &[i; 4]) == 0;
    }
    close(b[0]);
    for i in 0..3 {
        ok &= recv(b[1], &mut m) == 32 && m == [i; 4];
    }
    o.put(ok as i64);
    o.put(recv(b[1], &mut m));
    close(b[1]);
    let mut made = 0;
    let last = loop {
        let r = channel(&mut a);
        if r != 0 {
            break r;
        }
        made += 1;
    };
    o.put(made);
    o.put(last);
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let (to, from) = (block.handles[0], block.handles[1]);
    let mut m = [0u64; 4];
    if recv(from, &mut m) < 0 {
        exit(0);
    }
    let mut o = Out { to, n: 0 };
    match m[0] {
        0 => exit(m[1]),
        1 => probe(m[1], m[2]),
        2 => numbers(&mut o),
        3 => buffers(&mut o),
        4 => handles(&mut o, m[1]),
        5 => fault(m[1]),
        6 => {
            let r = recv(from, &mut m);
            exit(if r < 0 { -r as u64 } else { 0x100 })
        }
        7 => limits(&mut o),
        8 => {
            let mut n = 0;
            let r = loop {
                let r = send(to, &[n, 0, 0, 0]);
                if r != 0 {
                    break r;
                }
                n += 1;
            };
            exit(n | (-r as u64) << 16)
        }
        9 => {
            send(to, &[1, 0, 0, 0]);
            loop {
                core::hint::spin_loop();
            }
        }
        _ => {}
    }
    send(to, &[END, 0, 0, 0]);
    exit(0)
}
