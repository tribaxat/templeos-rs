//! Resetting a USB 2 root port (xHCI 1.2 sections 4.3.1, 4.19.5 and 5.4.8).
use super::takeover::Io;

/// PORTSC: a device is connected.
const CONNECTED: u32 = 1;
/// PORTSC: the port is enabled. Writing 1 disables it, so it is never written back.
const ENABLED: u32 = 1 << 1;
/// PORTSC: the port is being reset.
const RESET: u32 = 1 << 4;
/// PORTSC: port power, which every write must preserve.
const POWER: u32 = 1 << 9;
/// PORTSC: the connection changed; cleared by writing 1.
const CONNECT_CHANGE: u32 = 1 << 17;
/// PORTSC: a reset completed; cleared by writing 1.
const RESET_CHANGE: u32 = 1 << 21;
/// The changes a reset starts without.
const STALE: u32 = CONNECT_CHANGE | RESET_CHANGE;
/// Resets of a port that stays disabled before its device is refused.
const TRIES: u8 = 3;

/// Why a port has no usable device after its reset, with the last PORTSC read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A register could not be read: the controller is at fault, not the device.
    Io(&'static str),
    /// The device left. The change bit stays for the next port scan.
    Gone(u32),
    /// The reset did not complete in time.
    Slow(u32),
    /// Every reset completed and the port stayed disabled.
    Disabled(u32),
}

/// Resets the port whose PORTSC is at `at` and returns PORTSC with the port enabled.
///
/// The end of a reset is its change bit. The reset bit alone does not show it: a controller
/// may read it as 0 between the write and the start of the reset, with the port still disabled.
///
/// A connection change alone does not fail the reset: an enabled port has just reset the device
/// it has now, whether contacts bounced or the device was replaced.
pub fn reset(io: &mut impl Io, at: u64) -> Result<u32, Fail> {
    let mut status = io.read(at).map_err(Fail::Io)?;
    for _ in 0..TRIES {
        if status & CONNECTED == 0 {
            return Err(Fail::Gone(status));
        }
        if status & STALE != 0 {
            // A completed earlier reset must not pass for this one.
            io.write(at, status & (POWER | STALE)).map_err(Fail::Io)?;
        }
        io.write(at, status & POWER | RESET).map_err(Fail::Io)?;
        io.limit();
        loop {
            status = io.read(at).map_err(Fail::Io)?;
            if status & CONNECTED == 0 {
                return Err(Fail::Gone(status));
            }
            if status & (RESET | RESET_CHANGE) == RESET_CHANGE {
                break;
            }
            if io.wait().is_err() {
                return Err(Fail::Slow(status));
            }
        }
        if status & ENABLED != 0 {
            return Ok(status);
        }
    }
    Err(Fail::Disabled(status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const AT: u64 = 0x480;
    const IDLE: u32 = CONNECTED | POWER;

    /// A port that reacts to a reset only after some reads.
    struct Port {
        status: u32,
        /// Reads after the write until PR reads 1, and until the reset completes.
        start: u32,
        end: u32,
        /// Resets that leave the port disabled.
        failures: u32,
        /// What the device does during the reset.
        change: Option<u32>,
        since: Option<u32>,
        polls: u32,
        writes: Vec<u32>,
    }

    fn port(start: u32, end: u32) -> Port {
        Port {
            status: IDLE,
            start,
            end,
            failures: 0,
            change: None,
            since: None,
            polls: 0,
            writes: Vec::new(),
        }
    }

    impl Io for Port {
        fn read(&mut self, offset: u64) -> Result<u32, &'static str> {
            assert_eq!(offset, AT);
            let Some(n) = self.since else {
                return Ok(self.status);
            };
            self.since = Some(n.saturating_add(1));
            if n == self.start {
                self.status |= RESET;
                if let Some(status) = self.change {
                    self.status = status;
                    self.since = None;
                }
            }
            if n == self.end {
                self.status = self.status & !RESET | RESET_CHANGE;
                self.since = None;
                if self.failures == 0 {
                    self.status |= ENABLED;
                } else {
                    self.failures -= 1;
                }
            }
            Ok(self.status)
        }
        fn write(&mut self, offset: u64, value: u32) -> Result<(), &'static str> {
            assert_eq!(offset, AT);
            assert_eq!(value & POWER, POWER, "the port lost its power");
            assert_eq!(value & !(POWER | RESET | STALE), 0, "{value:#x}");
            self.writes.push(value);
            self.status &= !(value & STALE);
            if value & RESET != 0 {
                self.since = Some(0);
            }
            Ok(())
        }
        fn write_byte(&mut self, _: u64, _: u8) -> Result<(), &'static str> {
            Err("no byte register")
        }
        fn limit(&mut self) {
            self.polls = 0;
        }
        fn wait(&mut self) -> Result<(), &'static str> {
            self.polls += 1;
            if self.polls < 100 {
                Ok(())
            } else {
                Err("timeout")
            }
        }
    }

    #[test]
    fn the_reset_ends_with_its_change_bit() {
        // At once as in QEMU, and with the reset bit reading 0 for a while first.
        for (start, end) in [(0, 0), (0, 50), (1, 2), (20, 90)] {
            let mut p = port(start, end);
            assert_eq!(reset(&mut p, AT), Ok(IDLE | ENABLED | RESET_CHANGE));
            assert_eq!(p.writes, [POWER | RESET]);
        }
    }

    #[test]
    fn an_earlier_reset_does_not_pass_for_this_one() {
        let mut p = port(5, 30);
        p.status |= RESET_CHANGE;
        p.failures = u32::MAX;
        assert_eq!(reset(&mut p, AT), Err(Fail::Disabled(IDLE | RESET_CHANGE)));
        assert_eq!(p.writes[..2], [POWER | RESET_CHANGE, POWER | RESET]);
        assert_eq!(p.writes.len(), 2 * usize::from(TRIES));
    }

    #[test]
    fn a_port_that_stays_disabled_is_reset_again() {
        for failures in 1..u32::from(TRIES) {
            let mut p = port(2, 10);
            p.failures = failures;
            assert_eq!(reset(&mut p, AT), Ok(IDLE | ENABLED | RESET_CHANGE));
        }
    }

    #[test]
    fn a_reset_without_an_end_is_refused_once() {
        for start in [3, u32::MAX] {
            let mut p = port(start, u32::MAX);
            let status = if start == 3 { IDLE | RESET } else { IDLE };
            assert_eq!(reset(&mut p, AT), Err(Fail::Slow(status)));
            assert_eq!(p.writes, [POWER | RESET]);
        }
    }

    #[test]
    fn a_device_that_leaves_stops_the_reset() {
        for status in [POWER, POWER | CONNECT_CHANGE] {
            let mut p = port(4, 60);
            p.change = Some(status);
            assert_eq!(reset(&mut p, AT), Err(Fail::Gone(status)));
            assert_eq!(p.status, status, "the change bit must stay for the scan");
            let mut p = port(4, 60);
            p.status = status;
            assert_eq!(reset(&mut p, AT), Err(Fail::Gone(status)));
            assert_eq!(p.writes, []);
        }
    }

    #[test]
    fn a_connection_change_does_not_refuse_an_enabled_port() {
        // Before the reset, and in the middle of it.
        let mut p = port(4, 60);
        p.status |= CONNECT_CHANGE;
        assert_eq!(reset(&mut p, AT), Ok(IDLE | ENABLED | RESET_CHANGE));
        assert_eq!(p.writes, [POWER | CONNECT_CHANGE, POWER | RESET]);
        let mut p = port(4, 60);
        let done = IDLE | ENABLED | RESET_CHANGE | CONNECT_CHANGE;
        p.change = Some(done);
        assert_eq!(reset(&mut p, AT), Ok(done));
    }
}
