//! Taking an xHCI controller over from the firmware (xHCI 1.2 sections 4.22.1 and 7.1, #809):
//! the ownership semaphore with a bounded wait, then the firmware's SMI sources off; and the
//! halt and reset that follow.
use super::extended::LegacySupport;

type Result<T> = core::result::Result<T, &'static str>;

/// The registers of one controller, by byte offset into its BAR.
pub trait Io {
    fn read(&mut self, offset: u64) -> Result<u32>;
    fn write(&mut self, offset: u64, value: u32) -> Result<()>;
    fn write_byte(&mut self, offset: u64, value: u8) -> Result<()>;
    /// Starts the time limit of the next wait.
    fn limit(&mut self);
    /// Called between two polls; fails once the wait has lasted too long.
    fn wait(&mut self) -> Result<()>;
}

/// USBLEGSUP: the firmware owns the controller.
const BIOS_OWNED: u32 = 1 << 16;
/// USBLEGSUP: the system owns the controller.
const OS_OWNED: u32 = 1 << 24;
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
    io.limit();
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
    // An SMI before the write above may have taken the controller back.
    if io.read(at)? & (BIOS_OWNED | OS_OWNED) != OS_OWNED {
        return Err("firmware took the controller back");
    }
    Ok(())
}

/// Halts and resets the controller whose operational registers start at `op`, which cancels
/// every transfer it had (xHCI 1.2 section 4.2). Every wait is bounded, so a controller that
/// never becomes ready is an error.
pub fn reset(io: &mut impl Io, op: u64) -> Result<()> {
    const HALTED: u32 = 1;
    const NOT_READY: u32 = 1 << 11;
    const RESET: u32 = 1 << 1;
    let (command, status) = (op, op + 4);
    until(io, status, NOT_READY, 0, "controller not ready")?;
    io.write(command, 0)?;
    until(io, status, HALTED, HALTED, "controller does not halt")?;
    io.write(command, RESET)?;
    until(io, command, RESET, 0, "controller reset has no end")?;
    until(io, status, NOT_READY, 0, "controller not ready after reset")
}

/// Waits until the bits of `mask` read `want`; `late` is the error when that takes too long.
fn until(io: &mut impl Io, offset: u64, mask: u32, want: u32, late: &'static str) -> Result<()> {
    io.limit();
    while io.read(offset)? & mask != want {
        io.wait().map_err(|_| late)?;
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
        /// Takes the controller back when its SMIs go off.
        returns: bool,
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
            returns: false,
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
            if self.returns {
                self.support |= BIOS_OWNED;
            }
            Ok(())
        }
        fn write_byte(&mut self, offset: u64, value: u8) -> Result<()> {
            assert_eq!(offset, AT + 3, "only the system's own semaphore");
            self.writes.push((offset, value.into()));
            self.support = self.support & 0x00ff_ffff | u32::from(value) << 24;
            Ok(())
        }
        fn limit(&mut self) {
            self.polls = 0;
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

    #[test]
    fn firmware_that_takes_the_controller_back_refuses_it() {
        let mut f = firmware(true, Some(3));
        f.returns = true;
        assert_eq!(
            take(&mut f, LEGACY),
            Err("firmware took the controller back")
        );
    }

    /// A controller whose waits, in the order `reset` makes them, take `delays` polls each.
    struct Controller {
        delays: [u32; 4],
        stage: usize,
        polls: u32,
        writes: Vec<u32>,
    }

    impl Io for Controller {
        fn read(&mut self, offset: u64) -> Result<u32> {
            let done = self.polls >= self.delays[self.stage - 1];
            // The value each wait polls for, and the register it must read.
            let (at, waiting, ready) = [
                (0x24, 1 << 11, 0),
                (0x24, 0, 1),
                (0x20, 2, 0),
                (0x24, 1 << 11 | 1, 1),
            ][self.stage - 1];
            assert_eq!(offset, at);
            Ok(if done { ready } else { waiting })
        }
        fn write(&mut self, offset: u64, value: u32) -> Result<()> {
            assert_eq!(offset, 0x20);
            self.writes.push(value);
            Ok(())
        }
        fn write_byte(&mut self, _: u64, _: u8) -> Result<()> {
            Err("no byte register")
        }
        fn limit(&mut self) {
            self.stage += 1;
            self.polls = 0;
        }
        fn wait(&mut self) -> Result<()> {
            self.polls += 1;
            if self.polls < 100 {
                Ok(())
            } else {
                Err("timeout")
            }
        }
    }

    #[test]
    fn a_controller_that_never_becomes_ready_is_refused() {
        // What was written by the time each wait has no end: no reset before the halt.
        let waits = [
            (&[][..], "controller not ready"),
            (&[0], "controller does not halt"),
            (&[0, 2], "controller reset has no end"),
            (&[0, 2], "controller not ready after reset"),
        ];
        for (stuck, (writes, late)) in waits.into_iter().enumerate() {
            for (delay, want) in [(99, Ok(())), (100, Err(late))] {
                let mut c = Controller {
                    delays: [1; 4],
                    stage: 0,
                    polls: 0,
                    writes: Vec::new(),
                };
                c.delays[stuck] = if want.is_ok() { delay } else { u32::MAX };
                assert_eq!(reset(&mut c, 0x20), want);
                assert_eq!(c.writes, if want.is_ok() { &[0, 2] } else { writes });
            }
        }
    }
}
