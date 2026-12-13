//! Firmware tables must stay inside the identity map and ACPI-owned RAM.
//! Host tests use synthetic descriptors, never live pointers.
#[cfg(not(test))]
use klib::acpi;

// The standalone rustc test uses the same parser as the kernel.
#[cfg(test)]
extern crate alloc;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../klib/src/acpi.rs"]
mod acpi;

/// Each request validates a span starting at the same firmware address.
/// Never let a bad extension silently select an otherwise valid RSDT.
pub fn rsdp<'a>(
    mut read: impl FnMut(usize) -> Result<&'a [u8], &'static str>,
) -> Result<acpi::Root, &'static str> {
    let prefix = read(20)?;
    if prefix.len() != 20 || !prefix.starts_with(b"RSD PTR ") || !acpi::sum_ok(prefix) {
        return Err("invalid RSDP prefix");
    }
    match prefix[15] {
        0 => return acpi::rsdp(prefix),
        1 => return Err("reserved RSDP revision"),
        _ => {}
    }
    let header = read(24)?;
    let Some([a, b, c, d]) = header.get(20..24) else {
        return Err("missing RSDP length");
    };
    let len = u32::from_le_bytes([*a, *b, *c, *d]) as usize;
    if len < acpi::HEADER {
        return Err("short extended RSDP");
    }
    let full = read(len)?;
    if full.len() != len || !acpi::sum_ok(full) {
        return Err("invalid extended RSDP checksum");
    }
    acpi::rsdp(full)
}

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
    use super::{acpi::Root, rsdp, valid};

    fn pointer(revision: u8, len: usize, rsdt: u32, xsdt: u64) -> Vec<u8> {
        let mut t = vec![0; len];
        t[..8].copy_from_slice(b"RSD PTR ");
        t[15] = revision;
        t[16..20].copy_from_slice(&rsdt.to_le_bytes());
        t[8] = t[..20].iter().fold(0u8, |a, b| a.wrapping_sub(*b));
        if len >= 36 {
            t[20..24].copy_from_slice(&(len as u32).to_le_bytes());
            t[24..32].copy_from_slice(&xsdt.to_le_bytes());
            if len > 36 {
                t[len - 1] = 7; // bytes beyond the standard header count too
            }
            t[32] = t.iter().fold(0u8, |a, b| a.wrapping_sub(*b));
        }
        t
    }

    fn parse(t: &[u8], addr: u64) -> Result<Root, &'static str> {
        rsdp(|len| {
            if !valid(
                addr,
                len,
                12288,
                [(4096, 1, true), (8192, 1, false)].into_iter(),
            ) {
                return Err("outside ACPI memory");
            }
            t.get(..len).ok_or("truncated")
        })
    }

    #[test]
    fn legacy_ends_at_boundary() {
        let t = pointer(0, 20, 0x1000, 0);
        assert_eq!(
            parse(&t, 8192 - 20),
            Ok(Root {
                addr: 0x1000,
                entry: 4
            })
        );
        assert!(parse(&t, 8192 - 19).is_err());
        assert!(parse(&t, u64::MAX - 18).is_err());
        assert!(parse(&pointer(0, 20, 0, 0), 4096).is_err());
        assert!(parse(&pointer(1, 20, 0x1000, 0), 4096).is_err());
    }

    #[test]
    fn extended_checks_declared_span() {
        for len in [36, 48] {
            let t = pointer(2, len, 0x1000, 0x1_0000_2000);
            assert_eq!(
                parse(&t, 8192 - len as u64),
                Ok(Root {
                    addr: 0x1_0000_2000,
                    entry: 8
                })
            );
            for available in [19, 20, 23, 24, len - 1] {
                assert!(parse(&t, 8192 - available as u64).is_err());
            }
            for offset in [0, 8, 32, len - 1] {
                let mut bad = t.clone();
                bad[offset] ^= 1;
                assert!(parse(&bad, 4096).is_err());
            }
            for declared in [0u32, 35, u32::MAX] {
                let mut bad = t.clone();
                bad[20..24].copy_from_slice(&declared.to_le_bytes());
                assert!(parse(&bad, 4096).is_err());
            }
        }
        assert!(parse(&pointer(2, 36, 0, 0), 4096).is_err());
        assert_eq!(
            parse(&pointer(2, 36, 0x1000, 0), 4096),
            Ok(Root {
                addr: 0x1000,
                entry: 4
            })
        );
    }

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
