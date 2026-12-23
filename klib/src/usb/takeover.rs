//! Taking an xHCI controller over from the firmware (xHCI 1.2 sections 4.22.1 and 7.1, #809):
//! the ownership semaphore with a bounded wait, then the firmware's SMI sources off.
use super::extended::LegacySupport;

type Result<T> = core::result::Result<T, &'static str>;

/// The registers of one controller, by byte offset into its BAR.
pub trait Io {
    fn read(&mut self, offset: u64) -> Result<u32>;
    fn write(&mut self, offset: u64, value: u32) -> Result<()>;
    fn write_byte(&mut self, offset: u64, value: u8) -> Result<()>;
    /// Called between two polls; fails once the wait has lasted too long.
    fn wait(&mut self) -> Result<()>;
}

/// USBLEGSUP: the firmware owns the controller.
const BIOS_OWNED: u32 = 1 << 16;
/// The byte of USBLEGSUP that holds the system's semaphore. Each owner writes only its own
/// byte, so neither write can undo the other's.
const OS_BYTE: u64 = 3;
/// USBLEGCTLSTS: the reserved bits a write must preserve.
const PRESERVE: u32 = 7 << 1 | 0xff << 5 | 7 << 17;
/// USBLEGCTLSTS: every SMI enable.
const SMI_ENABLES: u32 = 1 | 1 << 4 | 7 << 13;
/// USBLEGCTLSTS: the SMI events that are cleared by writing 1.
const SMI_EVENTS: u32 = 7 << 29;

/// Asks the firmware for the controller and turns its SMI sources off once it let go. Runs
/// before the controller is halted or reset, with bus mastering off. When the firmware keeps
/// the controller the request is withdrawn, and nothing else was written.
pub fn take(io: &mut impl Io, legacy: LegacySupport) -> Result<()> {
    let at = legacy.offset;
    io.write_byte(at + OS_BYTE, 1)?;
    while io.read(at)? & BIOS_OWNED != 0 {
        if io.wait().is_err() {
            io.write_byte(at + OS_BYTE, 0)?;
            return Err("firmware keeps the controller");
        }
    }
    let status = io.read(at + 4)?;
    io.write(at + 4, status & PRESERVE | SMI_EVENTS)?;
    if io.read(at + 4)? & SMI_ENABLES != 0 {
        return Err("firmware SMIs stay on");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const AT: u64 = 0x800;
    const LEGACY: LegacySupport = LegacySupport {
        offset: AT,
        bios_owned: true,
        os_owned: false,
        control_status: 0,
    };

    /// Firmware that lets go `releases` polls after it was asked, or never.
    struct Firmware {
        support: u32,
        control: u32,
        releases: Option<u32>,
        stuck_smi: bool,
        polls: u32,
        writes: Vec<(u64, u32)>,
    }

    fn firmware(owned: bool, releases: Option<u32>) -> Firmware {
        Firmware {
            support: 1 | if owned { BIOS_OWNED } else { 0 },
            // Every enable, a pending event and reserved bits.
            control: SMI_ENABLES | 1 << 29 | 1 << 2 | 1 << 18,
            releases,
            stuck_smi: false,
            polls: 0,
            writes: Vec::new(),
        }
    }

    impl Io for Firmware {
        fn read(&mut self, offset: u64) -> Result<u32> {
            match offset {
                AT => Ok(self.support),
                0x804 => Ok(self.control),
                _ => Err("read outside the capability"),
            }
        }
        fn write(&mut self, offset: u64, value: u32) -> Result<()> {
            assert_eq!(offset, AT + 4);
            assert_eq!(self.support & BIOS_OWNED, 0, "SMIs changed too early");
            self.writes.push((offset, value));
            let events = self.control & SMI_EVENTS & !value;
            let enables = if self.stuck_smi {
                1
            } else {
                value & SMI_ENABLES
            };
            self.control = events | enables | value & PRESERVE;
            Ok(())
        }
        fn write_byte(&mut self, offset: u64, value: u8) -> Result<()> {
            assert_eq!(offset, AT + 3, "only the system's own semaphore");
            self.writes.push((offset, value.into()));
            self.support = self.support & 0x00ff_ffff | u32::from(value) << 24;
            Ok(())
        }
        fn wait(&mut self) -> Result<()> {
            self.polls += 1;
            assert!(self.polls <= 100, "the wait has no end");
            if self.releases.is_some_and(|n| self.polls >= n) {
                self.support &= !BIOS_OWNED;
            }
            if self.polls == 100 {
                Err("timeout")
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn firmware_that_lets_go_loses_its_smis() {
        for (owned, releases, polls) in [(true, Some(1), 1), (true, Some(40), 40), (false, None, 0)]
        {
            let mut f = firmware(owned, releases);
            assert_eq!(take(&mut f, LEGACY), Ok(()));
            assert_eq!(f.polls, polls);
            assert_eq!(f.support, 1 | 1 << 24);
            // Reserved bits kept, enables off, the event cleared.
            assert_eq!(f.control, 1 << 2 | 1 << 18);
        }
    }

    #[test]
    fn firmware_that_never_lets_go_is_left_alone() {
        let mut f = firmware(true, None);
        let control = f.control;
        assert_eq!(take(&mut f, LEGACY), Err("firmware keeps the controller"));
        assert_eq!((f.support, f.control), (1 | BIOS_OWNED, control));
        assert_eq!(f.writes, [(AT + 3, 1), (AT + 3, 0)]);
    }

    #[test]
    fn smis_that_stay_on_refuse_the_controller() {
        let mut f = firmware(true, Some(3));
        f.stuck_smi = true;
        assert_eq!(take(&mut f, LEGACY), Err("firmware SMIs stay on"));
    }
}
