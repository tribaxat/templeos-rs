//! Firmware tables must stay inside the identity map and ACPI-owned RAM.
//! Host tests use synthetic descriptors, never live pointers.
#[cfg(not(test))]
pub fn contains(
    map: &impl uefi::mem::memory_map::MemoryMap,
    addr: u64,
    len: usize,
    top: u64,
) -> bool {
    use uefi::boot::MemoryType;
    valid(
        addr,
        len,
        top,
        map.entries().map(|d| {
            let acpi = matches!(
                d.ty,
                MemoryType::ACPI_RECLAIM | MemoryType::ACPI_NON_VOLATILE
            );
            (d.phys_start, d.page_count, acpi)
        }),
    )
}

fn valid(
    addr: u64,
    len: usize,
    top: u64,
    descriptors: impl Iterator<Item = (u64, u64, bool)>,
) -> bool {
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    if addr == 0 || len == 0 || len > isize::MAX as usize || end > top || end > 1 << 47 {
        return false;
    }
    let mut covered = false;
    for (start, pages, acpi) in descriptors {
        let Some(limit) = pages.checked_mul(4096).and_then(|n| start.checked_add(n)) else {
            return false;
        };
        if start >= end || limit <= addr || pages == 0 {
            continue;
        }
        // Reject ambiguous overlaps, partial coverage and firmware holes.
        if covered || !acpi || !start.is_multiple_of(4096) || start > addr || limit < end {
            return false;
        }
        covered = true;
    }
    covered
}

#[cfg(test)]
mod tests {
    use super::valid;

    #[test]
    fn firmware_bounds() {
        let ram = (4096, 2, true);
        let other = (12288, 1, false);
        let accepts = |addr, len| valid(addr, len, 16384, [ram, other].into_iter());
        assert!(accepts(4096, 8192));
        assert!(accepts(12288 - 36, 36));
        assert!(!accepts(12288 - 36, 37)); // header fits, body reaches MMIO
        assert!(!accepts(12288, 1));
        assert!(!accepts(4095, 2));
        assert!(!accepts(0, 1));
        assert!(!accepts(4096, 0));
        assert!(!accepts(u64::MAX - 1, 36));
        assert!(!valid(4096, 36, 4131, [ram].into_iter()));
        assert!(!valid(4096, 36, 16384, [ram, (4096, 1, false)].into_iter()));
        assert!(!valid(
            4096,
            36,
            16384,
            [(4096, u64::MAX, true)].into_iter()
        ));
    }
}
