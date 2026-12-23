//! Finds the ACPI tables and hands them to the parser in `klib::acpi`. The firmware's
//! tables lie inside the identity map, so nothing is mapped here. This module also owns
//! the ACPI registers that reset the machine and turn it off.
use crate::{acpi_span, boot::BootInfo, cpu, kbd, log, pci, timer};
use klib::acpi::{self, Fadt, HEADER, Madt, Mcfg, ResetReg, SlpTyp};
use x86_64::instructions::interrupts;
use x86_64::instructions::port::Port;

pub struct Tables {
    pub madt: Madt,
    /// The same validated table bytes, for processor identity parsing at AP startup.
    pub madt_bytes: &'static [u8],
    pub hpet: Result<u64, &'static str>,
    /// Only a machine with PCI Express has it.
    pub mcfg: Option<Mcfg>,
    pub fadt: Option<Fadt>,
}

/// Validate each span before reading it, including the header that supplies the length.
fn bytes(boot: &BootInfo, addr: u64, len: usize, top: u64) -> Result<&'static [u8], &'static str> {
    if !acpi_span::contains(&boot.map, addr, len, top) {
        return Err("ACPI table lies outside mapped ACPI memory");
    }
    // SAFETY: the range is identity-mapped, and firmware tables are never written or freed.
    Ok(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
}

/// A whole table: its length comes from its header and its checksum must hold.
fn table(boot: &BootInfo, addr: u64, top: u64) -> Result<&'static [u8], &'static str> {
    let len = acpi::table_len(bytes(boot, addr, HEADER, top)?)?;
    let t = bytes(boot, addr, len, top)?;
    if !acpi::sum_ok(t) {
        return Err("ACPI table has a bad checksum");
    }
    Ok(t)
}

fn root_pointer(boot: &BootInfo, top: u64) -> Result<acpi::Root, &'static str> {
    acpi_span::rsdp(|len| bytes(boot, boot.acpi_rsdp, len, top))
}

/// The table that describes a VT-d unit.
#[cfg(debug_assertions)]
pub fn dmar(boot: &BootInfo, top: u64) -> Result<&'static [u8], &'static str> {
    only(boot, top, b"DMAR", "duplicate DMAR")?.ok_or("absent DMAR")
}

/// The table that describes an AMD IOMMU.
#[cfg(amd_iommu)]
pub fn ivrs(boot: &BootInfo, top: u64) -> Result<&'static [u8], &'static str> {
    only(boot, top, b"IVRS", "duplicate IVRS")?.ok_or("absent IVRS")
}

/// The checksummed table `signature`; an ambiguous one is refused as `twice`.
#[cfg(debug_assertions)]
fn only(
    boot: &BootInfo,
    top: u64,
    signature: &[u8; 4],
    twice: &'static str,
) -> Result<Option<&'static [u8]>, &'static str> {
    let root = root_pointer(boot, top)?;
    let t = table(boot, root.addr, top)?;
    if t[..4] != *(if root.entry == 8 { b"XSDT" } else { b"RSDT" })
        || !(t.len() - HEADER).is_multiple_of(root.entry as usize)
    {
        return Err("invalid ACPI root");
    }
    let mut found = None;
    for addr in acpi::entries(t, root.entry) {
        let child = table(boot, addr, top)?;
        if child.starts_with(signature) && found.replace(child).is_some() {
            return Err(twice);
        }
    }
    Ok(found)
}

/// Reads the tables the kernel uses, starting at the root pointer the firmware gave.
pub fn read(boot: &BootInfo, top: u64) -> Result<Tables, &'static str> {
    let root = root_pointer(boot, top)?;
    let (mut madt, mut hpet, mut mcfg, mut fadt) = (None, Err("no HPET table"), None, None);
    let mut madt_bytes = None;
    let mut ssdt_s5 = Err("no _S5_ in the DSDT or an SSDT");
    let root_table = table(boot, root.addr, top)?;
    if root_table[..4] != *(if root.entry == 8 { b"XSDT" } else { b"RSDT" }) {
        return Err("ACPI root table has the wrong signature");
    }
    for addr in acpi::entries(root_table, root.entry) {
        // A broken table that the kernel does not need must not stop the boot.
        let Ok(t) = table(boot, addr, top) else {
            continue;
        };
        match &t[..4] {
            b"APIC" => {
                madt = Some(acpi::madt(t)?);
                madt_bytes = Some(t);
            }
            b"HPET" => hpet = acpi::hpet(t),
            b"MCFG" => mcfg = acpi::mcfg(t),
            b"FACP" => fadt = Some(acpi::fadt(t)),
            b"SSDT" if ssdt_s5.is_err() => {
                if let Some(s) = acpi::s5(t).transpose() {
                    ssdt_s5 = s;
                }
            }
            _ => {}
        }
    }
    power_init(boot, fadt, ssdt_s5, top);
    Ok(Tables {
        madt: madt.ok_or("no MADT")?,
        madt_bytes: madt_bytes.ok_or("no MADT")?,
        hpet,
        mcfg,
        fadt,
    })
}

/// What `reset` and `power_off` use, read from the tables at boot.
#[derive(Clone, Copy)]
struct Power {
    reset: Result<ResetReg, &'static str>,
    pm1_cnt: Result<(u16, u16), &'static str>,
    s5: Result<SlpTyp, &'static str>,
}

const NO_FADT: &str = "no FADT";
static mut POWER: Power = Power {
    reset: Err(NO_FADT),
    pm1_cnt: Err(NO_FADT),
    s5: Err(NO_FADT),
};

/// The S5 sleep types come from the DSDT, else from the first SSDT with a usable `_S5_`.
fn power_init(
    boot: &BootInfo,
    fadt: Option<Fadt>,
    ssdt_s5: Result<SlpTyp, &'static str>,
    top: u64,
) {
    let Some(f) = fadt else { return };
    let dsdt_s5 = match f.dsdt {
        0 => Ok(None),
        addr => table(boot, addr, top).and_then(|t| match &t[..4] {
            b"DSDT" => acpi::s5(t),
            _ => Err("DSDT has the wrong signature"),
        }),
    };
    let s5 = match dsdt_s5 {
        Ok(Some(s)) => Ok(s),
        Ok(None) => ssdt_s5,
        Err(why) => ssdt_s5.map_err(|_| why),
    };
    let reset = f.reset.and_then(|r| match r.space {
        0 if r.addr >= top => Err("reset register lies outside the mapped memory"),
        _ => Ok(r),
    });
    let p = Power {
        reset,
        pm1_cnt: f.pm1_cnt,
        s5,
    };
    log!(
        "ACPI: reset {:x?}, PM1 control {:x?}, S5 {:?}",
        p.reset,
        p.pm1_cnt,
        p.s5
    );
    // SAFETY: runs once at boot, before anything reads `POWER`.
    unsafe { (&raw mut POWER).write(p) };
}

fn power() -> Power {
    // SAFETY: written once by `power_init` at boot, read-only afterwards.
    unsafe { (&raw const POWER).read() }
}

/// `Reboot` (`KMain.HC:122`) pulses the reset line through port 0x92. This tries the
/// FADT's reset register, then the keyboard controller's reset command, then a triple
/// fault; each gets half a second to take effect.
pub fn reset() -> ! {
    interrupts::disable();
    match power().reset {
        Ok(r) => {
            log!("reset: ACPI reset register");
            match r.space {
                // SAFETY: `power_init` checked the address lies inside the identity map;
                // the FADT names it as the reset register, so the write resets the machine.
                0 => unsafe { (r.addr as *mut u8).write_volatile(r.value) },
                // SAFETY: an I/O port the FADT names as the reset register.
                1 => unsafe { Port::<u8>::new(r.addr as u16).write(r.value) },
                _ => pci::write(
                    0,
                    (r.addr >> 32 & 0xFFFF) as i64,
                    (r.addr >> 16 & 0xFFFF) as i64,
                    (r.addr & 0xFFFF) as i64,
                    r.value as i64,
                    1,
                ),
            }
            timer::busy(500_000);
        }
        Err(why) => log!("reset: no ACPI reset register: {why}"),
    }
    log!("reset: keyboard controller");
    kbd::reset_pulse();
    timer::busy(500_000);
    log!("reset: triple fault");
    cpu::triple_fault()
}

/// Enters ACPI S5, soft off: writes SLP_TYPa and SLP_TYPb with SLP_EN into the PM1a and
/// PM1b control registers (ACPI 6.5 16.1.7). Returns why it could not.
// shortcut: ACPI mode is assumed on, as UEFI firmware leaves it; no SMI_CMD handshake and
// no _PTS or _GTS methods, since there is no AML interpreter.
pub fn power_off() -> Result<core::convert::Infallible, &'static str> {
    let p = power();
    let (a, b) = p.pm1_cnt?;
    let (typ_a, typ_b) = p.s5?;
    // SAFETY: reading the PM1a control register the FADT names has no side effects.
    if unsafe { Port::<u16>::new(a).read() } & 1 == 0 {
        return Err("ACPI mode is off: SCI_EN is clear in PM1a control");
    }
    log!("power off: S5 through PM1 control {a:#x} {b:#x}, SLP_TYP {typ_a} {typ_b}");
    interrupts::without_interrupts(|| {
        for (port, typ) in [(a, typ_a), (b, typ_b)] {
            if port != 0 {
                let mut cnt = Port::<u16>::new(port);
                // SAFETY: the FADT names the port as a PM1 control register; writing
                // SLP_EN with the S5 type turns the machine off.
                unsafe {
                    let cur = cnt.read();
                    cnt.write(acpi::pm1_sleep(cur, typ));
                }
            }
        }
        timer::busy(1_000_000);
    });
    Err("the machine is still on a second after the S5 request")
}
