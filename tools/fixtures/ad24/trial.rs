//! One AD22 holder and an independent AD6 peer. The candidate gets no other rights.
#![no_std]
#![no_main]
#[path = "../ad6/common.rs"]
mod common;
use common::*;

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    write(b"counts start");
    let Some((ph, _, mut peer)) = start_peer(block) else {
        exit(1)
    };
    let mut h = [0; 3];
    if spawn(2, &mut h) != 0 {
        write(b"trial absent");
    } else {
        if sc(47, h[0], 8, 0) != 0 || send(h[1], &[1, 0, 0, 0]) != 0 {
            exit(2);
        }
        let mut msg = [0; 4];
        let got = recv(h[2], &mut msg);
        let code = wait(h[0]);
        close3(h);
        if got != 32 || code != 0 {
            exit(3);
        }
        match msg {
            [1, 1, 0x5254_0012_3456, 0x5255_0a00_0202] => write(b"trial reply 52:55:0a:00:02:02"),
            [1, 0, 0, 0] => write(b"trial no reply"),
            [1, 0, n, 0] if n as i64 == -9 => write(b"trial unsupported"),
            _ => exit(4),
        };
    }
    if peer.alive() {
        write(b"trial peer alive");
    }
    end_peer(ph, &peer);
    close3(ph);
    write(b"counts end");
    exit(0)
}
