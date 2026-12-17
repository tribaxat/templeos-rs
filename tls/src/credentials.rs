//! D34. One independently keyed native account per provider. No I/O or key cache.
use chacha20poly1305::{AeadInOut, KeyInit, XChaCha20Poly1305};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Slot {
    Anthropic = 1,
    OpenAi = 2,
}

// Purpose, version, account, provider, little-endian payload length, nonce.
const PREFIX: &[u8; 10] = b"EveAPI\0\x01\x01:";
const HEADER: usize = PREFIX.len() + 3 + 24;
const TAG: usize = 16;
pub const MAX: usize = HEADER + 512 + TAG;

/// Exactly 64 lowercase hex digits. Do not accept a password or trim input.
pub fn decode(text: &[u8], out: &mut [u8; 32]) -> bool {
    if text.len() != 64 || !text.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
    for (pair, byte) in text.chunks_exact(2).zip(out) {
        *byte = digit(pair[0]) << 4 | digit(pair[1]);
    }
    true
}

/// A key typed into a code field: spaces are dropped and A to F become lowercase, so the
/// grouped display can be copied either way. `decode` stays strict.
pub fn code_key(k: u8) -> Option<u8> {
    match k {
        b' ' => None,
        b'A'..=b'F' => Some(k | 0x20),
        _ => Some(k),
    }
}

/// `text` decodes to `code`, compared in constant time over all 32 bytes. Caller wipes scratch.
pub fn matches(text: &[u8], code: &[u8; 32], scratch: &mut [u8; 32]) -> bool {
    let ok = decode(text, scratch);
    let diff = scratch.iter().zip(code).fold(0, |d, (a, b)| d | (a ^ b));
    ok & (core::hint::black_box(diff) == 0)
}

/// Caller wipes scratch on every exit, including authentication or entropy failure.
pub fn seal(slot: Slot, code: &[u8; 32], key: &[u8], scratch: &mut [u8; MAX]) -> Option<usize> {
    seal_with(slot, code, key, scratch, crate::random)
}

fn seal_with(
    slot: Slot,
    code: &[u8; 32],
    key: &[u8],
    scratch: &mut [u8; MAX],
    random: impl FnOnce(&mut [u8]) -> Result<(), crate::Error>,
) -> Option<usize> {
    if !(1..=512).contains(&key.len()) {
        return None;
    }
    let (head, rest) = scratch.split_at_mut(HEADER);
    head[..10].copy_from_slice(PREFIX);
    head[10] = slot as u8;
    head[11..13].copy_from_slice(&(key.len() as u16).to_le_bytes());
    random(&mut head[13..]).ok()?;
    let (body, tail) = rest.split_at_mut(key.len());
    body.copy_from_slice(key);
    let nonce = <&[u8; 24]>::try_from(&head[13..]).ok()?;
    let tag = XChaCha20Poly1305::new(code.into())
        .encrypt_inout_detached(nonce.into(), head, body.into())
        .ok()?;
    tail[..TAG].copy_from_slice(&tag);
    Some(HEADER + key.len() + TAG)
}

pub fn open<'a>(slot: Slot, code: &[u8; 32], record: &'a mut [u8]) -> Option<&'a [u8]> {
    if !(HEADER + TAG + 1..=MAX).contains(&record.len()) {
        return None;
    }
    let (head, rest) = record.split_at_mut(HEADER);
    let len = u16::from_le_bytes([head[11], head[12]]) as usize;
    if &head[..10] != PREFIX || head[10] != slot as u8 || len + TAG != rest.len() {
        return None;
    }
    let (body, tail) = rest.split_at_mut(len);
    let nonce = <&[u8; 24]>::try_from(&head[13..]).ok()?;
    let tag = <&[u8; TAG]>::try_from(&*tail).ok()?;
    XChaCha20Poly1305::new(code.into())
        .decrypt_inout_detached(nonce.into(), head, (&mut *body).into(), tag.into())
        .ok()?;
    Some(body)
}

#[test]
fn entropy_failure_precedes_plaintext_copy() {
    let mut buf = [0; MAX];
    assert_eq!(
        seal_with(Slot::OpenAi, &[1; 32], b"sentinel", &mut buf, |_| Err(
            crate::Error::NoEntropy
        )),
        None
    );
    assert_eq!(buf[HEADER], 0);
}
