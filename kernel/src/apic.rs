//! Interrupt controllers: the two 8259s (masked for good), the local APIC and the
//! IOAPIC. Only this module touches ports 0x20, 0x21, 0xA0, 0xA1 and the registers of
//! the two APICs. The original takes its interrupts from the 8259 (`Kernel/KInts.HC:216`)
//! and uses the local APIC only to reach other cores.
use klib::acpi::Madt;
use x86_64::instructions::port::Port;
use x86_64::registers::model_specific::Msr;

/// The local APIC's registers. 0xFEE00000 until `init` reads the MADT.
static mut LAPIC: u64 = 0xFEE0_0000;
const ID: u64 = 0x20;
const TPR: u64 = 0x80;
const EOI: u64 = 0xB0;
const SPURIOUS: u64 = 0xF0;
/// Where the local APIC reports an interrupt that went away before it was taken.
pub const SPURIOUS_VECTOR: u64 = 0xFF;
const LVT_TIMER: u64 = 0x320;
const TIMER_INIT: u64 = 0x380;
const TIMER_CUR: u64 = 0x390;
const TIMER_DIV: u64 = 0x3E0;

fn reg(offset: u64) -> *mut u32 {
    // SAFETY: the address is written once by `init`, with interrupts off.
    (unsafe { (&raw const LAPIC).read() } + offset) as *mut u32
}

fn read(offset: u64) -> u32 {
    // SAFETY: a local APIC register inside the identity-mapped low 4 GB.
    unsafe { reg(offset).read_volatile() }
}

fn write(offset: u64, value: u32) {
    // SAFETY: as in `read`.
    unsafe { reg(offset).write_volatile(value) }
}

/// Tells the local APIC that the handler of its interrupt is done.
pub fn eoi() {
    write(EOI, 0);
}

/// Masks the 8259s, turns the local APIC on and routes the ISA interrupts in `irqs`
/// (IRQ number, vector) through the IOAPIC to this core.
pub fn init(madt: &Madt, top: u64, irqs: &[(u8, u8)]) -> Result<(), &'static str> {
    // SAFETY: the standard 8259 set-up sequence. The vectors are moved off the exceptions
    // to 0x20-0x2F, so a spurious interrupt of a masked 8259 does no harm.
    unsafe {
        for (port, base, cascade) in [(0x20u16, 0x20u8, 4u8), (0xA0, 0x28, 2)] {
            Port::new(port).write(0x11u8); // initialise, four command bytes
            Port::new(port + 1).write(base);
            Port::new(port + 1).write(cascade);
            Port::new(port + 1).write(0x01u8); // 8086 mode
            Port::new(port + 1).write(0xFFu8); // every line masked
        }
    }
    // SAFETY: IA32_APIC_BASE exists on every x86-64 processor.
    let base = unsafe { Msr::new(0x1B).read() };
    if base & 1 << 11 == 0 || base & 1 << 10 != 0 {
        return Err("the local APIC is off or in x2APIC mode");
    }
    // The processor says where its local APIC is; a table that disagrees is not believed.
    if madt.lapic != base & 0x000F_FFFF_FFFF_F000 || madt.lapic >= top - 0x1000 {
        return Err("the MADT and the processor disagree about the local APIC");
    }
    // SAFETY: runs once on the boot core with interrupts off.
    unsafe { (&raw mut LAPIC).write(madt.lapic) };
    write(TPR, 0);
    write(SPURIOUS, 0x100 | SPURIOUS_VECTOR as u32); // on

    for &(irq, vector) in irqs {
        let isa = madt.isa.get(irq as usize).ok_or("not an ISA interrupt")?;
        let ioapic = madt.ioapics[..madt.ioapic_cnt]
            .iter()
            .filter(|io| io.gsi_base <= isa.gsi && isa.gsi - io.gsi_base < 240)
            .max_by_key(|io| io.gsi_base)
            .ok_or("no IOAPIC for an ISA interrupt")?;
        // MPS INTI flags: polarity in bits 0-1 (3 = active low), trigger in bits 2-3
        // (3 = level). ISA interrupts are active high and edge triggered otherwise.
        let low = (isa.flags & 3 == 3) as u32;
        let level = (isa.flags >> 2 & 3 == 3) as u32;
        let entry = vector as u32 | low << 13 | level << 15;
        let (pin, addr) = (isa.gsi - ioapic.gsi_base, ioapic.addr as u64);
        if addr == 0 || addr & 0xFFF != 0 || addr >= top - 0x1000 {
            return Err("the IOAPIC lies outside the mapped memory");
        }
        let index = 0x10 + 2 * pin;
        let (select, data) = (addr as *mut u32, (addr + 0x10) as *mut u32);
        // SAFETY: the IOAPIC's index and data registers: page aligned and inside the identity
        // map. The version register tells how many pins it has. The high half of the entry
        // goes first, so the entry is complete when the low half unmasks it.
        unsafe {
            select.write_volatile(1);
            if pin > data.read_volatile() >> 16 & 0xFF {
                return Err("the IOAPIC has no such pin");
            }
            select.write_volatile(index + 1);
            data.write_volatile(read(ID) >> 24 << 24);
            select.write_volatile(index);
            data.write_volatile(entry);
        }
    }
    Ok(())
}

/// Counts the timer down from the highest value, 16 bus clocks a step, without interrupts.
pub fn timer_start_count() {
    write(TIMER_DIV, 3);
    write(LVT_TIMER, 1 << 16); // masked
    write(TIMER_INIT, u32::MAX);
}

/// The steps since `timer_start_count`.
pub fn timer_counted() -> u32 {
    u32::MAX - read(TIMER_CUR)
}

/// Makes the timer interrupt at `vector` every `steps` steps.
pub fn timer_periodic(vector: u8, steps: u32) {
    write(LVT_TIMER, vector as u32 | 1 << 17);
    write(TIMER_INIT, steps);
}
