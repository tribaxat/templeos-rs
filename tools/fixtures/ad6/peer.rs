//! AD6 peer P: owns a 4 KiB sentinel page with a known pattern and answers the supervisor's
//! numbered challenges. Its first message gives the sentinel's address and hash; a challenge
//! [1, n] is answered [n + 1, hash], [2] with its two start handles, and [0] ends it.
#![no_std]
#![no_main]

#[path = "common.rs"]
mod common;
use common::*;

/// A megabyte ahead of the sentinel puts it beyond every page of the culprit's smaller image,
/// so the culprit's probe of this address finds nothing mapped.
#[repr(C, align(4096))]
struct Far {
    pad: [u8; 1 << 20],
    sentinel: [u8; 4096],
}
static mut FAR: Far = Far {
    pad: [0; 1 << 20],
    sentinel: [0; 4096],
};

fn hash(page: &[u8; 4096]) -> u64 {
    page.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01B3)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let (to, from) = (block.handles[0], block.handles[1]);
    // SAFETY: one thread; nothing else refers to the static.
    let page = unsafe { &mut (*(&raw mut FAR)).sentinel };
    for (i, b) in page.iter_mut().enumerate() {
        *b = (i * 7 + 3) as u8;
    }
    send(to, &[page.as_ptr() as u64, hash(page), 0, 0]);
    let mut m = [0u64; 4];
    loop {
        if recv(from, &mut m) < 0 || m[0] == 0 {
            exit(0);
        }
        let answer = match m[0] {
            1 => [m[1] + 1, hash(page), 0, 0],
            _ => [to, from, 0, 0],
        };
        send(to, &answer);
    }
}
