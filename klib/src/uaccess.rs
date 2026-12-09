//! The user range of the modern profile (AD6, docs/AD6-Process-Contract.md): PML4 entries 1 to
//! 255, ending below the last canonical lower-half page. `check` is the range arithmetic every
//! system call applies to a user buffer before the kernel copies it once.
use crate::sys::E_FAULT;

/// First user address: PML4 entry 1.
pub const START: u64 = 0x0000_0080_0000_0000;
/// End of user space, exclusive. The last canonical lower-half page stays unmapped, so a
/// user `rip` or buffer never ends at the non-canonical boundary.
pub const END: u64 = 0x0000_7FFF_FFFF_F000;

/// `Ok` when `base..base + len` lies wholly in user space without overflow, or `len` is 0
/// (an empty buffer never touches memory). Canonical form follows from the range.
pub fn check(base: u64, len: u64) -> Result<(), i64> {
    if len == 0 || base >= START && base.checked_add(len).is_some_and(|end| end <= END) {
        Ok(())
    } else {
        Err(E_FAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uaccess_ranges() {
        for (base, len) in [
            (START, 1),
            (START, END - START),
            (END - 1, 1),
            (END - 4096, 4096),
            (0, 0),
            (u64::MAX, 0),
            (0x8000_0000_0000_0000, 0),
        ] {
            assert_eq!(check(base, len), Ok(()), "{base:#x}+{len:#x}");
        }
        for (base, len) in [
            (u64::MAX, 2),              // overflows
            (u64::MAX - 7, 16),         // overflows
            (0x8000_0000_0000_0000, 1), // not canonical
            (0xFFFF_8000_0000_0000, 8), // upper half
            (START - 1, 2),             // starts in the kernel half
            (START - 4096, 4096),       // the kernel half only
            (0, 1),
            (END - 1, 2), // crosses the end
            (END, 1),
            (START, END - START + 1),
        ] {
            assert_eq!(check(base, len), Err(E_FAULT), "{base:#x}+{len:#x}");
        }
    }
}
