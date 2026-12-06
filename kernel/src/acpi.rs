//! Finds the ACPI tables and hands them to the parser in `klib::acpi`. The firmware's
//! tables lie inside the identity map, so nothing is mapped here.
use klib::acpi::{self, Fadt, HEADER, Madt, Mcfg};

pub struct Tables {
    pub madt: Madt,
    pub hpet: Result<u64, &'static str>,
    /// Only a machine with PCI Express has it.
    pub mcfg: Option<Mcfg>,
    pub fadt: Option<Fadt>,
}

/// The `len` bytes at `addr`, if they lie inside the identity map, which ends at `top`.
fn bytes(addr: u64, len: usize, top: u64) -> Result<&'static [u8], &'static str> {
    if addr == 0 || addr.checked_add(len as u64).is_none_or(|end| end > top) {
        return Err("ACPI table lies outside the mapped memory");
    }
    // SAFETY: the range is identity-mapped, and firmware tables are never written or freed.
    Ok(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
}

/// A whole table: its length comes from its header and its checksum must hold.
fn table(addr: u64, top: u64) -> Result<&'static [u8], &'static str> {
    let t = bytes(addr, acpi::table_len(bytes(addr, HEADER, top)?)?, top)?;
    if !acpi::sum_ok(t) {
        return Err("ACPI table has a bad checksum");
    }
    Ok(t)
}

/// Reads the tables the kernel uses, starting at the root pointer the firmware gave.
pub fn read(rsdp: u64, top: u64) -> Result<Tables, &'static str> {
    let root = acpi::rsdp(bytes(rsdp, HEADER, top)?)?;
    let (mut madt, mut hpet, mut mcfg, mut fadt) = (None, Err("no HPET table"), None, None);
    let root_table = table(root.addr, top)?;
    if root_table[..4] != *(if root.entry == 8 { b"XSDT" } else { b"RSDT" }) {
        return Err("ACPI root table has the wrong signature");
    }
    for addr in acpi::entries(root_table, root.entry) {
        // A broken table that the kernel does not need must not stop the boot.
        let Ok(t) = table(addr, top) else { continue };
        match &t[..4] {
            b"APIC" => madt = Some(acpi::madt(t)?),
            b"HPET" => hpet = acpi::hpet(t),
            b"MCFG" => mcfg = acpi::mcfg(t),
            b"FACP" => fadt = Some(acpi::fadt(t)),
            _ => {}
        }
    }
    Ok(Tables {
        madt: madt.ok_or("no MADT")?,
        hpet,
        mcfg,
        fadt,
    })
}
