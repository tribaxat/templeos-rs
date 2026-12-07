//! PCI configuration space through ports 0xCF8 and 0xCFC, which every PC chipset decodes,
//! instead of the 32-bit PCI BIOS the original calls (`Kernel/PCIBIOS.HC`). Only this
//! module touches the two ports.
// shortcut: registers 0x100 and up (PCI Express extended space) are out of reach; TempleOS
// reads none. Use ECAM from the MCFG table if a driver needs them.
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::instructions::port::Port;

fn addr(bus: i64, dev: i64, fun: i64, rg: i64) -> u32 {
    0x8000_0000 | ((bus & 0xFF) << 16 | (dev & 0x1F) << 11 | (fun & 7) << 8 | rg & 0xFC) as u32
}

/// The 32-bit register that holds byte `rg`, shifted so that byte is the lowest.
pub fn read(bus: i64, dev: i64, fun: i64, rg: i64) -> u32 {
    // SAFETY: the configuration address and data ports; interrupts are off so the pair
    // is not split.
    without_interrupts(|| unsafe {
        Port::<u32>::new(0xCF8).write(addr(bus, dev, fun, rg));
        Port::<u32>::new(0xCFC).read() >> ((rg & 3) * 8)
    })
}

/// Writes the low `bytes` bytes of `val` at register byte `rg`.
pub fn write(bus: i64, dev: i64, fun: i64, rg: i64, val: i64, bytes: u32) {
    // SAFETY: as in `read`; the data port is written at the byte offset of `rg`.
    without_interrupts(|| unsafe {
        Port::<u32>::new(0xCF8).write(addr(bus, dev, fun, rg));
        let data = 0xCFC + (rg & 3) as u16;
        match bytes {
            1 => Port::<u8>::new(data).write(val as u8),
            2 => Port::<u16>::new(data).write(val as u16),
            _ => Port::<u32>::new(data).write(val as u32),
        }
    })
}
