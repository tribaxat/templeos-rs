//! Hardware-free mailbox shared with the AP trampoline. An abandoned slot and its
//! storage are never reused: a late AP may park, but cannot join the running count.
use core::sync::atomic::{AtomicU32, Ordering};

pub const PENDING: u32 = 1;
pub const STARTING: u32 = 2;
const PARKED: u32 = 3;
const ABANDONED: u32 = 4;

#[repr(C, align(8))]
pub struct Slot {
    pub apic_id: u32,
    state: AtomicU32,
    pub stack_top: u64,
    pub cpu: u64,
    pub idt: u64,
}

pub const STATE_OFFSET: usize = core::mem::offset_of!(Slot, state);
pub const STACK_OFFSET: usize = core::mem::offset_of!(Slot, stack_top);

impl Slot {
    pub const fn new(apic_id: u32, stack_top: u64, cpu: u64, idt: u64) -> Self {
        Self {
            apic_id,
            state: AtomicU32::new(PENDING),
            stack_top,
            cpu,
            idt,
        }
    }

    /// BSP release publication before INIT/SIPI. The trampoline's locked claim
    /// extends this release sequence; the Rust entry acquires it before fields.
    pub fn publish(&self) {
        self.state.store(PENDING, Ordering::Release);
    }

    pub fn claimed(&self) -> bool {
        self.state.load(Ordering::Acquire) == STARTING
    }

    /// The trampoline performs this same locked CAS before using the stack.
    #[cfg(test)]
    fn claim(&self) -> bool {
        self.state
            .compare_exchange(PENDING, STARTING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn check_in(&self) -> bool {
        self.state
            .compare_exchange(STARTING, PARKED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn parked(&self) -> bool {
        self.state.load(Ordering::Acquire) == PARKED
    }

    /// Returns true if check-in won the race with timeout. Only one BSP calls
    /// this; the AP can advance the state at most twice, so the CAS loop is finite.
    pub fn finish_or_abandon(&self) -> bool {
        loop {
            let state = self.state.load(Ordering::Acquire);
            if state == PARKED {
                return true;
            }
            if state == ABANDONED {
                return false;
            }
            if self
                .state
                .compare_exchange(state, ABANDONED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return false;
            }
        }
    }
}

pub fn low_page_valid(page: u64) -> bool {
    (4096..0x10_0000).contains(&page) && page & 4095 == 0
}

/// Deadline with a separate observation budget in case the clock stops.
pub struct Wait {
    start: u64,
    ticks: u64,
    polls: u32,
}

impl Wait {
    pub fn new(start: u64, ticks: u64, polls: u32) -> Self {
        Self {
            start,
            ticks,
            polls,
        }
    }

    pub fn elapsed(&self, now: u64) -> bool {
        now.wrapping_sub(self.start) >= self.ticks
    }

    pub fn poll(&mut self, now: u64) -> bool {
        if self.elapsed(now) || self.polls == 0 {
            return false;
        }
        self.polls -= 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_low_page_bounds() {
        assert_eq!(
            (
                size_of::<Slot>(),
                align_of::<Slot>(),
                STATE_OFFSET,
                STACK_OFFSET
            ),
            (32, 8, 4, 8)
        );
        assert_eq!(core::mem::offset_of!(Slot, apic_id), 0);
        for page in [4096, 0x97000, 0xFF000] {
            assert!(low_page_valid(page));
        }
        for page in [0, 1, 4095, 4097, 0x10_0000, u64::MAX] {
            assert!(!low_page_valid(page));
        }
    }

    #[test]
    fn successful_check_in_is_sticky() {
        let slot = Slot::new(42, 0x10000, 0x20000, 0x30000);
        slot.publish();
        assert!(!slot.claimed());
        assert!(!slot.parked());
        assert!(!slot.check_in());
        assert!(slot.claim());
        assert!(slot.claimed());
        assert!(!slot.claim());
        assert!(slot.check_in());
        assert!(slot.parked());
        assert!(slot.finish_or_abandon());
        assert!(!slot.check_in());
    }

    #[test]
    fn timeout_fences_unclaimed_and_late_aps() {
        for claimed in [false, true] {
            let slot = Slot::new(42, 0x10000, 0x20000, 0x30000);
            if claimed {
                assert!(slot.claim());
            }
            assert!(!slot.finish_or_abandon());
            assert!(!slot.claim());
            assert!(!slot.check_in());
            assert!(!slot.parked());
            assert!(!slot.finish_or_abandon());
        }
    }

    #[test]
    fn racing_check_in_and_timeout_agree_on_membership() {
        for _ in 0..100 {
            let slot = std::sync::Arc::new(Slot::new(42, 0x10000, 0x20000, 0x30000));
            assert!(slot.claim());
            let ap = slot.clone();
            let thread = std::thread::spawn(move || ap.check_in());
            let joined = slot.finish_or_abandon();
            assert_eq!(joined, thread.join().unwrap());
            assert_eq!(joined, slot.parked());
        }
    }

    #[test]
    fn wait_bounds_frozen_clock_wrap_and_deadline() {
        let mut wait = Wait::new(100, 20, 2);
        assert!(wait.poll(100));
        assert!(wait.poll(100));
        assert!(!wait.poll(100));
        let mut wait = Wait::new(u64::MAX - 5, 10, 20);
        assert!(wait.poll(0));
        assert!(!wait.poll(4));
        assert!(wait.elapsed(4));
        assert!(!Wait::new(0, 10, 0).poll(0));
    }
}
