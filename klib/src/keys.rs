//! Key names of the desk's bindings (GUI23, GUI55), for `klib::win` and the settings store.
//! The Settings application keeps a copy of `name` (`key_text` in tools/apps/settings.rs),
//! since the SDK does not export this file; a host test keeps the two alike.
use crate::ui::{ALT, CTRL, K_DOWN, K_LEFT, K_RIGHT, K_UP, SHIFT, SUPER};
use alloc::vec::Vec;

/// F4, for Alt+F4; an application that gets it alone may ignore it.
pub const K_F4: u32 = 0x104;
pub const K_PRINT: u32 = 0x105;

const MODS: [(u32, &[u8]); 4] = [
    (SUPER, b"Super+"),
    (CTRL, b"Ctrl+"),
    (ALT, b"Alt+"),
    (SHIFT, b"Shift+"),
];

const NAMED: [(u32, &[u8]); 10] = [
    (0x20, b"Space"),
    (9, b"Tab"),
    (10, b"Enter"),
    (0x1B, b"Esc"),
    (K_UP, b"Up"),
    (K_DOWN, b"Down"),
    (K_LEFT, b"Left"),
    (K_RIGHT, b"Right"),
    (K_F4, b"F4"),
    (K_PRINT, b"Print Screen"),
];

/// The name of a key as the key list shows it, such as `Alt+Shift+Tab`; ending in `?` for a
/// key it cannot name.
pub fn name(mods: u32, code: u32) -> Vec<u8> {
    let mut s = Vec::new();
    for (bit, name) in MODS {
        if mods & bit != 0 {
            s.extend_from_slice(name);
        }
    }
    match NAMED.iter().find(|n| n.0 == code) {
        Some(n) => s.extend_from_slice(n.1),
        None if (0x21..0x7F).contains(&code) => s.push((code as u8).to_ascii_uppercase()),
        None => s.push(b'?'),
    }
    s
}

/// The (modifiers, code) that `name` names as `text`; `None` for any other text, so every
/// accepted text is canonical. A letter is lowercase unless Shift is held, as keys arrive.
pub fn parse(text: &[u8]) -> Option<(u32, u32)> {
    let (mut mods, mut rest) = (0, text);
    for (bit, name) in MODS {
        if let Some(r) = rest.strip_prefix(name) {
            mods |= bit;
            rest = r;
        }
    }
    let code = match (NAMED.iter().find(|n| n.1 == rest), rest) {
        (Some(n), _) => n.0,
        (None, &[c]) if mods & SHIFT == 0 => u32::from(c.to_ascii_lowercase()),
        (None, &[c]) => u32::from(c),
        _ => return None,
    };
    (!text.ends_with(b"?") && name(mods, code) == text).then_some((mods, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::String;

    /// Settings' `key_text` names keys as `name` does: the same modifier prefixes in the same
    /// order, the same named keys with the same codes, and printable ASCII in upper case.
    #[test]
    fn settings_copy_matches() {
        let src = include_str!("../../tools/apps/settings.rs");
        let start = src.find("fn key_text(").unwrap();
        let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
        let mods: String = MODS
            .iter()
            .map(|(bit, n)| {
                let ident = match *bit {
                    SUPER => "SUPER",
                    CTRL => "CTRL",
                    ALT => "ALT",
                    _ => "SHIFT",
                };
                format!("(ui::{ident}, \"{}\"),", core::str::from_utf8(n).unwrap())
            })
            .collect();
        let flat: String = body.split_whitespace().collect();
        assert!(flat.contains(&mods.replace(' ', "")), "{mods}");
        let mut arms = 0;
        for line in body.lines() {
            let Some((code, rest)) = line.trim().split_once(" => s.push_str(\"") else {
                continue;
            };
            let name = rest.trim_end_matches("\"),");
            let code = match code {
                "K_UP" => K_UP,
                "K_DOWN" => K_DOWN,
                "K_LEFT" => K_LEFT,
                "K_RIGHT" => K_RIGHT,
                c => match c.strip_prefix("0x") {
                    Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
                    None => c.parse().unwrap(),
                },
            };
            assert!(NAMED.contains(&(code, name.as_bytes())), "{line}");
            arms += 1;
        }
        assert_eq!(arms, NAMED.len());
        assert!(flat.contains("0x21..0x7F=>s.push((codeasu8).to_ascii_uppercase()aschar),"));
        assert!(flat.contains("_=>s.push('?'),"));
    }

    #[test]
    fn names_parse_back() {
        assert_eq!(name(ALT | SHIFT, 9), b"Alt+Shift+Tab");
        assert_eq!(name(SUPER, 10), b"Super+Enter");
        assert_eq!(name(0, 0x7F), b"?");
        assert_eq!(name(0, 0x200), b"?");
        for (mods, code) in [
            (SUPER, u32::from(b'k')),
            (SUPER | SHIFT, u32::from(b'K')),
            (SUPER | SHIFT, u32::from(b'!')),
            (CTRL, u32::from(b'c')),
            (SUPER, u32::from(b'+')),
            (ALT, K_PRINT),
            (SUPER | CTRL | ALT | SHIFT, K_F4),
            (0, 0x20),
        ] {
            assert_eq!(
                parse(&name(mods, code)),
                Some((mods, code)),
                "{mods} {code}"
            );
        }
        // Only the canonical text: modifier order, case and spelling.
        for bad in [
            &b"Alt+Super+K"[..],
            b"super+K",
            b"Super+k",
            b"Super+",
            b"Super+KK",
            b"Super+?",
            b"?",
            b"",
            b"Super+Super+K",
            b"Super+ K",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }
}
