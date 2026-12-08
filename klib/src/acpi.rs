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

/// The FADT's reset register (ACPI 6.5 5.2.9, table 5.6): one byte written to memory, an
/// I/O port or a register of a PCI function on bus 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResetReg {
    /// The generic address structure's space: 0 memory, 1 I/O, 2 PCI configuration.
    pub space: u8,
    /// For PCI configuration: device in bits 32-47, function in 16-31, register in 0-15.
    pub addr: u64,
    pub value: u8,
}

/// What the kernel takes from the FADT (signature `FACP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fadt {
    /// False when the table says there is no keyboard controller at ports 0x60 and 0x64.
    /// A table older than ACPI 2.0 cannot say, so it counts as present.
    pub i8042: bool,
    pub reset: Result<ResetReg, &'static str>,
    /// The DSDT's address; 0 if the table names none.
    pub dsdt: u64,
    /// The I/O ports of the PM1a and PM1b control registers; PM1b is 0 when absent.
    pub pm1_cnt: Result<(u16, u16), &'static str>,
}

/// FADT flags (offset 112): RESET_REG_SUP and HW_REDUCED_ACPI.
const RESET_REG_SUP: u32 = 1 << 10;
const HW_REDUCED_ACPI: u32 = 1 << 20;

fn reset_reg(t: &[u8], flags: u32) -> Result<ResetReg, &'static str> {
    // The reset register came with ACPI 2.0; some 1.0b tables (revision 2) carry it too.
    if t.get(8).is_none_or(|&revision| revision < 2) || t.len() < 129 {
        return Err("FADT is older than ACPI 2.0 and has no reset register");
    }
    if flags & RESET_REG_SUP == 0 {
        return Err("FADT does not claim a reset register");
    }
    let (space, width, offset, addr, value) = (t[116], t[117], t[118], u64_at(t, 120), t[128]);
    let addr = addr
        .filter(|&a| a != 0)
        .ok_or("reset register has no address")?;
    if width != 8 || offset != 0 {
        return Err("reset register is not one whole byte");
    }
    let ok = match space {
        0 => true,
        1 => addr <= 0xFFFF,
        // Bus 0 and segment 0 only: bits 48-63 must be clear.
        2 => {
            addr >> 48 == 0
                && addr >> 32 & 0xFFFF < 32
                && addr >> 16 & 0xFFFF < 8
                && addr & 0xFFFF < 256
        }
        _ => return Err("reset register is in an unsupported address space"),
    };
    match ok {
        true => Ok(ResetReg { space, addr, value }),
        false => Err("reset register address is out of range"),
    }
}

/// The PM1 control ports. A nonzero extended field (offsets 172 and 184, ACPI 2.0 on) in I/O
/// space takes precedence over the 32-bit one (offsets 64 and 68), as ACPI 6.5 5.2.9 requires;
/// an extended field in another space can only be used through the 32-bit one.
fn pm1_cnt(t: &[u8], new: bool, flags: u32) -> Result<(u16, u16), &'static str> {
    if flags & HW_REDUCED_ACPI != 0 {
        return Err("hardware-reduced ACPI has no PM1 control register");
    }
    let to16 = |p: u64| u16::try_from(p).map_err(|_| "PM1 control port out of range");
    let port = |legacy: usize, gas: usize| {
        let legacy = u32_at(t, legacy).map_or(0, u64::from);
        match (u64_at(t, gas + 4).filter(|&p| new && p != 0), t.get(gas)) {
            (Some(p), Some(1)) => to16(p),
            (Some(_), _) if legacy == 0 => Err("PM1 control register is not an I/O port"),
            _ => to16(legacy),
        }
    };
    let (a, b) = (port(64, 172)?, port(68, 184)?);
    if a == 0 {
        return Err("FADT names no PM1a control register");
    }
    if t.get(89).is_none_or(|&len| len < 2) {
        return Err("PM1 control register is shorter than 2 bytes");
    }
    Ok((a, b))
}

pub fn fadt(t: &[u8]) -> Fadt {
    let new = t.get(8).is_some_and(|&revision| revision >= 3);
    let flags = u32_at(t, 112).unwrap_or(0);
    let dsdt = u64_at(t, 140)
        .filter(|&a| new && a != 0)
        .or(u32_at(t, 40).map(u64::from))
        .unwrap_or(0);
    Fadt {
        i8042: !new || u16_at(t, 109).is_none_or(|arch| arch & 2 != 0),
        reset: reset_reg(t, flags),
        dsdt,
        pm1_cnt: pm1_cnt(t, new, flags),
    }
}

/// The sleep type values of S5, soft off: SLP_TYPa and SLP_TYPb.
pub type SlpTyp = (u8, u8);

/// Finds `Name (\_S5_, Package () {a, b, ...})` in the AML of a DSDT or SSDT `t` without
/// running it. The walk follows definitions only: `Name` objects and `Scope` bodies are read,
/// and methods, devices, conditionals, buffers, strings and packages are skipped whole by
/// their lengths, so bytes inside them are never taken for a definition. An `_S5_` that a
/// method computes or that sits behind an `If` is not found. `Ok(None)` when the table
/// defines no `\_S5_`; an error when the AML has a construct the walk does not know before
/// one is found, or when the definition is malformed.
pub fn s5(t: &[u8]) -> Result<Option<SlpTyp>, &'static str> {
    let body = t.get(HEADER..).unwrap_or(&[]);
    s5_walk(body, 0, body.len(), true, 0)
}

const CUT: &str = "AML is cut off";

/// The end of the object whose PkgLength starts at `at`, and where its contents start.
fn pkg_len(b: &[u8], at: usize, limit: usize) -> Result<(usize, usize), &'static str> {
    let lead = *b.get(at).ok_or(CUT)?;
    let extra = (lead >> 6) as usize;
    let len = match extra {
        0 => (lead & 0x3F) as usize,
        _ => (1..=extra)
            .try_fold((lead & 0x0F) as usize, |len, i| {
                Some(len | (*b.get(at + i)? as usize) << (8 * i - 4))
            })
            .ok_or(CUT)?,
    };
    match at + len {
        end if end <= limit && end > at + extra => Ok((end, at + 1 + extra)),
        _ => Err("AML object overruns its parent"),
    }
}

/// A NameString at `at`: where it ends, whether it starts at the root, its number of
/// segments, and its last segment. A parent prefix (`^`) makes the segment count 0xFF.
fn name_string(b: &[u8], mut at: usize) -> Result<(usize, bool, usize, [u8; 4]), &'static str> {
    let root = b.get(at) == Some(&b'\\');
    let mut up = false;
    if root {
        at += 1;
    }
    while b.get(at) == Some(&b'^') {
        (up, at) = (true, at + 1);
    }
    let (segs, at) = match *b.get(at).ok_or(CUT)? {
        0x00 => (0, at + 1),
        0x2E => (2, at + 1),
        0x2F => (*b.get(at + 1).ok_or(CUT)? as usize, at + 2),
        _ => (1, at),
    };
    let end = at + 4 * segs;
    let last = match segs {
        0 => [0; 4],
        _ => bytes(b, end - 4).ok_or(CUT)?,
    };
    Ok((end, root, if up { 0xFF } else { segs }, last))
}

/// The end of a constant data object at `at`: an integer, a string, a buffer or a package.
fn skip_data(b: &[u8], at: usize, limit: usize) -> Result<usize, &'static str> {
    Ok(match *b.get(at).ok_or(CUT)? {
        0x00 | 0x01 | 0xFF => at + 1,
        0x0A => at + 2,
        0x0B => at + 3,
        0x0C => at + 5,
        0x0E => at + 9,
        0x0D => {
            at + 2
                + b.get(at + 1..limit)
                    .ok_or(CUT)?
                    .iter()
                    .position(|&c| c == 0)
                    .ok_or(CUT)?
        }
        0x11..=0x13 => pkg_len(b, at + 1, limit)?.0,
        _ => return Err("AML object is not a constant the walk knows"),
    })
}

/// Walks the term list `b[at..end]`, a scope that is the root when `root` is set.
fn s5_walk(
    b: &[u8],
    mut at: usize,
    end: usize,
    root: bool,
    depth: u32,
) -> Result<Option<SlpTyp>, &'static str> {
    while at < end {
        at = match (b[at], b.get(at + 1)) {
            (0x10, _) => {
                // Scope: an error inside one is kept to itself; the walk goes on after it.
                let (next, body) = pkg_len(b, at + 1, end)?;
                let (names, abs, segs, _) = name_string(b, body)?;
                if depth < 8
                    && let Ok(Some(s)) =
                        s5_walk(b, names, next, (abs || root) && segs == 0, depth + 1)
                {
                    return Ok(Some(s));
                }
                next
            }
            (0x08, _) => {
                let (data, abs, segs, last) = name_string(b, at + 1)?;
                if segs == 1 && (abs || root) && last == *b"_S5_" {
                    return match b.get(data) {
                        Some(0x12) => s5_package(b, data + 1, end).map(Some),
                        _ => Err("_S5_ is not a package"),
                    };
                }
                skip_data(b, data, end)?
            }
            // Method, If, Else, While, Buffer, Package, VarPackage: skipped by their length.
            (0x14 | 0xA0..=0xA2 | 0x11..=0x13, _) => pkg_len(b, at + 1, end)?.0,
            // External: a name, an object type and an argument count.
            (0x15, _) => name_string(b, at + 1)?.0 + 2,
            // Field, Device, Processor, PowerResource, ThermalZone, IndexField, BankField.
            (0x5B, Some(0x81..=0x87)) => pkg_len(b, at + 2, end)?.0,
            // OperationRegion with constant offset and length; Mutex; Event.
            (0x5B, Some(0x80)) => {
                let space = name_string(b, at + 2)?.0 + 1;
                skip_data(b, skip_data(b, space, end)?, end)?
            }
            (0x5B, Some(0x01)) => name_string(b, at + 2)?.0 + 1,
            (0x5B, Some(0x02)) => name_string(b, at + 2)?.0,
            _ => return Err("AML has a definition the _S5_ walk does not know"),
        };
    }
    match at {
        at if at == end => Ok(None),
        _ => Err(CUT),
    }
}

/// The package whose PkgLength starts at `at`.
fn s5_package(b: &[u8], at: usize, limit: usize) -> Result<SlpTyp, &'static str> {
    const CUT: &str = "_S5_ package is cut off";
    let (end, body) = pkg_len(b, at, limit).map_err(|_| CUT)?;
    let pkg = &b[..end];
    let count = *pkg.get(body).ok_or(CUT)?;
    let mut p = body + 1;
    let mut int = || -> Result<u32, &'static str> {
        let (v, n) = match *pkg.get(p).ok_or(CUT)? {
            0x00 => (0, 1),
            0x01 => (1, 1),
            0x0A => (*pkg.get(p + 1).ok_or(CUT)? as u32, 2),
            0x0B => (u16_at(pkg, p + 1).ok_or(CUT)? as u32, 3),
            0x0C => (u32_at(pkg, p + 1).ok_or(CUT)?, 5),
            _ => return Err("_S5_ element is not a constant integer"),
        };
        p += n;
        Ok(v)
    };
    let (a, b) = match count {
        0 => return Err("_S5_ package is empty"),
        // One element holds both: SLP_TYPa in bits 0-7, SLP_TYPb in 8-15 (as ACPICA reads it).
        1 => int().map(|v| (v & 0xFF, v >> 8 & 0xFF))?,
        _ => (int()?, int()?),
    };
    match (u8::try_from(a), u8::try_from(b)) {
        (Ok(a), Ok(b)) if a < 8 && b < 8 => Ok((a, b)),
        _ => Err("_S5_ value does not fit the 3-bit SLP_TYP field"),
    }
}

/// The PM1 control value that enters a sleep state of type `typ`, from the register's
/// current value `cur`: SLP_TYP in bits 10-12, SLP_EN in bit 13.
pub fn pm1_sleep(cur: u16, typ: u8) -> u16 {
    cur & !(7 << 10) | (typ as u16 & 7) << 10 | 1 << 13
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

        let f = fadt(&sdt(b"FACP", 6, &[0; 240]));
        assert!(!f.i8042 && f.reset.is_err() && f.pm1_cnt.is_err() && f.dsdt == 0);
        let f = fadt(&sdt(b"FACP", 1, &[0; 80]));
        assert!(f.i8042 && f.reset.is_err() && f.pm1_cnt.is_err());
        let f = fadt(&[]);
        assert!(f.i8042 && f.reset.is_err() && f.pm1_cnt.is_err() && f.dsdt == 0);
    }

    /// A FADT shaped as QEMU 11.1's q35 machine builds it (read from the kernel's boot log):
    /// PM1a control at port 0x604 and the reset register at port 0xCF9 with value 0x0F.
    fn qemu_fadt(revision: u8, len: usize, value: u8) -> Vec<u8> {
        let mut t = sdt(b"FACP", revision, &vec![0; len.max(129) - HEADER]);
        let mut put = |at: usize, b: &[u8]| t[at..at + b.len()].copy_from_slice(b);
        put(40, &0x7FE0_0000u32.to_le_bytes()); // DSDT
        put(64, &0x604u32.to_le_bytes()); // PM1a_CNT_BLK
        put(89, &[2]); // PM1_CNT_LEN
        put(109, &[2]); // IAPC_BOOT_ARCH: 8042
        put(112, &(RESET_REG_SUP | 1 << 4).to_le_bytes());
        put(116, &[1, 8, 0, 1]); // system I/O, 8 bits
        put(120, &0xCF9u64.to_le_bytes());
        put(128, &[value]);
        t.truncate(len);
        t
    }

    #[test]
    fn fadt_reset_register() {
        let reset = |space, addr, value| Ok(ResetReg { space, addr, value });
        for (revision, len) in [(3, 244), (2, 129), (6, 276)] {
            let f = fadt(&qemu_fadt(revision, len, 6));
            assert_eq!(f.reset, reset(1, 0xCF9, 6), "revision {revision}");
            assert_eq!(
                (f.i8042, f.dsdt, f.pm1_cnt),
                (true, 0x7FE0_0000, Ok((0x604, 0)))
            );
        }
        assert_eq!(fadt(&qemu_fadt(3, 244, 0x0F)).reset, reset(1, 0xCF9, 0x0F)); // q35
        // QEMU 11.1's i440fx: an ACPI 1.0 FADT of 116 bytes, PM1a control at 0xB004.
        let mut t = qemu_fadt(1, 116, 0);
        t[64..66].copy_from_slice(&0xB004u16.to_le_bytes());
        let f = fadt(&t);
        assert!(f.reset.is_err());
        assert_eq!((f.i8042, f.pm1_cnt), (true, Ok((0xB004, 0))));
        assert!(fadt(&qemu_fadt(1, 129, 6)).reset.is_err()); // ACPI 1.0
        assert!(fadt(&qemu_fadt(3, 128, 6)).reset.is_err()); // cut before the value
        let edit = |at: usize, b: &[u8]| {
            let mut t = qemu_fadt(3, 244, 6);
            t[at..at + b.len()].copy_from_slice(b);
            fadt(&t).reset
        };
        assert!(edit(113, &[0]).is_err()); // RESET_REG_SUP clear
        assert!(edit(117, &[16]).is_err()); // 16 bits wide
        assert!(edit(118, &[1]).is_err()); // bit offset 1
        assert!(edit(116, &[3]).is_err()); // embedded controller space
        assert!(edit(120, &[0, 0]).is_err()); // no address
        assert!(edit(122, &[1]).is_err()); // port above 0xFFFF
        assert_eq!(edit(116, &[0]), reset(0, 0xCF9, 6)); // memory
        // PCI configuration: device 31, function 0, register 0xAC (an ICH-style reset).
        let pci = (31u64 << 32 | 0xAC).to_le_bytes();
        let mut t = qemu_fadt(3, 244, 6);
        t[116] = 2;
        t[120..128].copy_from_slice(&pci);
        assert_eq!(fadt(&t).reset, reset(2, 31 << 32 | 0xAC, 6));
        t[124] = 32; // device 32
        assert!(fadt(&t).reset.is_err());
        t[124] = 31;
        t[121] = 1; // register 0x1AC
        assert!(fadt(&t).reset.is_err());
    }

    #[test]
    fn fadt_pm1_control() {
        let mut t = qemu_fadt(3, 244, 6);
        t[68..70].copy_from_slice(&0x808u16.to_le_bytes());
        assert_eq!(fadt(&t).pm1_cnt, Ok((0x604, 0x808)));
        t[89] = 1;
        assert!(fadt(&t).pm1_cnt.is_err());
        // Only the extended field: used when it is an I/O port.
        let mut t = qemu_fadt(5, 268, 6);
        t[64..68].fill(0);
        assert!(fadt(&t).pm1_cnt.is_err());
        t[172] = 1;
        t[176..184].copy_from_slice(&0xB004u64.to_le_bytes());
        assert_eq!(fadt(&t).pm1_cnt, Ok((0xB004, 0)));
        t[172] = 0; // memory
        assert!(fadt(&t).pm1_cnt.is_err());
        t[172] = 1;
        t[178] = 1; // above 0xFFFF
        assert!(fadt(&t).pm1_cnt.is_err());
        // Both fields set and in conflict: the extended I/O ones win, for PM1a and PM1b.
        let mut t = qemu_fadt(6, 276, 6);
        t[68..70].copy_from_slice(&0x808u16.to_le_bytes());
        t[172] = 1;
        t[176..178].copy_from_slice(&0xB004u16.to_le_bytes());
        t[184] = 1;
        t[188..190].copy_from_slice(&0xB008u16.to_le_bytes());
        assert_eq!(fadt(&t).pm1_cnt, Ok((0xB004, 0xB008)));
        // An extended field in memory space falls back to the 32-bit one.
        t[172] = 0;
        assert_eq!(fadt(&t).pm1_cnt, Ok((0x604, 0xB008)));
        // Before ACPI 2.0 (revision 2) the extended fields are not read.
        t[8] = 2;
        t[172] = 1;
        assert_eq!(fadt(&t).pm1_cnt, Ok((0x604, 0x808)));
        // Hardware-reduced ACPI.
        let mut t = qemu_fadt(6, 276, 6);
        t[114] |= 0x10;
        assert!(fadt(&t).pm1_cnt.is_err());
        // X_DSDT wins over DSDT from revision 3 on.
        let mut t = qemu_fadt(3, 244, 6);
        t[140..148].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        assert_eq!(fadt(&t).dsdt, 0x1_0000_0000);
    }

    #[test]
    fn s5_sleep_types() {
        let aml = |a: &[u8]| s5(&sdt(b"DSDT", 2, a));
        // QEMU i440fx and q35: Name (_S5, Package (0x04) { Zero, Zero, Zero, Zero }).
        let qemu = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x04, 0, 0, 0, 0];
        assert_eq!(aml(&qemu), Ok(Some((0, 0))));
        // Name (_S5_, Package () {One, One}), the bytes of a definition that is not the root's.
        let fake = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x02, 0x01, 0x01];
        // Scope (\_SB) { fake }: \_SB._S5_, not \_S5_.
        let mut t = vec![0x10, 0x10, b'\\', b'_', b'S', b'B', b'_'];
        t.extend(fake);
        // Method (MTH0, 0) { fake }: method bodies are skipped.
        t.extend([0x14, 0x10, b'M', b'T', b'H', b'0', 0x00]);
        t.extend(fake);
        // Name (STR0, "_S5_"), Name (INT0, 0x1234), External (EXT0, MethodObj, 0).
        t.extend([
            0x08, b'S', b'T', b'R', b'0', 0x0D, b'_', b'S', b'5', b'_', 0x00,
        ]);
        t.extend([0x08, b'I', b'N', b'T', b'0', 0x0B, 0x34, 0x12]);
        t.extend([0x15, b'E', b'X', b'T', b'0', 0x08, 0x00]);
        // OperationRegion (DBG_, SystemIO, 0x0402, One), Field (DBG_, ...) { DBGB, 8 }.
        t.extend([
            0x5B, 0x80, b'D', b'B', b'G', b'_', 0x01, 0x0B, 0x02, 0x04, 0x01,
        ]);
        t.extend([
            0x5B, 0x81, 0x0B, b'D', b'B', b'G', b'_', 0x01, b'D', b'B', b'G', b'B', 0x08,
        ]);
        // Scope (\) { Name (_S5_, Package () {5, 7}) } with a 2-byte PkgLength.
        t.extend([
            0x10, 0x11, b'\\', 0x00, 0x08, b'_', b'S', b'5', b'_', 0x12, 0x48, 0x00,
        ]);
        t.extend([0x02, 0x0A, 0x05, 0x0A, 0x07, 0xA3]);
        assert_eq!(aml(&t), Ok(Some((5, 7))));
        // Without the root's definition: none, and the Scope (\_SB) one is not taken.
        assert_eq!(aml(&t[..t.len() - 18]), Ok(None));
        // Name (BUF0, Buffer () { fake }) before the real definition: the buffer is skipped.
        let mut t = vec![0x08, b'B', b'U', b'F', b'0', 0x11, 0x0D, 0x0A, 0x0A];
        t.extend(fake);
        t.extend(qemu);
        assert_eq!(aml(&t), Ok(Some((0, 0))));
        // Word and dword prefixes, One, and a single element holding both.
        assert_eq!(
            aml(&[
                0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x02, 0x0B, 6, 0, 0x01
            ]),
            Ok(Some((6, 1)))
        );
        assert_eq!(
            aml(&[
                0x08, b'_', b'S', b'5', b'_', 0x12, 0x07, 0x01, 0x0C, 5, 3, 0, 0
            ]),
            Ok(Some((5, 3)))
        );
        // A statement the walk does not know (Store) stops it; an error inside a Scope
        // stays inside it.
        assert!(aml(&[0x70, b'\\', b'_', b'S', b'5', b'_', 0x60]).is_err());
        let mut t = vec![0x10, 0x09, b'_', b'S', b'B', b'_', 0x70, 0x00, 0x60, 0x00];
        t.extend(qemu);
        assert_eq!(aml(&t), Ok(Some((0, 0))));
        assert_eq!(aml(&[]), Ok(None));
        assert_eq!(s5(&[]), Ok(None));
        // Unsupported or broken definitions fail.
        for bad in [
            &qemu[..7],                                                        // cut in the length
            &qemu[..9],                                            // cut in the elements
            &[0x08, b'_', b'S', b'5', b'_', 0x12, 0x02, 0x00][..], // no elements
            &[0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x02, 0x60, 0][..], // Local0
            &[0x08, b'_', b'S', b'5', b'_', 0x12, 0x05, 0x02, 0x0A, 8, 0][..], // 8 > 7
            &[0x08, b'_', b'S', b'5', b'_', 0x12, 0x45, 0xFF, 0x02, 0, 0][..], // overruns
            &[0x08, b'_', b'S', b'5', b'_', 0x0A, 0x05][..],       // not a package
            &[0x10, 0x09, b'\\', 0x00, 0x08, b'_', b'S'][..],      // scope overruns
        ] {
            assert!(aml(bad).is_err(), "{bad:x?}");
        }
    }

    #[test]
    fn pm1_sleep_value() {
        assert_eq!(pm1_sleep(0x0001, 0), 0x2001);
        assert_eq!(pm1_sleep(0x1C01, 5), 0x3401);
        assert_eq!(pm1_sleep(0, 0xFF), 0x3C00);
    }
}
