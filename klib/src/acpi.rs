//! ACPI table parser. The original has none: it assumes the local APIC at 0xFEE00000 and
//! the HPET at 0xFED00000, uses the 8259 and asks the BIOS about PCI (Kernel/KernelA.HH:529,
//! Kernel/KMain.HC:98-119, Kernel/PCIBIOS.HC). The tables are firmware data, so every
//! offset is checked against the slice and nothing here can panic. No AML.

fn bytes<const N: usize>(t: &[u8], at: usize) -> Option<[u8; N]> {
    t.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(t: &[u8], at: usize) -> Option<u16> {
    bytes(t, at).map(u16::from_le_bytes)
}

fn u32_at(t: &[u8], at: usize) -> Option<u32> {
    bytes(t, at).map(u32::from_le_bytes)
}

fn u64_at(t: &[u8], at: usize) -> Option<u64> {
    bytes(t, at).map(u64::from_le_bytes)
}

/// True if the bytes add up to zero, as every ACPI structure must.
pub fn sum_ok(t: &[u8]) -> bool {
    t.iter().fold(0u8, |a, &b| a.wrapping_add(b)) == 0
}

/// The size of a table header.
pub const HEADER: usize = 36;

/// Where the root table is and how wide its entries are: 8 bytes in an XSDT, 4 in an RSDT.
#[derive(Debug, PartialEq)]
pub struct Root {
    pub addr: u64,
    pub entry: usize,
}

/// Reads the root pointer structure. `t` holds its first 36 bytes; an ACPI 1.0 structure
/// uses 20 of them.
pub fn rsdp(t: &[u8]) -> Result<Root, &'static str> {
    if t.get(..8) != Some(b"RSD PTR ") {
        return Err("ACPI root pointer has no signature");
    }
    if !t.get(..20).is_some_and(sum_ok) {
        return Err("ACPI root pointer has a bad checksum");
    }
    // The extended part counts only if its own checksum holds; otherwise fall back to the RSDT.
    let xsdt = u32_at(t, 20)
        .filter(|&len| t[15] >= 2 && len as usize >= HEADER)
        .and_then(|len| t.get(..len as usize))
        .filter(|ext| sum_ok(ext))
        .and_then(|_| u64_at(t, 24))
        .filter(|&addr| addr != 0);
    if let Some(addr) = xsdt {
        return Ok(Root { addr, entry: 8 });
    }
    match u32_at(t, 16) {
        Some(addr) if addr != 0 => Ok(Root {
            addr: addr as u64,
            entry: 4,
        }),
        _ => Err("ACPI root pointer names no root table"),
    }
}

/// The length a table header declares. `header` holds at least its first 8 bytes.
pub fn table_len(header: &[u8]) -> Result<usize, &'static str> {
    match u32_at(header, 4) {
        Some(len) if (HEADER..1 << 24).contains(&(len as usize)) => Ok(len as usize),
        _ => Err("ACPI table has an impossible length"),
    }
}

/// The table addresses listed in a root table.
pub fn entries(root: &[u8], entry: usize) -> impl Iterator<Item = u64> + '_ {
    let body = root.get(HEADER..).unwrap_or(&[]);
    let wide = entry == 8;
    body.chunks_exact(if wide { 8 } else { 4 })
        .filter_map(move |c| match wide {
            true => u64_at(c, 0),
            false => u32_at(c, 0).map(u64::from),
        })
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ioapic {
    pub addr: u32,
    /// The first global system interrupt of this IOAPIC.
    pub gsi_base: u32,
}

/// Where an ISA interrupt arrives: its global system interrupt and the MPS INTI flags.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Isa {
    pub gsi: u32,
    pub flags: u16,
}

#[derive(Debug, PartialEq)]
pub struct Madt {
    pub lapic: u64,
    /// Processors that are enabled or can be brought online.
    pub cpus: usize,
    pub ioapics: [Ioapic; 8],
    pub ioapic_cnt: usize,
    /// Indexed by ISA IRQ number; without an override an IRQ is its own interrupt.
    pub isa: [Isa; 16],
}

/// Reads the MADT (signature `APIC`).
pub fn madt(t: &[u8]) -> Result<Madt, &'static str> {
    let mut m = Madt {
        lapic: u32_at(t, 36).ok_or("MADT is too short")? as u64,
        cpus: 0,
        ioapics: [Ioapic::default(); 8],
        ioapic_cnt: 0,
        isa: core::array::from_fn(|i| Isa {
            gsi: i as u32,
            flags: 0,
        }),
    };
    let mut at = 44;
    while at < t.len() {
        let (Some(&ty), Some(&len)) = (t.get(at), t.get(at + 1)) else {
            return Err("MADT record is cut off");
        };
        let Some(r) = t.get(at..at + len as usize).filter(|_| len >= 2) else {
            return Err("MADT record overruns the table");
        };
        match ty {
            0 => m.cpus += u32_at(r, 4).is_some_and(|f| f & 3 != 0) as usize,
            9 => m.cpus += u32_at(r, 8).is_some_and(|f| f & 3 != 0) as usize,
            1 => {
                if let (Some(addr), Some(gsi_base), Some(slot)) =
                    (u32_at(r, 4), u32_at(r, 8), m.ioapics.get_mut(m.ioapic_cnt))
                {
                    *slot = Ioapic { addr, gsi_base };
                    m.ioapic_cnt += 1;
                }
            }
            2 => {
                if let (Some(&irq), Some(gsi), Some(flags)) = (r.get(3), u32_at(r, 4), u16_at(r, 8))
                    && let Some(slot) = m.isa.get_mut(irq as usize)
                {
                    *slot = Isa { gsi, flags };
                }
            }
            5 => m.lapic = u64_at(r, 4).unwrap_or(m.lapic),
            _ => {}
        }
        at += len as usize;
    }
    Ok(m)
}

/// The base address of the HPET's registers (signature `HPET`).
pub fn hpet(t: &[u8]) -> Result<u64, &'static str> {
    match (t.get(40), u64_at(t, 44)) {
        (Some(0), Some(addr)) if addr != 0 => Ok(addr),
        (Some(0), _) | (None, _) => Err("HPET table is too short or has no address"),
        _ => Err("HPET is not memory mapped"),
    }
}

/// The first PCI configuration space segment of the MCFG table.
#[derive(Debug, PartialEq)]
pub struct Mcfg {
    pub base: u64,
    pub segment: u16,
    pub bus_start: u8,
    pub bus_end: u8,
}

pub fn mcfg(t: &[u8]) -> Option<Mcfg> {
    Some(Mcfg {
        base: u64_at(t, 44)?,
        segment: u16_at(t, 52)?,
        bus_start: *t.get(54)?,
        bus_end: *t.get(55)?,
    })
}

/// What the kernel takes from the FADT (signature `FACP`).
#[derive(Debug, PartialEq)]
pub struct Fadt {
    /// False when the table says there is no keyboard controller at ports 0x60 and 0x64.
    /// A table older than ACPI 2.0 cannot say, so it counts as present.
    pub i8042: bool,
    /// The reset register: address space (0 memory, 1 port), address, and the value to write.
    pub reset: Option<(u8, u64, u8)>,
}

pub fn fadt(t: &[u8]) -> Fadt {
    let new = t.get(8).is_some_and(|&revision| revision >= 3);
    let reset = match (u32_at(t, 112), t.get(116), u64_at(t, 120), t.get(128)) {
        (Some(flags), Some(&space), Some(addr), Some(&value)) if flags & 1 << 10 != 0 => {
            Some((space, addr, value))
        }
        _ => None,
    };
    Fadt {
        i8042: !new || u16_at(t, 109).is_none_or(|arch| arch & 2 != 0),
        reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// A table with a header, a length and a checksum that are right.
    fn sdt(sig: &[u8; 4], revision: u8, body: &[u8]) -> Vec<u8> {
        let mut t = vec![0; HEADER];
        t[..4].copy_from_slice(sig);
        t[4..8].copy_from_slice(&((HEADER + body.len()) as u32).to_le_bytes());
        t[8] = revision;
        t.extend_from_slice(body);
        t[9] = 0u8.wrapping_sub(t.iter().fold(0, |a: u8, &b| a.wrapping_add(b)));
        t
    }

    fn root_pointer(revision: u8, rsdt: u32, xsdt: u64) -> Vec<u8> {
        let mut t = vec![0; 36];
        t[..8].copy_from_slice(b"RSD PTR ");
        t[15] = revision;
        t[16..20].copy_from_slice(&rsdt.to_le_bytes());
        t[20..24].copy_from_slice(&36u32.to_le_bytes());
        t[24..32].copy_from_slice(&xsdt.to_le_bytes());
        t[8] = 0u8.wrapping_sub(t[..20].iter().fold(0, |a: u8, &b| a.wrapping_add(b)));
        t[32] = 0u8.wrapping_sub(t.iter().fold(0, |a: u8, &b| a.wrapping_add(b)));
        t
    }

    #[test]
    fn root_pointer_and_root_table() {
        assert_eq!(
            rsdp(&root_pointer(2, 0x1000, 0x2000)),
            Ok(Root {
                addr: 0x2000,
                entry: 8
            })
        );
        assert_eq!(
            rsdp(&root_pointer(0, 0x1000, 0x2000)),
            Ok(Root {
                addr: 0x1000,
                entry: 4
            })
        );
        let mut bad = root_pointer(2, 0x1000, 0x2000);
        bad[30] ^= 1; // extended checksum fails: the RSDT is used
        assert_eq!(
            rsdp(&bad),
            Ok(Root {
                addr: 0x1000,
                entry: 4
            })
        );
        bad[16] ^= 1;
        assert!(rsdp(&bad).is_err());
        assert!(rsdp(&root_pointer(0, 0, 0)).is_err());
        assert!(rsdp(b"RSD PTR").is_err());
        assert!(rsdp(&[0; 36]).is_err());

        let xsdt = sdt(
            b"XSDT",
            1,
            &[0x10, 0, 0, 0, 1, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 9],
        );
        assert!(sum_ok(&xsdt));
        assert_eq!(table_len(&xsdt), Ok(HEADER + 17));
        assert_eq!(entries(&xsdt, 8).collect::<Vec<_>>(), [0x1_0000_0010, 0x20]);
        assert_eq!(entries(&xsdt, 4).collect::<Vec<_>>(), [0x10, 1, 0x20, 0]);
        assert!(table_len(&[0; 8]).is_err());
        assert!(table_len(&[0xFF; 8]).is_err());
        assert!(table_len(&[0; 3]).is_err());
        assert_eq!(entries(&[0; 5], 8).count(), 0);
    }

    #[test]
    fn madt_records() {
        let mut body = vec![0x00, 0x00, 0xE0, 0xFE, 1, 0, 0, 0]; // local APIC address, flags
        body.extend([0, 8, 0, 0, 1, 0, 0, 0]); // processor 0, enabled
        body.extend([0, 8, 1, 1, 0, 0, 0, 0]); // processor 1, disabled
        body.extend([1, 12, 2, 0, 0x00, 0x00, 0xC0, 0xFE, 0, 0, 0, 0]); // IOAPIC
        body.extend([2, 10, 0, 0, 2, 0, 0, 0, 0, 0]); // IRQ 0 arrives as interrupt 2
        body.extend([2, 10, 0, 9, 9, 0, 0, 0, 0x0D, 0]); // IRQ 9: level, active high
        body.extend([2, 10, 0, 99, 9, 0, 0, 0, 0, 0]); // not an ISA IRQ: ignored
        body.extend([4, 6, 0xFF, 0, 0, 1]); // a record type the kernel does not use
        let m = madt(&sdt(b"APIC", 3, &body)).unwrap();
        assert_eq!((m.lapic, m.cpus, m.ioapic_cnt), (0xFEE0_0000, 1, 1));
        assert_eq!(
            m.ioapics[0],
            Ioapic {
                addr: 0xFEC0_0000,
                gsi_base: 0
            }
        );
        assert_eq!(m.isa[0], Isa { gsi: 2, flags: 0 });
        assert_eq!(m.isa[1], Isa { gsi: 1, flags: 0 });
        assert_eq!(
            m.isa[9],
            Isa {
                gsi: 9,
                flags: 0x0D
            }
        );

        let mut over = body.clone();
        over.extend([5, 12, 0, 0, 0, 0, 0, 0xEE, 1, 0, 0, 0]); // 64-bit address override
        assert_eq!(madt(&sdt(b"APIC", 3, &over)).unwrap().lapic, 0x1_EE00_0000);

        for cut in [body.len() - 1, body.len() - 5, 9] {
            assert!(
                madt(&sdt(b"APIC", 3, &body[..cut])).is_err(),
                "cut at {cut}"
            );
        }
        let mut zero = body.clone();
        zero[9] = 0; // a record of length 0 would never end
        assert!(madt(&sdt(b"APIC", 3, &zero)).is_err());
        assert!(madt(&[0; 30]).is_err());
        // More IOAPICs than there is room for: the extra ones are dropped.
        let many: Vec<u8> = (0..10)
            .flat_map(|i| [1, 12, i, 0, 0, 0, 0, 0, i, 0, 0, 0])
            .collect();
        assert_eq!(
            madt(&sdt(b"APIC", 3, &[&[0; 8][..], &many].concat()))
                .unwrap()
                .ioapic_cnt,
            8
        );
    }

    #[test]
    fn hpet_mcfg_and_fadt() {
        let mut body = vec![0; 20];
        body[8..16].copy_from_slice(&0xFED0_0000u64.to_le_bytes());
        assert_eq!(hpet(&sdt(b"HPET", 1, &body)), Ok(0xFED0_0000));
        body[4] = 1; // port space
        assert!(hpet(&sdt(b"HPET", 1, &body)).is_err());
        assert!(hpet(&sdt(b"HPET", 1, &[0; 20])).is_err());
        assert!(hpet(&sdt(b"HPET", 1, &[])).is_err());

        let mut body = vec![0; 8];
        body.extend(0xB000_0000u64.to_le_bytes());
        body.extend([0, 0, 0, 0xFF, 0, 0, 0, 0]);
        let want = Mcfg {
            base: 0xB000_0000,
            segment: 0,
            bus_start: 0,
            bus_end: 0xFF,
        };
        assert_eq!(mcfg(&sdt(b"MCFG", 1, &body)), Some(want));
        assert_eq!(mcfg(&sdt(b"MCFG", 1, &[0; 8])), None);

        let mut t = sdt(b"FACP", 6, &[0; 240]);
        assert_eq!(
            fadt(&t),
            Fadt {
                i8042: false,
                reset: None
            }
        );
        t[109] = 2;
        t[113] = 4; // flags bit 10: the reset register is supported
        t[116] = 1;
        t[120..122].copy_from_slice(&0xCF9u16.to_le_bytes());
        t[128] = 6;
        assert_eq!(
            fadt(&t),
            Fadt {
                i8042: true,
                reset: Some((1, 0xCF9, 6))
            }
        );
        assert_eq!(
            fadt(&sdt(b"FACP", 1, &[0; 80])),
            Fadt {
                i8042: true,
                reset: None
            }
        );
        assert_eq!(
            fadt(&[]),
            Fadt {
                i8042: true,
                reset: None
            }
        );
    }
}
