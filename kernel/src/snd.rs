//! The PC speaker: channel 2 of the 8254 and the gate bits of port 0x61. Only this module
//! touches them. Original: `Snd` (`Kernel/KMisc.HC:178`).
use x86_64::instructions::port::Port;

/// Starts a tone with the 8254 divisor `period`.
pub fn on(period: u16) {
    // SAFETY: the 8254's command and channel 2 ports, and the speaker gate of port 0x61;
    // nothing else in the kernel uses them.
    unsafe {
        Port::<u8>::new(0x43).write(0xB6);
        Port::<u8>::new(0x42).write(period as u8);
        Port::<u8>::new(0x42).write((period >> 8) as u8);
        let mut gate = Port::<u8>::new(0x61);
        let v = gate.read();
        gate.write(v | 3);
    }
}

/// Stops the tone.
pub fn off() {
    // SAFETY: as in `on`.
    unsafe {
        let mut gate = Port::<u8>::new(0x61);
        let v = gate.read();
        gate.write(v & !3);
    }
}
