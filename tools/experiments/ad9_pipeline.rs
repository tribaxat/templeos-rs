//! Standalone AD9 host experiment: rustc --test tools/experiments/ad9_pipeline.rs.
//! Fixed experiment limits, not a shell, guest ABI, or streaming pipe.

use std::cell::Cell;

const BYTES: usize = 16;
const STAGES: usize = 4;
const HEAP_BYTES: usize = 32;
const SINK_BYTES: usize = 32;

#[derive(Clone, Copy, Debug)]
enum Stage {
    Copy,
    Repeat(usize),
    ExitAfter { prefix: usize, code: i32 },
    FaultAfter(usize),
    RefuseLaunch(LaunchFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchFailure {
    Rejected,
    Resources,
    Disappeared,
}

impl LaunchFailure {
    fn status(self) -> u8 {
        match self {
            Self::Rejected | Self::Resources => 126,
            Self::Disappeared => 127,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Termination {
    Exited(i32),
    Faulted,
    Cancelled,
}

impl Termination {
    fn status(self) -> u8 {
        match self {
            Self::Exited(code @ 0..=125) => code as u8,
            Self::Exited(_) => 125,
            Self::Faulted => 131,
            Self::Cancelled => 130,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    BeforeInput,
    InputByte(usize),
    AfterInput,
    BeforeStage(usize),
    OutputByte { stage: usize, offset: usize },
    BeforePublish(usize),
    AfterPublish(usize),
    BeforeReturn,
}

#[derive(Debug, PartialEq, Eq)]
enum Error {
    TooManyStages(usize),
    InputTooLarge(usize),
    HeapLimitTooLarge(usize),
    HeapBudget { needed: usize, limit: usize },
    OutputOverflow(usize),
    OutputTooLarge { stage: usize, attempted: usize },
    Launch { stage: usize, reason: LaunchFailure },
    SinkFull { stage: usize },
    Cancelled(Boundary),
}

impl Error {
    fn status(&self) -> u8 {
        match self {
            Self::TooManyStages(_) | Self::InputTooLarge(_) | Self::HeapLimitTooLarge(_) => 2,
            Self::HeapBudget { .. } => 126,
            Self::OutputOverflow(_) | Self::OutputTooLarge { .. } => 132,
            Self::Launch { reason, .. } => reason.status(),
            Self::SinkFull { .. } => 1,
            Self::Cancelled(_) => 130,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stats {
    live: usize,
    peak: usize,
    allocated: usize,
    released: usize,
    started: usize,
    published: usize,
    terminations: [Option<Termination>; STAGES],
}

struct Budget {
    limit: usize,
    stats: Cell<Stats>,
}

struct Buffer<'a> {
    bytes: Box<[u8; BYTES]>,
    len: usize,
    budget: &'a Budget,
}

impl<'a> Buffer<'a> {
    fn new(budget: &'a Budget) -> Result<Self, Error> {
        let mut stats = budget.stats.get();
        let needed = stats.live.checked_add(BYTES).expect("two fixed buffers");
        if needed > budget.limit {
            return Err(Error::HeapBudget {
                needed,
                limit: budget.limit,
            });
        }
        // Reserve the entire fixed payload before allocating, including unused bytes.
        let bytes = Box::new([0; BYTES]);
        stats.live = needed;
        stats.peak = stats.peak.max(needed);
        stats.allocated = stats
            .allocated
            .checked_add(1)
            .expect("at most four buffers");
        budget.stats.set(stats);
        Ok(Self {
            bytes,
            len: 0,
            budget,
        })
    }

    fn push(&mut self, byte: u8, stage: usize) -> Result<(), Error> {
        let attempted = self
            .len
            .checked_add(1)
            .ok_or(Error::OutputOverflow(stage))?;
        if attempted > BYTES {
            return Err(Error::OutputTooLarge { stage, attempted });
        }
        self.bytes[self.len] = byte;
        self.len = attempted;
        Ok(())
    }
}

impl Drop for Buffer<'_> {
    fn drop(&mut self) {
        let mut stats = self.budget.stats.get();
        stats.live = stats.live.checked_sub(BYTES).expect("owned buffer charge");
        stats.released = stats.released.checked_add(1).expect("at most four buffers");
        self.budget.stats.set(stats);
        // Box drops after this method; no retained scratch survives run's return.
    }
}

#[derive(Debug, Default)]
struct Sink {
    bytes: [u8; SINK_BYTES],
    len: usize,
}

impl Sink {
    fn push(&mut self, byte: u8, stage: usize) -> Result<(), Error> {
        let attempted = self.len.checked_add(1).ok_or(Error::SinkFull { stage })?;
        if attempted > SINK_BYTES {
            return Err(Error::SinkFull { stage });
        }
        self.bytes[self.len] = byte;
        self.len = attempted;
        Ok(())
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

fn check(cancel_at: Option<Boundary>, here: Boundary) -> Result<(), Error> {
    if cancel_at == Some(here) {
        Err(Error::Cancelled(here))
    } else {
        Ok(())
    }
}

fn execute(
    input: &[u8],
    stages: &[Stage],
    budget: &Budget,
    cancel_at: Option<Boundary>,
    sink: &mut Sink,
) -> Result<u8, Error> {
    check(cancel_at, Boundary::BeforeInput)?;
    if stages.len() > STAGES {
        return Err(Error::TooManyStages(stages.len()));
    }
    if input.len() > BYTES {
        return Err(Error::InputTooLarge(input.len()));
    }
    if budget.limit > HEAP_BYTES {
        return Err(Error::HeapLimitTooLarge(budget.limit));
    }
    let mut current = Buffer::new(budget)?;
    let mut status = 0;
    for (offset, &byte) in input.iter().enumerate() {
        check(cancel_at, Boundary::InputByte(offset))?;
        current.push(byte, 0)?;
    }
    check(cancel_at, Boundary::AfterInput)?;
    for (index, stage) in stages.iter().enumerate() {
        check(cancel_at, Boundary::BeforeStage(index))?;
        let (take, repeat) = match *stage {
            Stage::Copy => (current.len, 1),
            Stage::Repeat(times) => (current.len, times),
            Stage::ExitAfter { prefix, .. } | Stage::FaultAfter(prefix) => {
                (current.len.min(prefix), 1)
            }
            Stage::RefuseLaunch(reason) => {
                return Err(Error::Launch {
                    stage: index,
                    reason,
                })
            }
        };
        let intermediate = index.checked_add(1).expect("four stages") < stages.len();
        // Only intermediate output needs a pipe allocation and the collected-output limit.
        let mut next = if intermediate {
            let next = Buffer::new(budget).map_err(|_| Error::Launch {
                stage: index,
                reason: LaunchFailure::Resources,
            })?;
            let attempted = take
                .checked_mul(repeat)
                .ok_or(Error::OutputOverflow(index))?;
            if attempted > BYTES {
                return Err(Error::OutputTooLarge {
                    stage: index,
                    attempted,
                });
            }
            Some(next)
        } else {
            None
        };
        let mut stats = budget.stats.get();
        stats.started = stats.started.checked_add(1).expect("four stages");
        budget.stats.set(stats);
        for &byte in current.bytes[..take].iter() {
            for _ in 0..repeat {
                check(
                    cancel_at,
                    Boundary::OutputByte {
                        stage: index,
                        offset: next.as_ref().map_or(sink.len, |buffer| buffer.len),
                    },
                )?;
                if let Some(next) = &mut next {
                    next.push(byte, index)?;
                } else {
                    sink.push(byte, index)?;
                }
            }
        }
        let termination = match *stage {
            Stage::ExitAfter { code, .. } => Termination::Exited(code),
            Stage::FaultAfter(_) => Termination::Faulted,
            _ => Termination::Exited(0),
        };
        status = termination.status();
        let mut stats = budget.stats.get();
        stats.terminations[index] = Some(termination);
        budget.stats.set(stats);
        if let Some(next) = next {
            check(cancel_at, Boundary::BeforePublish(index))?;
            // Ownership replacement releases the previous buffer before the next stage.
            current = next;
            let mut stats = budget.stats.get();
            stats.published = stats.published.checked_add(1).expect("four stages");
            budget.stats.set(stats);
            check(cancel_at, Boundary::AfterPublish(index))?;
        }
    }
    if stages.is_empty() {
        for &byte in &current.bytes[..current.len] {
            sink.push(byte, 0)?;
        }
    }
    check(cancel_at, Boundary::BeforeReturn)?;
    Ok(status)
}

fn run(
    input: &[u8],
    stages: &[Stage],
    heap_limit: usize,
    cancel_at: Option<Boundary>,
) -> (Result<u8, Error>, Stats, Sink) {
    let budget = Budget {
        limit: heap_limit,
        stats: Cell::new(Stats::default()),
    };
    let mut sink = Sink::default();
    let result = execute(input, stages, &budget, cancel_at, &mut sink);
    if let Err(Error::Cancelled(Boundary::OutputByte { stage, .. })) = result {
        let mut stats = budget.stats.get();
        stats.terminations[stage] = Some(Termination::Cancelled);
        budget.stats.set(stats);
    }
    (result, budget.stats.get(), sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(stats: Stats) {
        assert_eq!(stats.live, 0);
        assert_eq!(stats.allocated, stats.released);
        assert!(stats.peak <= HEAP_BYTES);
    }

    #[test]
    fn exact_input_output_and_stage_limits() {
        let sentinel = *b"0123456789abcdef";
        let (result, stats, sink) = run(&sentinel, &[Stage::Copy; 4], 32, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), b"0123456789abcdef");
        assert_eq!(sentinel, *b"0123456789abcdef");
        assert_eq!((stats.peak, stats.allocated, stats.published), (32, 4, 3));
        clean(stats);
        let (result, stats, sink) = run(b"abc", &[Stage::Repeat(2), Stage::Repeat(2)], 32, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), b"aaaabbbbcccc");
        clean(stats);
        let (result, stats, sink) = run(b"abcdefgh", &[Stage::Repeat(2)], 32, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), b"aabbccddeeffgghh");
        clean(stats);
    }

    #[test]
    fn empty_and_zero_stage_pipelines_are_finite() {
        for (input, stages, expected) in [
            (&b"raw"[..], &[][..], &b"raw"[..]),
            (&b""[..], &[Stage::Repeat(usize::MAX)][..], &b""[..]),
            (&b"abc"[..], &[Stage::Repeat(0)][..], &b""[..]),
        ] {
            let (result, stats, sink) = run(input, stages, 32, None);
            assert_eq!(result, Ok(0));
            assert_eq!(sink.as_slice(), expected);
            clean(stats);
        }
    }

    #[test]
    fn oversize_metadata_is_rejected_before_any_allocation() {
        for (input, stages, limit, expected) in [
            (&[0; 17][..], &[][..], 32, Error::InputTooLarge(17)),
            (
                &b"x"[..],
                &[Stage::Copy; 5][..],
                32,
                Error::TooManyStages(5),
            ),
            (&b"x"[..], &[][..], 33, Error::HeapLimitTooLarge(33)),
        ] {
            let (result, stats, sink) = run(input, stages, limit, None);
            assert_eq!(result.as_ref().unwrap_err().status(), 2);
            assert_eq!(result, Err(expected));
            assert_eq!(stats, Stats::default());
            assert!(sink.as_slice().is_empty());
        }
    }

    #[test]
    fn every_allocation_budget_boundary_is_enforced_before_allocating() {
        for limit in 0..=32 {
            let (result, stats, sink) = run(b"x", &[Stage::Copy; 2], limit, None);
            if limit < 16 {
                assert_eq!(result.as_ref().unwrap_err().status(), 126);
                assert_eq!(result, Err(Error::HeapBudget { needed: 16, limit }));
                assert_eq!(stats.allocated, 0);
            } else if limit < 32 {
                assert_eq!(
                    result,
                    Err(Error::Launch {
                        stage: 0,
                        reason: LaunchFailure::Resources
                    })
                );
                assert_eq!(result.as_ref().unwrap_err().status(), 126);
                assert_eq!(stats.started, 0);
                assert_eq!((stats.allocated, stats.peak), (1, 16));
            } else {
                assert_eq!(result, Ok(0));
                assert_eq!(sink.as_slice(), b"x");
                assert_eq!(stats.peak, 32);
            }
            assert!(stats.peak <= limit);
            if result.is_err() {
                assert!(sink.as_slice().is_empty());
            }
            clean(stats);
        }
        let (result, stats, sink) = run(b"x", &[], 16, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), b"x");
        assert_eq!(stats.peak, 16);
        clean(stats);
    }

    #[test]
    fn oversize_and_overflow_intermediate_output_stop_before_production() {
        for (input, times, expected) in [
            (
                &[0; 9][..],
                2,
                Error::OutputTooLarge {
                    stage: 0,
                    attempted: 18,
                },
            ),
            (&b"ab"[..], usize::MAX, Error::OutputOverflow(0)),
        ] {
            let (result, stats, sink) = run(input, &[Stage::Repeat(times), Stage::Copy], 32, None);
            assert_eq!(result.as_ref().unwrap_err().status(), 132);
            assert_eq!(result, Err(expected));
            assert_eq!(
                (stats.allocated, stats.peak, stats.started, stats.published),
                (2, 32, 0, 0)
            );
            assert!(sink.as_slice().is_empty());
            clean(stats);
        }
    }

    #[test]
    fn final_output_bypasses_the_collected_limit_but_middle_output_does_not() {
        let sentinel = *b"abcdefghi";
        for stages in [
            &[Stage::Repeat(2)][..],
            &[Stage::Copy, Stage::Repeat(2)][..],
        ] {
            let (result, stats, sink) = run(&sentinel, stages, 32, None);
            assert_eq!(result, Ok(0));
            assert_eq!(sink.as_slice(), b"aabbccddeeffgghhii");
            assert_eq!(stats.started, stages.len());
            assert_eq!(stats.allocated, stages.len());
            assert_eq!(sentinel, *b"abcdefghi");
            clean(stats);
        }
        let (result, stats, sink) = run(
            &sentinel,
            &[Stage::Copy, Stage::Repeat(2), Stage::Copy],
            32,
            None,
        );
        assert_eq!(
            result,
            Err(Error::OutputTooLarge {
                stage: 1,
                attempted: 18
            })
        );
        assert_eq!(result.as_ref().unwrap_err().status(), 132);
        assert_eq!((stats.started, stats.published, stats.allocated), (1, 1, 3));
        assert_eq!(stats.terminations[2], None);
        assert!(sink.as_slice().is_empty());
        clean(stats);

        // The final stage needs its input buffer, but no second pipe allocation.
        let (result, stats, sink) = run(&sentinel, &[Stage::Repeat(2)], 16, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), b"aabbccddeeffgghhii");
        assert_eq!(stats.peak, 16);
        clean(stats);
    }

    #[test]
    fn intermediate_resource_refusal_precedes_output_size_or_arithmetic_errors() {
        for (input, times) in [(&b"abcdefghi"[..], 2), (&b"ab"[..], usize::MAX)] {
            let (result, stats, sink) = run(input, &[Stage::Repeat(times), Stage::Copy], 16, None);
            assert_eq!(
                result,
                Err(Error::Launch {
                    stage: 0,
                    reason: LaunchFailure::Resources
                })
            );
            assert_eq!(result.as_ref().unwrap_err().status(), 126);
            assert_eq!((stats.started, stats.allocated, stats.peak), (0, 1, 16));
            assert!(sink.as_slice().is_empty());
            clean(stats);
        }
    }

    #[test]
    fn bounded_sink_preserves_writes_without_unbounded_work_or_pipeline_status_132() {
        let (result, stats, sink) = run(&[b'x'; 16], &[Stage::Repeat(2)], 16, None);
        assert_eq!(result, Ok(0));
        assert_eq!(sink.as_slice(), &[b'x'; 32]);
        clean(stats);
        for times in [33, usize::MAX] {
            let (result, stats, sink) = run(b"x", &[Stage::Repeat(times)], 16, None);
            assert_eq!(result, Err(Error::SinkFull { stage: 0 }));
            assert_eq!(result.as_ref().unwrap_err().status(), 1);
            assert_eq!(sink.as_slice(), &[b'x'; 32]);
            assert_eq!((stats.started, stats.allocated, stats.peak), (1, 1, 16));
            clean(stats);
        }
        let boundary = Boundary::OutputByte {
            stage: 1,
            offset: 17,
        };
        let (result, stats, sink) = run(
            b"abcdefghi",
            &[Stage::Copy, Stage::Repeat(2)],
            32,
            Some(boundary),
        );
        assert_eq!(result, Err(Error::Cancelled(boundary)));
        assert_eq!(result.as_ref().unwrap_err().status(), 130);
        assert_eq!(sink.as_slice(), b"aabbccddeeffgghhi");
        assert_eq!(stats.terminations[1], Some(Termination::Cancelled));
        clean(stats);
    }

    #[test]
    fn fixture_cancel_before_return_keeps_sink_bytes_after_all_stages_exit() {
        // The contract does not specify this late cancellation/status race.
        let (result, stats, sink) =
            run(b"kept", &[Stage::Copy; 2], 32, Some(Boundary::BeforeReturn));
        assert_eq!(result, Err(Error::Cancelled(Boundary::BeforeReturn)));
        assert_eq!(result.as_ref().unwrap_err().status(), 130);
        assert_eq!(sink.as_slice(), b"kept");
        assert_eq!(stats.started, 2);
        assert_eq!(stats.terminations[..2], [Some(Termination::Exited(0)); 2]);
        clean(stats);
    }

    #[test]
    fn cancellation_at_every_reachable_boundary_releases_retained_data() {
        let mut boundaries = vec![
            Boundary::BeforeInput,
            Boundary::AfterInput,
            Boundary::BeforeReturn,
        ];
        boundaries.extend((0..2).map(Boundary::InputByte));
        boundaries.extend([Boundary::BeforePublish(0), Boundary::AfterPublish(0)]);
        for stage in 0..2 {
            boundaries.push(Boundary::BeforeStage(stage));
            boundaries.extend((0..2).map(|offset| Boundary::OutputByte { stage, offset }));
        }
        assert_eq!(boundaries.len(), 13);
        let sentinel = *b"Az";
        for boundary in boundaries {
            let (result, stats, sink) = run(&sentinel, &[Stage::Copy; 2], 32, Some(boundary));
            assert_eq!(result, Err(Error::Cancelled(boundary)));
            assert_eq!(result.as_ref().unwrap_err().status(), 130);
            assert_eq!(sentinel, *b"Az");
            match boundary {
                Boundary::BeforePublish(stage) => assert_eq!(stats.published, stage),
                Boundary::AfterPublish(stage) => {
                    assert_eq!(stats.published, stage.checked_add(1).unwrap());
                    assert_eq!(stats.released, stage.checked_add(2).unwrap());
                }
                _ => {}
            }
            let expected: &[u8] = match boundary {
                Boundary::OutputByte {
                    stage: 1,
                    offset: 1,
                } => b"A",
                Boundary::BeforeReturn => b"Az",
                _ => b"",
            };
            assert_eq!(sink.as_slice(), expected);
            clean(stats);
        }
    }

    #[test]
    fn nonzero_exits_publish_partial_output_and_continue() {
        let sentinel = *b"safe";
        for prefix in [0, 2, 4, usize::MAX] {
            let (result, stats, sink) = run(
                &sentinel,
                &[
                    Stage::Copy,
                    Stage::ExitAfter { prefix, code: 7 },
                    Stage::Repeat(2),
                ],
                32,
                None,
            );
            let expected: &[u8] = match prefix {
                0 => b"",
                2 => b"ssaa",
                _ => b"ssaaffee",
            };
            assert_eq!(sink.as_slice(), expected);
            assert_eq!(result, Ok(0));
            assert_eq!(stats.terminations[1], Some(Termination::Exited(7)));
            assert_eq!((stats.started, stats.published, stats.allocated), (3, 2, 3));
            assert_eq!(sentinel, *b"safe");
            clean(stats);
        }
    }

    #[test]
    fn last_stage_status_preserves_termination_kind_without_pipefail() {
        for (code, expected) in [
            (0, 0),
            (4, 4),
            (125, 125),
            (126, 125),
            (127, 125),
            (130, 125),
            (300, 125),
            (-1, 125),
        ] {
            let (result, stats, sink) =
                run(b"safe", &[Stage::ExitAfter { prefix: 2, code }], 32, None);
            assert_eq!(result, Ok(expected));
            assert_eq!(sink.as_slice(), b"sa");
            assert_eq!(stats.terminations[0], Some(Termination::Exited(code)));
            clean(stats);
        }
        for (stages, expected) in [
            (&[Stage::FaultAfter(2)][..], 131),
            (&[Stage::FaultAfter(2), Stage::Copy][..], 0),
        ] {
            let (result, stats, sink) = run(b"safe", stages, 32, None);
            assert_eq!(sink.as_slice(), b"sa");
            assert_eq!(result, Ok(expected));
            assert_eq!(stats.terminations[0], Some(Termination::Faulted));
            clean(stats);
        }
    }

    #[test]
    fn launch_failure_overrides_earlier_status_and_discards_waiting_output() {
        let sentinel = *b"safe";
        for reason in [
            LaunchFailure::Rejected,
            LaunchFailure::Resources,
            LaunchFailure::Disappeared,
        ] {
            let expected_status = if reason == LaunchFailure::Disappeared {
                127
            } else {
                126
            };
            for earlier in [
                None,
                Some(Stage::Copy),
                Some(Stage::ExitAfter { prefix: 2, code: 5 }),
                Some(Stage::FaultAfter(2)),
            ] {
                let mut stages = vec![];
                stages.extend(earlier);
                let failed_stage = stages.len();
                stages.extend([Stage::RefuseLaunch(reason), Stage::Copy]);
                let (result, stats, sink) = run(&sentinel, &stages, 32, None);
                assert_eq!(
                    result,
                    Err(Error::Launch {
                        stage: failed_stage,
                        reason
                    })
                );
                assert_eq!(result.as_ref().unwrap_err().status(), expected_status);
                assert_eq!(
                    (stats.started, stats.published),
                    (failed_stage, failed_stage)
                );
                assert_eq!(stats.allocated, failed_stage.checked_add(1).unwrap());
                assert_eq!(stats.terminations[failed_stage], None);
                assert_eq!(sentinel, *b"safe");
                assert!(sink.as_slice().is_empty());
                clean(stats);

                // Cancellation is observed at a reachable boundary before launch is attempted.
                let boundary = Boundary::BeforeStage(failed_stage);
                let (result, stats, sink) = run(&sentinel, &stages, 32, Some(boundary));
                assert_eq!(result, Err(Error::Cancelled(boundary)));
                assert_eq!(result.as_ref().unwrap_err().status(), 130);
                assert_eq!(stats.started, failed_stage);
                assert!(sink.as_slice().is_empty());
                clean(stats);
            }
        }
    }

    #[test]
    fn cancellation_stops_later_stages_and_discards_exited_or_partial_output() {
        let sentinel = *b"safe";
        let boundary = Boundary::OutputByte {
            stage: 0,
            offset: 1,
        };
        let (result, stats, sink) = run(
            &sentinel,
            &[Stage::ExitAfter { prefix: 2, code: 7 }, Stage::Copy],
            32,
            Some(boundary),
        );
        assert_eq!(result, Err(Error::Cancelled(boundary)));
        assert_eq!(result.as_ref().unwrap_err().status(), 130);
        assert_eq!(stats.terminations[0], Some(Termination::Cancelled));
        assert_eq!(stats.started, 1);
        assert!(sink.as_slice().is_empty());
        clean(stats);
        let (result, stats, sink) = run(
            &sentinel,
            &[Stage::ExitAfter { prefix: 2, code: 7 }, Stage::Copy],
            32,
            Some(Boundary::BeforePublish(0)),
        );
        assert_eq!(result, Err(Error::Cancelled(Boundary::BeforePublish(0))));
        assert_eq!(result.as_ref().unwrap_err().status(), 130);
        assert_eq!(stats.terminations[0], Some(Termination::Exited(7)));
        assert_eq!((stats.started, stats.published), (1, 0));
        assert!(sink.as_slice().is_empty());
        clean(stats);

        let (result, stats, sink) =
            run(&[0; 17], &[Stage::Copy; 5], 33, Some(Boundary::BeforeInput));
        assert_eq!(result, Err(Error::Cancelled(Boundary::BeforeInput)));
        assert_eq!(result.as_ref().unwrap_err().status(), 130);
        assert_eq!(stats, Stats::default());
        assert!(sink.as_slice().is_empty());
    }
}
