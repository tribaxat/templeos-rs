//! The boot profile (AD6, I54): `\Profile.TXT` of the boot volume names it. A missing file
//! selects the compatibility profile; any content but one of the two names is refused, never
//! taken for either profile.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// The original Adam/HolyC environment: ring 0, one address space, cooperative tasks.
    Compatibility,
    /// Protected processes (docs/AD6-Process-Contract.md); no HolyC runs in it.
    Modern,
}

/// The profile `\Profile.TXT` selects; `None` when the file is missing. Trailing spaces, tabs,
/// CR and LF are ignored; anything else must be exactly `compatibility` or `modern`.
pub fn select(file: Option<&[u8]>) -> Result<Profile, &'static str> {
    let Some(text) = file else {
        return Ok(Profile::Compatibility);
    };
    let end = text
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .map_or(0, |i| i + 1);
    match &text[..end] {
        b"compatibility" => Ok(Profile::Compatibility),
        b"modern" => Ok(Profile::Modern),
        _ => Err("names no known profile (compatibility or modern)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_profiles() {
        assert_eq!(select(None), Ok(Profile::Compatibility));
        assert_eq!(select(Some(b"compatibility")), Ok(Profile::Compatibility));
        assert_eq!(
            select(Some(b"compatibility\r\n")),
            Ok(Profile::Compatibility)
        );
        assert_eq!(select(Some(b"modern")), Ok(Profile::Modern));
        assert_eq!(select(Some(b"modern \t\n")), Ok(Profile::Modern));
        for bad in [
            &b""[..],
            b"\n",
            b"Modern",
            b" modern",
            b"modern\0",
            b"modern\nx",
            b"compat",
            b"\xEF\xBB\xBFmodern",
        ] {
            assert!(select(Some(bad)).is_err(), "{bad:?}");
        }
    }
}
