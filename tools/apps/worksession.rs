//! Decisions of the AD24 multi-turn work session (docs/AD24-First-Driver.md).
//! No I/O: Author owns the transport, the tools and the records. The host runs
//! these tests with `test_ad24_trial.py --host`.

/// Consecutive faults that end a session. This is not a limit on turns.
pub const FAULTS_MAX: u32 = 5;
/// The record format holds 64 exchanges. Leave room for the handoff and its retries.
pub const RECORD_EXCHANGES: u32 = if cfg!(ad24_build_fixture) { 4 } else { 56 };
/// Half of the record bound. The whole record is sent with every exchange.
pub const RECORD_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Patch,
    Build,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Outcome {
    Success,
    Failed,
    /// Refused, unavailable, stopped or cut short: it says nothing about the source.
    Unfinished,
}

#[derive(Default)]
pub struct Progress {
    faults: u32,
    /// The last successful patch was followed by a successful build.
    built: bool,
    asked: bool,
    part: u32,
}

impl Progress {
    /// Seconds to pause before the next exchange, or None to end the session.
    pub fn fault(&mut self) -> Option<u64> {
        self.faults += 1;
        (self.faults < FAULTS_MAX).then_some(u64::from(self.faults) * 10)
    }

    /// Records a finished tool. Whether it counts as a fault.
    pub fn tool(&mut self, step: Step, outcome: Outcome) -> bool {
        let success = outcome == Outcome::Success;
        match step {
            Step::Patch if success => self.built = false,
            Step::Build => self.built = success,
            _ => {}
        }
        // A build that reports errors gives Eve something to work on.
        if success || step == Step::Build && outcome == Outcome::Failed {
            self.faults = 0;
            return false;
        }
        true
    }

    pub fn built(&self) -> bool {
        self.built
    }

    pub fn full(&self, exchanges: u32, bytes: usize) -> bool {
        exchanges >= RECORD_EXCHANGES || bytes > RECORD_BYTES
    }

    /// Whether the handoff request must be added. A retried exchange already has it.
    pub fn ask_notes(&mut self) -> bool {
        !core::mem::replace(&mut self.asked, true)
    }

    /// The number of the record that just ended, from 1.
    pub fn next_record(&mut self) -> u32 {
        self.asked = false;
        self.part += 1;
        self.part
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_consecutive_faults_end_a_session() {
        let mut p = Progress::default();
        assert_eq!([p.fault(), p.fault(), p.fault(), p.fault(), p.fault()],
                   [Some(10), Some(20), Some(30), Some(40), None]);
        for (step, outcome, resets) in [(Step::Other, Outcome::Success, true), (Step::Patch, Outcome::Success, true),
                                        (Step::Build, Outcome::Success, true), (Step::Build, Outcome::Failed, true),
                                        (Step::Build, Outcome::Unfinished, false),
                                        (Step::Other, Outcome::Failed, false), (Step::Patch, Outcome::Failed, false),
                                        (Step::Other, Outcome::Unfinished, false)] {
            let mut p = Progress::default();
            for _ in 1..FAULTS_MAX {
                assert!(p.fault().is_some());
            }
            assert_eq!(p.tool(step, outcome), !resets);
            assert_eq!(p.fault().is_some(), resets);
        }
        let mut p = Progress::default();
        for _ in 0..10_000 {
            assert!(p.fault().is_some());
            assert!(!p.tool(Step::Other, Outcome::Success));
        }
    }

    #[test]
    fn completion_needs_a_build_of_the_last_source() {
        let mut p = Progress::default();
        assert!(!p.built());
        p.tool(Step::Patch, Outcome::Success);
        assert!(!p.built());
        for outcome in [Outcome::Failed, Outcome::Unfinished] {
            p.tool(Step::Build, outcome);
            assert!(!p.built());
        }
        p.tool(Step::Build, Outcome::Success);
        assert!(p.built());
        p.tool(Step::Other, Outcome::Success);
        p.tool(Step::Patch, Outcome::Failed); // A refused patch leaves the source unchanged.
        assert!(p.built());
        p.tool(Step::Patch, Outcome::Success);
        assert!(!p.built());
    }

    #[test]
    fn records_change_without_ending_the_session() {
        let mut p = Progress::default();
        assert!(!p.full(RECORD_EXCHANGES - 1, RECORD_BYTES));
        assert!(p.full(RECORD_EXCHANGES, 0) && p.full(0, RECORD_BYTES + 1));
        // The handoff and four failed attempts still fit the format's 64 exchanges.
        assert!(RECORD_EXCHANGES + FAULTS_MAX <= 64);
        for part in 1..200 {
            assert!(p.ask_notes());
            assert!(!p.ask_notes());
            assert_eq!(p.next_record(), part);
        }
    }
}
