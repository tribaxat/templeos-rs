use tls::credentials::{MAX, Slot::*, code_key, decode, matches, open, seal};

#[test]
fn possession_confirmation() {
    let code = [0xab; 32];
    let mut scratch = [0; 32];
    let text = "ab".repeat(32);
    assert!(matches(text.as_bytes(), &code, &mut scratch));
    let mut other = code;
    other[31] ^= 1;
    assert!(!matches(text.as_bytes(), &other, &mut scratch));
    for invalid in [
        String::new(),
        "ab".repeat(31),
        "ab".repeat(33),
        "AB".repeat(32),
        text.clone() + " ",
    ] {
        assert!(!matches(invalid.as_bytes(), &code, &mut scratch));
    }
    // The grouped, uppercase form typed key by key.
    let typed: Vec<u8> = "ABAB abab "
        .repeat(8)
        .bytes()
        .filter_map(code_key)
        .collect();
    assert_eq!(typed, text.as_bytes());
    assert_eq!(code_key(b'G'), Some(b'G'));
}

#[test]
fn external_code_only() {
    let mut code = [0; 32];
    let text = "ab".repeat(32);
    assert!(decode(text.as_bytes(), &mut code));
    assert_eq!(code, [0xab; 32]);
    for invalid in [
        "ab".repeat(31),
        "AA".repeat(32),
        " g".repeat(32),
        text + "\n",
    ] {
        assert!(!decode(invalid.as_bytes(), &mut code));
    }
}

#[test]
fn authenticated_slot_and_framing() {
    let code = [42; 32];
    let mut buf = [0; MAX];
    for slot in [OpenAi, Anthropic] {
        for key in [&b"sentinel-slot-key"[..], &[1; 512]] {
            let len = seal(slot, &code, key, &mut buf).unwrap();
            let mut copy = buf;
            assert_eq!(open(slot, &code, &mut copy[..len]), Some(key));
            assert!(!buf[..len].windows(key.len()).any(|w| w == key));
            assert_eq!(open(slot, &[0; 32], &mut buf[..len]), None);
            let other = if slot == OpenAi { Anthropic } else { OpenAi };
            assert_eq!(open(other, &code, &mut buf[..len]), None);
            for i in 0..len {
                let mut corrupt = buf;
                corrupt[i] ^= 1;
                assert_eq!(open(slot, &code, &mut corrupt[..len]), None);
                assert_eq!(open(slot, &code, &mut buf[..i]), None);
            }
            let mut extra = buf[..len].to_vec();
            extra.push(0);
            assert_eq!(open(slot, &code, &mut extra), None);
            seal(slot, &code, key, &mut copy).unwrap();
            assert_ne!(copy, buf);
        }
        for invalid in [&[][..], &[0; 513]] {
            assert_eq!(seal(slot, &code, invalid, &mut buf), None);
        }
    }
}
