//! The boot profile (AD6, I54): `\Profile.TXT` of the boot volume names it. A missing file
//! selects the caller's default: the modern profile, except in a `KERNEL_ADAM=dev` kernel, which
//! keeps compatibility as its default so the Adam gates run unchanged (#775). Any content but
//! one of the two names is refused, never taken for either profile.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// The original Adam/HolyC environment: ring 0, one address space, cooperative tasks.
    /// Only a `KERNEL_ADAM=dev` test kernel boots it (#775).
    Compatibility,
    /// Protected processes (docs/AD6-Process-Contract.md); no HolyC runs in it.
    Modern,
}

/// The profile `\Profile.TXT` selects; `default` when the file is missing. Trailing spaces,
/// tabs, CR and LF are ignored; anything else must be exactly `compatibility` or `modern`.
pub fn select(file: Option<&[u8]>, default: Profile) -> Result<Profile, &'static str> {
    let Some(text) = file else {
        return Ok(default);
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

/// The profile a kernel may boot: without the Adam developer build, compatibility is refused
/// like an unknown name (#775).
pub fn admit(p: Profile, adam: bool) -> Result<Profile, &'static str> {
    match p {
        Profile::Compatibility if !adam => {
            Err("names compatibility, which only a KERNEL_ADAM=dev kernel boots")
        }
        p => Ok(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_profiles() {
        for default in [Profile::Modern, Profile::Compatibility] {
            assert_eq!(select(None, default), Ok(default));
            assert_eq!(
                select(Some(b"compatibility"), default),
                Ok(Profile::Compatibility)
            );
            assert_eq!(
                select(Some(b"compatibility\r\n"), default),
                Ok(Profile::Compatibility)
            );
            assert_eq!(select(Some(b"modern"), default), Ok(Profile::Modern));
            assert_eq!(select(Some(b"modern \t\n"), default), Ok(Profile::Modern));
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
                assert!(select(Some(bad), default).is_err(), "{bad:?}");
            }
        }
    }

    #[test]
    fn admit_compatibility_only_in_adam_builds() {
        assert_eq!(admit(Profile::Modern, false), Ok(Profile::Modern));
        assert_eq!(admit(Profile::Modern, true), Ok(Profile::Modern));
        assert!(admit(Profile::Compatibility, false).is_err());
        assert_eq!(
            admit(Profile::Compatibility, true),
            Ok(Profile::Compatibility)
        );
    }
}
