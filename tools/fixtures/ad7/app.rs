//! AD7 application (#40): the host-built image `test_ad7_loader.py` starts through the loader.
//! It reads its first command from the supervisor's channel: [0, status] writes `args <n>` and
//! `arg <text>` for each argument of its start block and exits with `status`; [1] runs the
//! `map_anon` and `unmap` cases of S13 and sends their results, also at a raised bound (X2);
//! [2] maps a page, unmaps it and reads it, which must end it with a page fault; [3] (X2) tries
//! `process_spawn_grant`, which only the supervisor may call, maps 1 MiB regions until it holds
//! 1 GiB, sends [3, regions, the call's result] and spins until it is cancelled.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const MB: u64 = 1 << 20;

fn map(len: u64) -> i64 {
    sc(10, len, 0, 0)
}

fn unmap(addr: u64, len: u64) -> i64 {
    sc(11, addr, len, 0)
}

/// Reads one byte of a mapped page.
fn peek(a: u64) -> u8 {
    // SAFETY: the caller names a page the kernel mapped for it, or a page it means to fault on.
    unsafe { (a as *const u8).read_volatile() }
}

fn poke(a: u64, v: u8) {
    // SAFETY: the caller names a page the kernel mapped read and write.
    unsafe { (a as *mut u8).write_volatile(v) }
}

/// Writes the arguments after the start block's fields: `argc: u32` at 48, their length at 52,
/// each NUL-terminated from 56; `size` covers them. Returns the count, or None for a bad block.
fn args(block: &StartBlock) -> Option<u32> {
    let base = block as *const StartBlock as *const u8;
    // SAFETY: the block's page is mapped read only and 4 KiB long; `size` is checked against it.
    let word = |o: usize| unsafe { (base.add(o) as *const u32).read() };
    let (argc, len) = (word(48), word(52) as usize);
    if block.version != 1 || (block.size as usize) < 56 + len || block.size > 4096 {
        return None;
    }
    // SAFETY: as above, `56 + len` lies within `size`.
    let bytes = unsafe { core::slice::from_raw_parts(base.add(56), len) };
    let mut n = 0;
    for a in bytes.split(|&c| c == 0).take(argc as usize) {
        let mut line = [0u8; 80];
        let k = a.len().min(76);
        line[..4].copy_from_slice(b"arg ");
        line[4..4 + k].copy_from_slice(&a[..k]);
        write(&line[..4 + k]);
        n += 1;
    }
    write_hex(b"args ", n);
    (n == argc as u64).then_some(argc)
}

/// Maps `size` regions until the kernel refuses one, checking that each is zeroed and
/// writable. Returns how many succeeded and the refusal.
fn fill(addrs: &mut [u64; 128], size: u64) -> (u64, i64) {
    let mut n = 0;
    loop {
        let a = map(size);
        if a < 0 || n == addrs.len() {
            return (n as u64, a);
        }
        let a = a as u64;
        if peek(a) != 0 || peek(a + size - 1) != 0 {
            return (n as u64, 1);
        }
        poke(a, 0xA5);
        poke(a + size - 1, 0x5A);
        addrs[n] = a;
        n += 1;
    }
}

/// S13's `map_anon` part, results in order; see `loader.rs` for what each must be.
fn s13(to: u64) {
    let put = |v: i64| send(to, &[0, v as u64, 0, 0]);
    // A region split by unmapping its middle page: both ends stay mapped and unmap alone.
    let r = map(3 * 4096) as u64;
    poke(r, 1);
    poke(r + 2 * 4096, 2);
    put(unmap(r + 4096, 4096));
    put((peek(r) == 1 && peek(r + 2 * 4096) == 2) as i64);
    put(unmap(r, 2 * 4096));
    put(unmap(r, 4096) + unmap(r + 2 * 4096, 4096));
    let mut a = [0u64; 128];
    let (n, last) = fill(&mut a, MB);
    put(n as i64);
    put(last);
    let freed = a[..n as usize].iter().filter(|&&x| unmap(x, MB) == 0).count();
    put(freed as i64);
    let (n2, last2) = fill(&mut a, MB);
    put(n2 as i64);
    put(last2);
    // Pages until the bound: the kernel logs the frames held at the refusal.
    let mut small = [0u64; 128];
    let mut pages = 0;
    while map(4096) > 0 {
        pages += 1;
    }
    put((pages > 0) as i64);
    put(unmap(a[0], MB));
    put(unmap(a[0], MB));
    put(unmap(a[0], 2 * MB));
    put((peek(a[1]) == 0xA5) as i64);
    put(unmap(a[1] + 1, 4096));
    put(unmap(a[1], 0));
    put(unmap(BLOCK - 4096, 4096));
    put(map(0));
    put(map(u64::MAX));
    let (again, _) = fill(&mut small, MB);
    put((again == 1) as i64);
    send(to, &[END, 0, 0, 0]);
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let (to, from) = (block.handles[0], block.handles[1]);
    let mut m = [0u64; 4];
    if recv(from, &mut m) != 32 {
        exit(1);
    }
    match m[0] {
        0 => exit(if args(block).is_some() { m[1] } else { 2 }),
        1 => {
            s13(to);
            exit(0)
        }
        3 => {
            let mut h = [0u64; 3];
            let r = spawn_grant(CULPRIT, &mut h, 64);
            let mut n = 0;
            while n < 1024 && map(MB) > 0 {
                n += 1;
            }
            send(to, &[3, n, r as u64, 0]);
            loop {
                core::hint::spin_loop();
            }
        }
        _ => {
            let a = map(4096);
            poke(a as u64, 1);
            unmap(a as u64, 4096);
            peek(a as u64);
            exit(3)
        }
    }
}
