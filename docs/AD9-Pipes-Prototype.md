# AD9 bounded sequential pipeline host experiment

Status: independent preparation for [#45](https://github.com/AMisljenovic/templeos-rs/issues/45),
at the **dependency-wait** checkpoint. The source is
[`tools/experiments/ad9_pipeline.rs`](../tools/experiments/ad9_pipeline.rs).
It is compiled directly with installed Rust; it is not registered in Cargo,
`klib`, or the kernel. There was no existing standalone Rust experiment directory
on the inspected merged baseline, `b1cd65a876f4d3b2c84c4330d196d03c49bbb628`.

[Agent-Desktop-Plan.md, AD9](Agent-Desktop-Plan.md#phase-10-tools-and-desktop)
explicitly permits initially bounded sequential pipelines. This experiment
exercises that algorithm without selecting a shell or guest process interface.
It does not complete AD9, #45, or any prerequisite. No original HolyC function
is reimplemented; compatibility behavior and the HolyC REPL are unchanged.

## Inputs and limits

The private `run` function takes borrowed bytes, a borrowed list of mock stages,
a retained heap payload budget, and an optional simulated cancellation boundary.
It returns either a fixed-size result or a typed error, together with counters.
The stages are byte copy, repeat each input byte a specified number of times,
and emit a bounded prefix followed by a specified mock failure code. No command
string, subprocess, filesystem, network, guest callback, or untrusted executable
is involved. Bytes are opaque, with no text encoding or command semantics.

The demonstration limits are **host experiment limits, not accepted runtime
limits**:

| Resource | Limit and charging rule |
|---|---|
| Initial input | 16 bytes; larger input is rejected before any allocation |
| Each stage's output | 16 bytes; size and multiplication overflow are checked before allocating the destination |
| Stages | 4; a fifth stage is rejected before input is copied |
| Retained heap payload | At most 32 bytes, two `Box<[u8; 16]>` buffers; each allocation charges all 16 bytes, even for empty output |
| Result | One inline 16-byte array with a length; present only on success |

The supplied heap budget may be 0 through 32; a larger budget is rejected. The
payload count excludes allocator metadata, caller-owned input and descriptors,
test harness allocations, and fixed stack/result storage. It is not a measurement
of process RSS or allocator overhead. Actual host allocator exhaustion can still
abort through `Box::new`; this model proves budget rejection, not OOM recovery.
Production allocation policy remains unsettled. All size and counter arithmetic
is checked; internal counter assertions rely on the four-stage/two-buffer bounds.

## Sequential execution, publication and cleanup

Metadata validation precedes cancellation and input allocation. The input is
copied once into a charged buffer. Each stage preflights its output length,
allocates one charged destination, and produces bytes while retaining its input.
A completed stage replaces the current buffer, dropping its predecessor before
the next stage begins. There is no queue of prior outputs or stage results.
Zero stages return the input; zero repetitions produce empty output. Empty input
with even `usize::MAX` repetitions performs no repetition loop.

Cancellation is simulated before input allocation, before each input byte, after
input copying, before each stage, before each output byte, immediately before
and after stage publication, and before returning the final result. Publication
here means only an internal ownership replacement; it has no external side
effect. A cancellation after publication still discards the pipeline result.
This is synchronous polling at finite mock operations, not asynchronous process
interruption or a real cancellation token.

The first reached error wins. Oversize and heap budget errors precede destination
production. A mock failure reports its zero-based stage, code, and number of
partial bytes, then stops subsequent stages. Those partial bytes are discarded,
as are previously published intermediate results. A cancellation reached during
production wins over a later mock failure; failure precedes the publication
boundary, so a cancellation scheduled only there cannot mask it. No partial
output is returned on any error. Borrowed caller data is never mutated.

RAII drops both scratch buffers on every normal return/error path. Counters are
sampled after those drops, including allocation/release counts and peak/live
payload bytes. Releasing allocations is not secure erasure of freed memory.

## Host validation evidence

Executed on 2026-12-08 with installed `rustc 1.100.1 (20ddd0171 2026-11-25)`
and `rustfmt 1.11.0-stable`. No `tcg-timing.active` marker was found in the main
checkout or coordinator tree before host compilation. No VM or reference-machine
boot and no timed measurement was performed.

From this worktree, with the installed Rust binaries on PATH:

```text
rustc --edition 2021 --test tools/experiments/ad9_pipeline.rs -o target/ad9-pipeline-tests.exe
./target/ad9-pipeline-tests.exe --nocapture
rustfmt --edition 2021 --check tools/experiments/ad9_pipeline.rs
git diff --check
```

All seven host tests passed. Assertions observed these exact resource results:

- A 16-byte input through four copy stages returned identical bytes, published
  four stages, allocated/released five buffers, and peaked at 32 payload bytes.
- Eight bytes expanded twofold produced exactly 16 bytes. Nine expanded twofold
  were rejected with attempted length 18; only the 16-byte input buffer was
  allocated. Multiplication by `usize::MAX` on two bytes returned overflow.
- All 33 budgets from 0 through 32 were exercised: below 16 no allocation was
  admitted; 16 through 31 admitted only input and rejected the destination;
  exactly 32 completed a copy stage. A zero-stage result required only 16.
- All 15 reachable cancellation boundaries in a two-byte/two-copy-stage fixture
  returned the exact cancellation location, including both sides of publication.
- Failure after 0, 2, 4, or `usize::MAX` requested prefix bytes reported actual
  partial lengths 0, 2, 4, and 4. The next stage never started; the prior stage's
  data and partial output were released. Sentinel inputs stayed unchanged.
- All success/error paths checked by the tests ended with zero live scratch
  payload and matching allocation/release counts. Oversize input/stage metadata
  allocated nothing. Empty-input and zero-stage cases also passed.

Formatting, diff whitespace, and byte-level LF/no-CR checks passed for the two
owned files. Direct code review and simplification checked ownership transitions,
checked arithmetic, bounded loops, error precedence, and publication boundaries.
An independent opposite-profile review is coordinator-owned and remains pending.
No unsafe code, firmware/disk parser, or JIT was changed, so no security-review
gate applies. Workspace Cargo, kernel, compatibility, and VM gates were not run:
this unregistered host file changes none of their code and makes no acceptance
claim for them. No dependencies or toolchains were installed.

## Dependency checkpoint

Do not wire this model to pending PR #104's grammar/stream proposal, PR #106's
commands, unpublished policy modules, or any guest process interface. The
following remain required before product integration or #45 acceptance:

1. [#44](https://github.com/AMisljenovic/templeos-rs/issues/44) must deliver a
   reviewed, accepted shell/stream contract merged to main. A preparation PR
   merge or issue closure alone does not establish this contract. Reconcile
   pipeline parsing, standard streams, failure/exit status, redirection, and
   cancellation with that accepted contract before adapting this model.
2. Phase 9 process/loader services (AD6/AD7) must provide the accepted handles,
   lifecycle, standard streams, isolation, and interruption/cleanup semantics.
   Decide real stream ownership, allocation limits and allocation-failure policy
   there, rather than promoting these fixture constants or mock errors to an ABI.
3. Rebase on the integrated contracts and add guest command/stream integration
   with malformed/oversize input, failure, cancellation and retained-resource
   evidence. Validate useful command pipelines in the guest under the protected
   process boundary. The model does not execute the plan's `cat | grep | sort |
   uniq` example.
4. Any future streaming or unbounded pipeline requires a separate bounded
   backpressure design and proof that cancellation releases blocked readers and
   writers. This sequential model has no blocked participants, concurrent I/O,
   streaming, or backpressure evidence.

Only this document records the preparation slice; shared roadmap checkboxes,
phase summaries, and the coordinator ledger remain unchanged. Resume after
accepted prerequisites integrate; do not merge this slice as full-issue completion.
