//! Standalone AD9 host experiment: rustc --test tools/experiments/ad9_pipeline.rs.
//! Fixed experiment limits, not a shell, guest ABI, or streaming pipe.

use std::cell::Cell;

const BYTES: usize = 16;
const STAGES: usize = 4;
const HEAP_BYTES: usize = 32;

#[derive(Clone, Copy, Debug)]
enum Stage {
    Copy,
    Repeat(usize),
    FailAfter { prefix: usize, code: u8 },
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
    HeapBudget {
        needed: usize,
        limit: usize,
    },
    OutputOverflow(usize),
    OutputTooLarge {
        stage: usize,
        attempted: usize,
    },
    StageFailed {
        stage: usize,
        code: u8,
        partial: usize,
    },
    Cancelled(Boundary),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stats {
    live: usize,
    peak: usize,
    allocated: usize,
    released: usize,
    started: usize,
    published: usize,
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
            .expect("at most five buffers");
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
        stats.released = stats.released.checked_add(1).expect("at most five buffers");
        self.budget.stats.set(stats);
        // Box drops after this method; no retained scratch survives run's return.
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Output {
    bytes: [u8; BYTES],
    len: usize,
}

impl Output {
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
) -> Result<Output, Error> {
    if stages.len() > STAGES {
        return Err(Error::TooManyStages(stages.len()));
    }
    if input.len() > BYTES {
        return Err(Error::InputTooLarge(input.len()));
    }
    if budget.limit > HEAP_BYTES {
        return Err(Error::HeapLimitTooLarge(budget.limit));
    }
    check(cancel_at, Boundary::BeforeInput)?;
    let mut current = Buffer::new(budget)?;
    for (offset, &byte) in input.iter().enumerate() {
        check(cancel_at, Boundary::InputByte(offset))?;
        current.push(byte, 0)?;
    }
    check(cancel_at, Boundary::AfterInput)?;
    for (index, stage) in stages.iter().enumerate() {
        check(cancel_at, Boundary::BeforeStage(index))?;
        let mut stats = budget.stats.get();
        stats.started = stats.started.checked_add(1).expect("four stages");
        budget.stats.set(stats);
        let (take, repeat) = match *stage {
            Stage::Copy => (current.len, 1),
            Stage::Repeat(times) => (current.len, times),
            Stage::FailAfter { prefix, .. } => (current.len.min(prefix), 1),
        };
        let attempted = take
            .checked_mul(repeat)
            .ok_or(Error::OutputOverflow(index))?;
        if attempted > BYTES {
            return Err(Error::OutputTooLarge {
                stage: index,
                attempted,
            });
        }
        let mut next = Buffer::new(budget)?;
        for &byte in current.bytes[..take].iter() {
            for _ in 0..repeat {
                check(
                    cancel_at,
                    Boundary::OutputByte {
                        stage: index,
                        offset: next.len,
                    },
                )?;
                next.push(byte, index)?;
            }
        }
        if let Stage::FailAfter { code, .. } = *stage {
            return Err(Error::StageFailed {
                stage: index,
                code,
                partial: next.len,
            });
        }
        check(cancel_at, Boundary::BeforePublish(index))?;
        // Ownership replacement releases the previous buffer before the next stage.
        current = next;
        let mut stats = budget.stats.get();
        stats.published = stats.published.checked_add(1).expect("four stages");
        budget.stats.set(stats);
        check(cancel_at, Boundary::AfterPublish(index))?;
    }
    check(cancel_at, Boundary::BeforeReturn)?;
    Ok(Output {
        bytes: *current.bytes,
        len: current.len,
    })
}

fn run(
    input: &[u8],
    stages: &[Stage],
    heap_limit: usize,
    cancel_at: Option<Boundary>,
) -> (Result<Output, Error>, Stats) {
    let budget = Budget {
        limit: heap_limit,
        stats: Cell::new(Stats::default()),
    };
    let result = execute(input, stages, &budget, cancel_at);
    (result, budget.stats.get())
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
        let (result, stats) = run(&sentinel, &[Stage::Copy; 4], 32, None);
        assert_eq!(result.unwrap().as_slice(), b"0123456789abcdef");
        assert_eq!(sentinel, *b"0123456789abcdef");
        assert_eq!((stats.peak, stats.allocated, stats.published), (32, 5, 4));
        clean(stats);
        let (result, stats) = run(b"abc", &[Stage::Repeat(2), Stage::Repeat(2)], 32, None);
        assert_eq!(result.unwrap().as_slice(), b"aaaabbbbcccc");
        clean(stats);
        let (result, stats) = run(b"abcdefgh", &[Stage::Repeat(2)], 32, None);
        assert_eq!(result.unwrap().as_slice(), b"aabbccddeeffgghh");
        clean(stats);
    }

    #[test]
    fn empty_and_zero_stage_pipelines_are_finite() {
        for (input, stages, expected) in [
            (&b"raw"[..], &[][..], &b"raw"[..]),
            (&b""[..], &[Stage::Repeat(usize::MAX)][..], &b""[..]),
            (&b"abc"[..], &[Stage::Repeat(0)][..], &b""[..]),
        ] {
            let (result, stats) = run(input, stages, 32, None);
            assert_eq!(result.unwrap().as_slice(), expected);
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
            let (result, stats) = run(input, stages, limit, None);
            assert_eq!(result, Err(expected));
            assert_eq!(stats, Stats::default());
        }
    }

    #[test]
    fn every_allocation_budget_boundary_is_enforced_before_allocating() {
        for limit in 0..=32 {
            let (result, stats) = run(b"x", &[Stage::Copy], limit, None);
            if limit < 16 {
                assert_eq!(result, Err(Error::HeapBudget { needed: 16, limit }));
                assert_eq!(stats.allocated, 0);
            } else if limit < 32 {
                assert_eq!(result, Err(Error::HeapBudget { needed: 32, limit }));
                assert_eq!((stats.allocated, stats.peak), (1, 16));
            } else {
                assert_eq!(result.unwrap().as_slice(), b"x");
                assert_eq!(stats.peak, 32);
            }
            assert!(stats.peak <= limit);
            clean(stats);
        }
        let (result, stats) = run(b"x", &[], 16, None);
        assert_eq!(result.unwrap().as_slice(), b"x");
        assert_eq!(stats.peak, 16);
        clean(stats);
    }

    #[test]
    fn oversize_and_overflow_output_never_allocate_the_destination() {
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
            let (result, stats) = run(input, &[Stage::Repeat(times), Stage::Copy], 32, None);
            assert_eq!(result, Err(expected));
            assert_eq!(
                (stats.allocated, stats.peak, stats.started, stats.published),
                (1, 16, 1, 0)
            );
            clean(stats);
        }
    }

    #[test]
    fn cancellation_at_every_reachable_boundary_releases_retained_data() {
        let mut boundaries = vec![
            Boundary::BeforeInput,
            Boundary::AfterInput,
            Boundary::BeforeReturn,
        ];
        boundaries.extend((0..2).map(Boundary::InputByte));
        for stage in 0..2 {
            boundaries.extend([
                Boundary::BeforeStage(stage),
                Boundary::BeforePublish(stage),
                Boundary::AfterPublish(stage),
            ]);
            boundaries.extend((0..2).map(|offset| Boundary::OutputByte { stage, offset }));
        }
        assert_eq!(boundaries.len(), 15);
        let sentinel = *b"Az";
        for boundary in boundaries {
            let (result, stats) = run(&sentinel, &[Stage::Copy; 2], 32, Some(boundary));
            assert_eq!(result, Err(Error::Cancelled(boundary)));
            assert_eq!(sentinel, *b"Az");
            match boundary {
                Boundary::BeforePublish(stage) => assert_eq!(stats.published, stage),
                Boundary::AfterPublish(stage) => {
                    assert_eq!(stats.published, stage.checked_add(1).unwrap());
                    assert_eq!(stats.released, stage.checked_add(2).unwrap());
                }
                _ => {}
            }
            clean(stats);
        }
    }

    #[test]
    fn terminal_failure_discards_partial_bytes_and_never_starts_the_next_stage() {
        let sentinel = *b"safe";
        for prefix in [0, 2, 4, usize::MAX] {
            let (result, stats) = run(
                &sentinel,
                &[
                    Stage::Copy,
                    Stage::FailAfter { prefix, code: 7 },
                    Stage::Repeat(2),
                ],
                32,
                None,
            );
            assert_eq!(
                result,
                Err(Error::StageFailed {
                    stage: 1,
                    code: 7,
                    partial: prefix.min(4)
                })
            );
            assert_eq!((stats.started, stats.published, stats.allocated), (2, 1, 3));
            assert_eq!(sentinel, *b"safe");
            clean(stats);
        }
        // Cancellation at an output boundary wins over the later mock failure.
        let boundary = Boundary::OutputByte {
            stage: 0,
            offset: 1,
        };
        let (result, stats) = run(
            &sentinel,
            &[Stage::FailAfter { prefix: 2, code: 7 }],
            32,
            Some(boundary),
        );
        assert_eq!(result, Err(Error::Cancelled(boundary)));
        clean(stats);
        let (result, stats) = run(
            &sentinel,
            &[Stage::FailAfter { prefix: 2, code: 7 }],
            32,
            Some(Boundary::BeforePublish(0)),
        );
        assert_eq!(
            result,
            Err(Error::StageFailed {
                stage: 0,
                code: 7,
                partial: 2
            })
        );
        clean(stats);
    }
}
