//! Synthetic keyboard events. Never put the sample, or the unlock digits,
//! in the run manifest, executable, command, serial log or screenshot.
use super::{Stage, Vault};

pub fn code(out: &mut [u8; 32], replacement: bool) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = core::hint::black_box(i as u8).wrapping_mul(73).wrapping_add(if replacement { 97 } else { 49 });
    }
}

pub fn type_sample(v: &mut Vault, to: u64, replacement: bool) {
    match v.stage {
        Stage::Session | Stage::Save => {
            for i in 0..if replacement { 30 } else { 29 } {
                v.key(to, 65 + (i * 7) % 26);
            }
        }
        Stage::Unlock => {
            let mut bytes = [0; 32];
            code(&mut bytes, replacement);
            for b in bytes {
                for n in [b >> 4, b & 15] {
                    v.key(to, u32::from(b"0123456789abcdef"[n as usize]));
                }
            }
            super::model::wipe(&mut bytes);
        }
        _ => {}
    }
}

pub fn probe() -> u32 {
    use super::tos::*;
    let Ok(h) = open(b"Demo/tos.rs", OPEN_READ) else { return 2 };
    close(h);
    for name in [b"Anthropic.EVEKEY".as_slice(), b"OpenAI.EVEKEY"] {
        if open(name, OPEN_READ) != Err(E_RIGHTS) { return 3; }
    }
    0
}
