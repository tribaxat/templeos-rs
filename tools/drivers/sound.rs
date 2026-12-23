//! The start-up sound (docs/AD22-Driver-Agent.md "Start-up sound"): plays the project's own
//! recording once and ends. The kernel starts it with the `GRANT_DEVICE` right beside the
//! session and waits for nothing it does. It takes the grant of QEMU's HD Audio controller
//! 00:06.0, keeps the PCM pages filled ahead of the stream and sleeps in between. Any failure
//! ends the process; the kernel then stops the controller and takes the pages back.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;
use tos::yield_now;

mod hda;

const CHANNEL_CREATE: u64 = 4;
const DEVICE_GRANT: u64 = 61;
const DMA_ALLOC: u64 = 62;
const BDF: u64 = 6 << 3;
/// All of the grant's DMA budget but the control page: 0.66 s of sound, so that a busy start of
/// Eve does not outrun the refill.
const PCM_PAGES: u64 = 31;
/// Between refills, and how many of them in a row may find the stream standing still.
const SLEEP_MS: u64 = 50;
const STALLS: u32 = 20;

/// 48 kHz, 16 bits, mono; the samples are the file's last chunk.
static WAV: &[u8] = include_bytes!("../../docs/art/Ascension.wav");
const DATA: usize = 78;
const _: () = {
    const FILE: &[u8] = include_bytes!("../../docs/art/Ascension.wav");
    const fn word(at: usize) -> u32 {
        u32::from_le_bytes([FILE[at], FILE[at + 1], FILE[at + 2], FILE[at + 3]])
    }
    assert!(word(20) == 0x1_0001 && word(24) == 48_000 && word(32) == 0x10_0002);
    assert!(word(DATA - 8) == u32::from_le_bytes(*b"data"));
    assert!(word(DATA - 4) as usize == FILE.len() - DATA);
};

/// Sample `i` of the recording, silence after its end.
fn sample(i: usize) -> i16 {
    match WAV.get(DATA + 2 * i..DATA + 2 * i + 2) {
        Some(&[lo, hi]) => i16::from_le_bytes([lo, hi]),
        _ => 0,
    }
}

fn play() -> Result<(), &'static [u8]> {
    let call = |nr, a, b, out: &mut [u64]| tos::sc(nr, a, b, out.as_mut_ptr() as u64, 0);
    let mut bar = [0u64; 3];
    let grant = tos::sc(DEVICE_GRANT, BDF, bar.as_mut_ptr() as u64, 0, 0);
    let grant = u64::try_from(grant).map_err(|_| &b"sound: no grant"[..])?;
    let (mut ctl, mut pcm, mut quiet) = ([0u64; 2], [0u64; 2], [0u64; 2]);
    if call(DMA_ALLOC, grant, 1, &mut ctl) != 0
        || call(DMA_ALLOC, grant, PCM_PAGES, &mut pcm) != 0
        || tos::sc(CHANNEL_CREATE, quiet.as_mut_ptr() as u64, 0, 0, 0) != 0
    {
        return Err(b"sound: no memory");
    }
    let mut d = hda::Dev {
        bar: bar[0] as *mut u8,
        ctl: ctl[0] as *mut u8,
        ctl_iova: ctl[1],
        pcm: pcm[0] as *mut u8,
        pcm_iova: pcm[1],
        pcm_bytes: PCM_PAGES as usize * 4096,
        wp: 0,
        rp: 0,
    };
    let (ring, frames) = (d.pcm_bytes / 4, (WAV.len() - DATA) / 2);
    (0..ring).for_each(|i| d.frame(i, sample(i)));
    if d.r16(0) != 0x4401 || !d.reset() || !d.rings(ctl[1] + 0x400) || !d.route() || !d.start() {
        return Err(b"sound: no codec");
    }
    // The silence after the last sample lets the codec's own buffer run out.
    let (mut filled, mut played, mut last, mut stalls) = (ring, 0u64, 0, 0);
    while played < 4 * (frames + ring) as u64 {
        // Nobody sends on this channel: the wait is a sleep.
        if tos::wait_timeout(&quiet[1..], SLEEP_MS) < 0 {
            return Err(b"sound: no sleep");
        }
        let moved = d.moved(&mut last);
        stalls = if moved == 0 { stalls + 1 } else { 0 };
        if stalls == STALLS {
            return Err(b"sound: the stream stands still");
        }
        played += moved;
        let upto = played as usize / 4 + ring;
        (filled..upto).for_each(|i| d.frame(i, sample(i)));
        filled = upto;
    }
    d.stop();
    tos::close(grant);
    Ok(())
}

fn main() -> u32 {
    match play() {
        Ok(()) => {
            tos::debug(b"sound: played");
            0
        }
        Err(e) => {
            tos::debug(e);
            1
        }
    }
}
