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

/// True for the single-step trap a `syscall` run with TF set raises on the entry's first
/// instructions, `entry`, before it has left the user's stack: ring 0, vector 1 (#DB). The
/// kernel drops it; any other exception there is a kernel failure.
pub fn entry_trap(vector: u64, cs: u64, rip: u64, entry: core::ops::Range<u64>) -> bool {
    vector == 1 && cs & 3 == 0 && entry.contains(&rip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_traps() {
        let e = 0x1000..0x100C;
        assert!(entry_trap(1, 0x08, 0x1000, e.clone()));
        assert!(entry_trap(1, 0x08, 0x100B, e.clone()));
        assert!(!entry_trap(1, 0x08, 0x100C, e.clone())); // stack already switched
        assert!(!entry_trap(1, 0x08, 0x0FFF, e.clone()));
        assert!(!entry_trap(1, 0x23, 0x1000, e.clone())); // ring 3
        for v in [0, 2, 3, 8, 13, 14, 18] {
            assert!(!entry_trap(v, 0x08, 0x1000, e.clone()), "{v}");
        }
    }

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
