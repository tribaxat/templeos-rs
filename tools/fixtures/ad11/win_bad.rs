//! AD11 malformed-window culprit (#49), image 3 of `test_ad11_windows.py`'s `/Modern/Run.TXT`.
//! It reads another application's window handle (decimal) from standard input, then makes
//! every refused window call it can: sizes out of range, the pixel bound, the per-process
//! bound, malformed rectangles and lengths, buffers it cannot reach, forged, foreign, closed
//! and wrong-class handles, `handle_wait` on windows (GUI11) and `window_set` (GUI8). It writes each result as a
//! little-endian `i64` to standard output (the order of `win_sup.rs`'s `MALFORMED`), and then
//! writes to a kernel address while it holds four windows, so the kernel must close them.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

/// User space below the image that nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;

fn draw_raw(h: u64, rect: &[u32; 4], px: u64, len: u64) -> i64 {
    sc(26, h, rect.as_ptr() as u64, px, len)
}

fn main() -> u32 {
    let mut m = [0u8; CHUNK];
    let n = stdin(&mut m).max(0) as usize;
    let foreign = m[..n]
        .iter()
        .fold(0u64, |v, &c| v.wrapping_mul(10).wrapping_add(u64::from(c.wrapping_sub(b'0'))));
    let mut r = [0i64; 64];
    let mut i = 0;
    let mut put = |v: i64| {
        r[i] = v;
        i += 1;
    };
    let err = |x: Result<u64, i64>| x.err().unwrap_or(0);
    // Sizes: the pixel bound (the other windows hold pixels), 0, over 2,048, and 2^63.
    put(err(window_create(2048, 2048)));
    put(err(window_create(0, 5)));
    put(err(window_create(5, 2049)));
    put(err(window_create(1 << 63, 1)));
    let mut hs = [0u64; 4];
    for h in &mut hs {
        *h = window_create(32, 16).unwrap_or(0);
    }
    put(hs.iter().all(|&h| h != 0) as i64);
    put(err(window_create(32, 16))); // a fifth: the per-process bound
    let px = [0x80_8080u32; 16];
    let p = px.as_ptr() as u64;
    put(window_draw(hs[0], 0, 0, 4, &px)); // valid
    put(draw_raw(hs[0], &[0, 0, 4, 4], p, 60)); // a length that is not w * h * 4
    put(draw_raw(hs[0], &[30, 0, 4, 4], p, 64)); // past the right edge
    put(draw_raw(hs[0], &[0, 15, 4, 4], p, 64)); // below the content
    put(draw_raw(hs[0], &[u32::MAX, 0, 2, 1], p, 8)); // x + w overflows 32 bits
    put(draw_raw(hs[0], &[0, 0, u32::MAX, u32::MAX], p, 0)); // w * h far too big
    put(sc(26, hs[0], UNMAPPED, p, 64)); // the rectangle unmapped
    put(draw_raw(hs[0], &[0, 0, 4, 4], 0x1000, 64)); // pixels in the kernel half
    put(draw_raw(hs[0], &[0, 0, 4, 4], UNMAPPED, 64)); // pixels unmapped
    put(draw_raw(0x1234, &[0, 0, 4, 4], p, 64)); // forged
    put(draw_raw(block().handles[0], &[0, 0, 4, 4], p, 64)); // a channel
    put(draw_raw(foreign, &[0, 0, 4, 4], p, 64)); // another process's window
    put(sc(27, hs[0], UNMAPPED, 0, 0)); // an event record unmapped
    put(sc(27, hs[0], 0x1000, 0, 0)); // an event record in the kernel half
    put(sc(27, foreign, UNMAPPED, 0, 0));
    put(close(hs[3]));
    put(draw_raw(hs[3], &[0, 0, 4, 4], p, 64)); // closed
    put(close(hs[3]));
    let gone = hs[3];
    hs[3] = window_create(32, 16).unwrap_or(0);
    put((hs[3] != 0) as i64);
    put(window_event(hs[3]).map_or(-99, |e| e.map_or(0, |e| e[0] as i64))); // its focus
    // Titles (GUI1): one valid, then refusals that leave it and b's title as they are.
    put(window_title(hs[0], b"culprit"));
    put(window_title(hs[0], &[b'x'; TITLE_MAX + 1])); // too long
    put(window_title(hs[0], b"")); // empty
    put(window_title(hs[0], b"a\x01b")); // a control byte
    put(window_title(hs[0], b"caf\xC3\xA9")); // beyond ASCII
    put(sc(42, hs[0], UNMAPPED, 8, 0)); // unmapped
    put(sc(42, hs[0], 0x1000, 8, 0)); // in the kernel half
    put(sc(42, hs[0], p, 1 << 63, 0)); // a length far too big
    put(window_title(foreign, b"stolen")); // another process's window
    put(window_title(block().handles[0], b"x")); // a channel
    put(window_title(0x1234, b"x")); // forged
    // `handle_wait` on windows (GUI11): a queued event is ready and a drained queue is not; a
    // foreign, closed or forged handle is refused, also beside a valid one.
    put(wait_poll(&[hs[0]])); // its focus events
    while let Ok(Some(_)) = window_event(hs[0]) {}
    put(wait_poll(&[hs[0]])); // none queued
    put(wait_any(&[hs[0], block().handles[0]])); // standard output has room
    put(wait_poll(&[foreign]));
    put(wait_poll(&[gone]));
    put(wait_any(&[hs[0], 0x1234]));
    // `window_set` (GUI8): one valid minimum, then sizes, areas and a kind out of range, and
    // foreign, wrong-class and forged handles.
    put(sc(50, hs[0], 1, 40, 20));
    put(sc(50, hs[0], 2, 1 | 2 << 32, 3 | 4 << 32)); // a valid text area
    put(sc(50, hs[0], 1, 0, 5));
    put(sc(50, hs[0], 1, 5, 2049));
    put(sc(50, hs[0], 1, 1 << 63, 1));
    put(sc(50, hs[0], 9, 1, 1)); // no such kind
    put(sc(50, hs[0], 2, 0, 2049 | 1 << 32));
    put(sc(50, hs[0], 2, 2049 << 32, 1 | 1 << 32)); // y alone too big
    put(sc(50, hs[0], 2, 0, 1 | 2049 << 32)); // h alone too big
    put(sc(50, hs[0], 2, u64::MAX, u64::MAX));
    put(sc(50, foreign, 1, 40, 20));
    put(sc(50, block().handles[0], 1, 40, 20));
    put(sc(50, 0x1234, 2, 0, 1 | 1 << 32));
    put(sc(50, gone, 1, 40, 20)); // closed
    let rect = [0, 0, 40, 20];
    for h in [foreign, gone, block().handles[0], 0x1234] {
        put(err(window_child(h, WS_MODAL, rect)));
    }
    put(sc(50, hs[0], WS_MENU, UNMAPPED, p));
    put(sc(50, hs[0], WS_CHILD, rect.as_ptr() as u64, UNMAPPED));
    put(err(window_child(hs[0], WS_MODAL, [0, 0, -1, 5])));
    let mut out = [0u8; 8 * 64];
    for (d, v) in out.chunks_exact_mut(8).zip(&r[..i]) {
        d.copy_from_slice(&v.to_le_bytes());
    }
    stdout(&out[..8 * i]);
    // SAFETY: none; the page fault, with four windows held, is the test.
    unsafe { (8 as *mut u8).write_volatile(1) };
    5
}
