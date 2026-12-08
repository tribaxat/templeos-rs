//! Single-outstanding-transfer endpoint lifecycle. Time is monotonic milliseconds.
//! Actions describe work the future kernel driver must confirm; they do no I/O.
//! xHCI 1.2b 4.6.8: full pipe reset uses TSP=0 and resets both sides' toggles.
use super::Error;

pub const RECOVERY_MS: u64 = 2000;
pub const MAX_BACKLOG_CALLS: u8 = 4;
pub const MAX_BACKLOG_MS: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferId {
    endpoint: u64,
    generation: u64,
    sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success(u32),
    ShortPacket(u32),
    Stall,
    TransferError(u8),
    Timeout,
    Cancelled,
    Disconnected,
    ControllerFault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub id: TransferId,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    StopEndpoint,
    /// Always TSP=0: no soft retries of a transfer already reported as failed.
    ResetEndpoint,
    /// Non-EP0: CLEAR_FEATURE(ENDPOINT_HALT) also resets device DATA toggle.
    ClearDeviceHalt,
    SetDequeue,
    DisableSlot,
    /// Kernel must prove no stale events/DMA ownership before acknowledging.
    DrainEvents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Pending,
    Recovering(Action),
    Disconnected,
    Offline,
}

#[derive(Clone, Copy)]
struct Pending {
    id: TransferId,
    length: u32,
    started: u64,
    timeout: Option<u64>,
}

pub struct Endpoint {
    identity: u64,
    generation: u64,
    ep0: bool,
    sequence: u64,
    state: State,
    pending: Option<Pending>,
    recovery_start: u64,
    detaching: bool,
    backlog_start: u64,
    backlog_calls: u8,
}

impl Endpoint {
    /// Identity includes controller/slot/endpoint; generation changes on reconnect.
    fn new(identity: u64, generation: u64, ep0: bool) -> Self {
        Self {
            identity,
            generation,
            ep0,
            sequence: 0,
            state: State::Idle,
            pending: None,
            recovery_start: 0,
            detaching: false,
            backlog_start: 0,
            backlog_calls: 0,
        }
    }
    pub fn control(identity: u64, generation: u64) -> Self {
        Self::new(identity, generation, true)
    }

    /// Reject EP0, reserved address bits and OUT endpoints before making state.
    pub fn interrupt_in(identity: u64, generation: u64, address: u8) -> Result<Self, Error> {
        super::transfer::interrupt_dci(address)?;
        Ok(Self::new(identity, generation, false))
    }
    pub fn state(&self) -> State {
        self.state
    }

    /// Control transfers have a 1..=1000 ms deadline. Interrupt-IN has no idle
    /// deadline. Non-EP0 instances are interrupt-IN only; interrupt-OUT is not
    /// supported. Every new EP0 request must begin with SETUP, including after reset.
    pub fn submit(
        &mut self,
        length: u32,
        timeout_ms: Option<u64>,
        now: u64,
    ) -> Result<TransferId, Error> {
        if self.state != State::Idle {
            return Err(Error::Busy);
        }
        if (self.ep0 && (!matches!(timeout_ms, Some(1..=1000)) || length > 4096))
            || (!self.ep0 && (timeout_ms.is_some() || length == 0 || length > 1024))
        {
            return Err(Error::Invalid);
        }
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Offline)?;
        let id = TransferId {
            endpoint: self.identity,
            generation: self.generation,
            sequence: self.sequence,
        };
        self.pending = Some(Pending {
            id,
            length,
            started: now,
            timeout: timeout_ms,
        });
        self.state = State::Pending;
        self.backlog_calls = 0;
        Ok(id)
    }

    fn finish(&mut self, outcome: Outcome) -> Option<Completion> {
        self.pending
            .take()
            .map(|p| Completion { id: p.id, outcome })
    }
    fn recover(&mut self, action: Action, now: u64) {
        self.state = State::Recovering(action);
        self.recovery_start = now;
        self.backlog_calls = 0;
    }

    /// Caller has already validated the event's slot, endpoint and TRB ownership.
    /// Call only for the transfer's final completion or terminal error. A short
    /// control Data stage is not final: wait for Status before completing success.
    /// No completion code can leave a failed transfer pending indefinitely.
    pub fn complete(
        &mut self,
        id: TransferId,
        code: u8,
        residual: u32,
        now: u64,
    ) -> Result<Completion, Error> {
        let p = self.pending.filter(|p| p.id == id).ok_or(Error::Stale)?;
        let outcome = match code {
            1 | 13 if residual <= p.length => {
                self.state = State::Idle;
                if code == 1 {
                    Outcome::Success(p.length - residual)
                } else {
                    Outcome::ShortPacket(p.length - residual)
                }
            }
            3 | 4 | 6 => {
                // Babble, transaction error and STALL halt the endpoint. Do a full
                // pipe reset rather than retrying potentially side-effecting data.
                self.recover(Action::ResetEndpoint, now);
                if code == 6 {
                    Outcome::Stall
                } else {
                    Outcome::TransferError(code)
                }
            }
            _ => {
                // Includes Data Buffer/TRB errors, stopped codes outside our cancel
                // path, reserved/vendor codes and invalid lengths. Fail closed rather
                // than assuming an error-state endpoint accepts Reset Endpoint.
                self.state = State::Offline;
                Outcome::ControllerFault
            }
        };
        self.pending = None;
        Ok(Completion { id, outcome })
    }

    pub fn cancel(&mut self, id: TransferId, now: u64) -> Option<Completion> {
        if !self.pending.is_some_and(|p| p.id == id) {
            return None;
        }
        self.recover(Action::StopEndpoint, now);
        self.finish(Outcome::Cancelled)
    }

    pub fn disconnect(&mut self, now: u64) -> Option<Completion> {
        if self.detaching || matches!(self.state, State::Disconnected | State::Offline) {
            return None;
        }
        self.detaching = true;
        // A detach during recovery must not extend its original deadline.
        if matches!(self.state, State::Recovering(_)) {
            self.state = State::Recovering(Action::DisableSlot);
        } else {
            self.recover(Action::DisableSlot, now);
        }
        self.finish(Outcome::Disconnected)
    }

    /// Fail-closed controller condition. Offline always means quarantine until the
    /// driver separately proves global DMA stopped; it never authorizes a free.
    pub fn fault(&mut self) -> Option<Completion> {
        self.state = State::Offline;
        self.finish(Outcome::ControllerFault)
    }

    /// Acknowledge exactly the requested action, after real hardware success.
    /// DrainEvents is a proof obligation, not just an empty software queue.
    pub fn acknowledge(&mut self, action: Action, success: bool, now: u64) -> Result<(), Error> {
        if self.state != State::Recovering(action) {
            return Err(Error::Stale);
        }
        if !success || now.wrapping_sub(self.recovery_start) >= RECOVERY_MS {
            self.fault();
            return Err(Error::Offline);
        }
        self.state = match action {
            Action::ResetEndpoint if !self.ep0 => State::Recovering(Action::ClearDeviceHalt),
            Action::ResetEndpoint | Action::StopEndpoint | Action::ClearDeviceHalt => {
                State::Recovering(Action::SetDequeue)
            }
            Action::SetDequeue | Action::DisableSlot => State::Recovering(Action::DrainEvents),
            Action::DrainEvents if self.detaching => State::Disconnected,
            Action::DrainEvents => State::Idle,
        };
        Ok(())
    }

    /// Call after processing up to 256 events, even if more events remain. Drain
    /// ordinary backlog before control timeouts, but never defer more than 4 calls
    /// or 4 ms. Interrupt-IN has no deadline to defer and ignores this accounting.
    /// A persistent storm becomes ControllerFault, not a possibly false Timeout.
    /// Recovery deadlines are never deferred. A frozen clock is handled separately
    /// by the future driver's calibrated watchdog calling `fault`.
    pub fn service(&mut self, now: u64, more_events: bool) -> Option<Completion> {
        if matches!(self.state, State::Recovering(_)) {
            if now.wrapping_sub(self.recovery_start) >= RECOVERY_MS {
                return self.fault();
            }
            return None;
        }
        if self.state != State::Pending || !self.pending.is_some_and(|p| p.timeout.is_some()) {
            return None;
        }
        if more_events {
            if self.backlog_calls == 0 {
                self.backlog_start = now;
            }
            self.backlog_calls += 1;
            if self.backlog_calls >= MAX_BACKLOG_CALLS
                || now.wrapping_sub(self.backlog_start) >= MAX_BACKLOG_MS
            {
                return self.fault();
            }
            return None;
        }
        self.backlog_calls = 0;
        if self.pending.is_some_and(|p| {
            p.timeout
                .is_some_and(|limit| now.wrapping_sub(p.started) >= limit)
        }) {
            self.recover(Action::StopEndpoint, now);
            return self.finish(Outcome::Timeout);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_interrupt_survives_event_backlog() {
        let mut ep = Endpoint::new(2, 1, false);
        let id = ep.submit(8, None, 0).unwrap();
        for now in [0, 0, 0, 0, 10, 100, 10_000] {
            assert_eq!(ep.service(now, true), None);
            assert_eq!(ep.state(), State::Pending);
        }
        assert_eq!(
            ep.complete(id, 1, 0, 10_001).unwrap().outcome,
            Outcome::Success(8)
        );
    }
    #[test]
    fn every_completion_code_has_bounded_failure_policy() {
        for code in 0..=255 {
            for ep0 in [false, true] {
                let mut ep = Endpoint::new(1, 1, ep0);
                let id = ep.submit(8, ep0.then_some(1000), 0).unwrap();
                let result = ep.complete(id, code, 0, 1).unwrap();
                assert_eq!(ep.complete(id, code, 0, 1), Err(Error::Stale));
                if matches!(code, 1 | 13) {
                    assert_eq!(ep.state(), State::Idle);
                } else {
                    assert!(!matches!(ep.state(), State::Idle | State::Pending));
                    ep.service(2001, true);
                    assert_eq!(ep.state(), State::Offline);
                    assert!(ep.submit(8, ep0.then_some(1000), 2002).is_err());
                }
                assert_eq!(result.id, id);
            }
        }
    }
    #[test]
    fn recovery_resynchronizes_both_toggles_without_retry() {
        for code in [3, 4, 6] {
            for ep0 in [false, true] {
                let mut ep = Endpoint::new(1, 1, ep0);
                let id = ep.submit(8, ep0.then_some(1000), 0).unwrap();
                ep.complete(id, code, 0, 1).unwrap();
                assert_eq!(ep.state(), State::Recovering(Action::ResetEndpoint));
                assert!(ep.acknowledge(Action::SetDequeue, true, 2).is_err());
                ep.acknowledge(Action::ResetEndpoint, true, 2).unwrap();
                if !ep0 {
                    assert_eq!(ep.state(), State::Recovering(Action::ClearDeviceHalt));
                    ep.acknowledge(Action::ClearDeviceHalt, true, 3).unwrap();
                }
                ep.acknowledge(Action::SetDequeue, true, 4).unwrap();
                assert!(ep.submit(8, ep0.then_some(1000), 5).is_err());
                ep.acknowledge(Action::DrainEvents, true, 6).unwrap();
                assert!(ep.submit(8, ep0.then_some(1000), 7).is_ok());
            }
        }
    }
    #[test]
    fn idle_interrupt_and_control_timeout_wrap() {
        let mut interrupt = Endpoint::new(2, 1, false);
        let id = interrupt.submit(8, None, 0).unwrap();
        assert_eq!(interrupt.service(10_000, false), None);
        assert_eq!(
            interrupt.cancel(id, 10_001).unwrap().outcome,
            Outcome::Cancelled
        );
        assert_eq!(interrupt.cancel(id, 10_002), None);
        let mut ep = Endpoint::new(1, 1, true);
        ep.submit(8, Some(10), u64::MAX - 4).unwrap();
        assert_eq!(ep.service(4, false), None);
        assert_eq!(ep.service(5, false).unwrap().outcome, Outcome::Timeout);
    }
    #[test]
    fn event_storm_cannot_starve_deadlines_even_with_frozen_clock() {
        let mut ep = Endpoint::new(1, 1, true);
        ep.submit(8, Some(1), 0).unwrap();
        for _ in 1..MAX_BACKLOG_CALLS {
            assert_eq!(ep.service(10, true), None);
        }
        assert_eq!(
            ep.service(10, true).unwrap().outcome,
            Outcome::ControllerFault
        );
        assert_eq!(ep.state(), State::Offline);
        assert_eq!(ep.service(10, true), None);
        let mut late = Endpoint::new(1, 1, true);
        let id = late.submit(8, Some(1), 0).unwrap();
        assert_eq!(
            late.complete(id, 1, 0, 10).unwrap().outcome,
            Outcome::Success(8)
        );
        assert_eq!(late.service(10, false), None);
    }
    #[test]
    fn detach_stale_generation_and_recovery_deadline() {
        let mut ep = Endpoint::new(1, 1, true);
        let id = ep.submit(8, Some(1), 0).unwrap();
        ep.service(1, false);
        assert_eq!(ep.disconnect(1999), None);
        assert_eq!(
            ep.acknowledge(Action::DisableSlot, true, 2001),
            Err(Error::Offline)
        );
        let mut next = Endpoint::new(1, 2, true);
        next.submit(8, Some(1), 0).unwrap();
        assert_eq!(next.complete(id, 1, 0, 0), Err(Error::Stale));
        assert_eq!(next.disconnect(0).unwrap().outcome, Outcome::Disconnected);
        assert_eq!(next.disconnect(0), None);
    }
}
