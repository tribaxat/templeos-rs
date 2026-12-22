//! A 64-bit clock from an HPET whose main counter has only 32 bits (IA-PC HPET 1.0a, 2.3.4,
//! `COUNT_SIZE_CAP`). At 14.318 MHz such a counter starts again at zero every 300 seconds.
use core::sync::atomic::{AtomicU64, Ordering};

/// `last` moved forward to the counter reading `low`, taken after `last` and less than 2^32
/// ticks later.
fn extend(last: u64, low: u32) -> u64 {
    let gone = low.wrapping_sub((last & u64::from(u32::MAX)) as u32);
    last.wrapping_add(u64::from(gone))
}

/// The wide count. It never runs backwards, on any core or in an interrupt handler, as long
/// as something reads it at least once every 2^32 ticks. A stopped counter reads the same.
pub struct Wide(AtomicU64);

impl Wide {
    pub const fn new() -> Self {
        Wide(AtomicU64::new(0))
    }

    /// `counter` reads the hardware. It runs after the last count is loaded: a reading older
    /// than that count would look like a whole turn of the counter.
    pub fn read(&self, counter: impl FnOnce() -> u32) -> u64 {
        let last = self.0.load(Ordering::Acquire);
        let now = extend(last, counter());
        // Another core or an interrupt handler may have stored a newer count meanwhile.
        self.0.fetch_max(now, Ordering::AcqRel).max(now)
    }
}

impl Default for Wide {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_counter_over_every_wrap() {
        let c = Wide::new();
        assert_eq!(c.read(|| 5), 5);
        assert_eq!(c.read(|| u32::MAX), 0xFFFF_FFFF);
        assert_eq!(c.read(|| 0), 1 << 32);
        assert_eq!(c.read(|| 0), 1 << 32); // a stopped counter adds nothing
        assert_eq!(c.read(|| u32::MAX), (1 << 33) - 1); // the longest gap allowed
        assert_eq!(c.read(|| 7), (1 << 33) + 7);
    }

    #[test]
    fn a_newer_count_stored_during_a_read_wins() {
        let c = Wide::new();
        c.read(|| 0xFFFF_FFF0);
        // An interrupt handler reads the counter after the wrap, between this read's two steps.
        let outer = c.read(|| {
            assert_eq!(c.read(|| 0x20), (1 << 32) + 0x20);
            0x10
        });
        assert_eq!(outer, (1 << 32) + 0x20);
        assert_eq!(c.read(|| 0x30), (1 << 32) + 0x30);
    }

    #[test]
    fn cores_never_see_time_run_backwards() {
        extern crate std;
        use core::sync::atomic::AtomicU32;
        let (c, hw) = (Wide::new(), AtomicU32::new(u32::MAX - 50_000));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let mut last = 0;
                    for _ in 0..100_000 {
                        let now = c.read(|| hw.fetch_add(1, Ordering::SeqCst));
                        assert!(now >= last);
                        last = now;
                    }
                });
            }
        });
        let end = u64::from(u32::MAX - 50_000) + 400_000;
        assert_eq!(c.read(|| hw.load(Ordering::SeqCst)), end);
    }
}
