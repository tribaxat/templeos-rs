# AD9 bounded sequential pipeline host experiment

Status: independent preparation for [#45](https://github.com/AMisljenovic/templeos-rs/issues/45),
at the **dependency-wait** checkpoint. The source is
[`tools/experiments/ad9_pipeline.rs`](../tools/experiments/ad9_pipeline.rs).
It is compiled directly with installed Rust; it is not registered in Cargo,
`klib`, or the kernel. The branch includes main through
`0d176ad5ad40d856a1fd32223343b6715287159f`, including the accepted
[#44 shell contract](AD9-Shell-Contract.md). The originally assigned experiment
path is retained; no AD5 prototype interface is consumed.

[Agent-Desktop-Plan.md, AD9](Agent-Desktop-Plan.md#phase-10-tools-and-desktop)
explicitly permits initially bounded sequential pipelines. This experiment
exercises that algorithm without selecting a shell or guest process interface.
It does not complete AD9, #45, or any prerequisite. No original HolyC function
is reimplemented; compatibility behavior and the HolyC REPL are unchanged.

## Inputs and limits

The private `run` function takes borrowed bytes, a borrowed list of mock stages,
a retained heap payload budget, and an optional simulated cancellation boundary.
It returns a status or typed error, resource counters, and a separate fixed-size
sink containing every final-stage byte successfully written, including on error.
The stages are byte copy, repeat each input byte a specified number of times,
emit a bounded prefix followed by a normal exit or fault, and refuse launch
with a typed reason. No command string, subprocess, filesystem, network, guest
callback, or untrusted executable
is involved. Bytes are opaque, with no text encoding or command semantics.

The demonstration limits are **host experiment limits, not accepted runtime
limits**:

| Resource | Limit and charging rule |
|---|---|
| Initial input | 16 bytes; larger input is rejected before any allocation |
| Output collected for a following stage | 16 bytes; pipe allocation is checked before size and multiplication overflow; rejected before any collected bytes are produced |
| Stages | 4; a fifth stage is rejected before input is copied |
| Retained heap payload | At most 32 bytes, two `Box<[u8; 16]>` buffers; each allocation charges all 16 bytes, even for empty output |
| Final-stage sink | An inline 32-byte fixture sink, separate from pipe storage; bytes already written survive an error or cancellation |

The supplied heap budget may be 0 through 32; a larger budget is rejected. The
payload count excludes allocator metadata, caller-owned input and descriptors,
test harness allocations, and fixed stack/sink storage. It is not a measurement
of process RSS or allocator overhead. Actual host allocator exhaustion can still
abort through `Box::new`; this model proves budget rejection, not OOM recovery.
Production allocation policy remains unsettled. All size and counter arithmetic
is checked; internal counter assertions rely on the four-stage/two-buffer bounds.
The sink is a separate test double for a terminal or redirection, not a pipe.
At its own 32-byte capacity a further write fails with `SinkFull` (fixture write
error status 1, never pipeline status 132), preserving all 32 written bytes.
Even a final-stage `usize::MAX` repetition therefore stops within 33 write
attempts. This fixture capacity/status does not select a guest sink policy;
real commands and stream services must define and test actual write failures.

## Sequential execution, publication and cleanup

An already requested cancellation precedes metadata validation. The input is
copied once into a charged buffer. Each intermediate stage allocates one charged
pipe destination before preflighting its output length, then produces bytes
while retaining its input. A completed intermediate stage replaces the current
buffer, dropping its predecessor before the next stage begins. The last stage
writes directly to the sink; it allocates no pipe output buffer and is exempt
from the 16-byte collected-output limit. There is no queue of prior outputs.
Zero stages return the input; zero repetitions produce empty output. Empty input
with even `usize::MAX` repetitions performs no repetition loop.

Cancellation is simulated before input allocation, before each input byte, after
input copying, before each stage, before each output byte, immediately before
and after intermediate-stage publication, and before returning status. Publication
here means only an internal pipe-buffer ownership replacement. A cancellation
discards retained pipe data, while final bytes already written to the sink stay.
This is synchronous polling at finite mock operations, not asynchronous process
interruption or a real cancellation token.

The contract does not specify the race between cancellation arriving after every
stage has exited and the shell reporting completion. `BeforeReturn` is an
explicit fixture boundary for that unspecified case: this model reports 130,
keeps the stages' exit records, and preserves the complete sink output. It is
not a claimed shell policy or an accepted resolution of that race.

Normal exits, including nonzero exits, and faults publish the bytes produced
before termination and let later stages run. The last stage determines the
ordinary status; there is no `pipefail`. Fixed-size per-stage termination records
preserve raw exit codes and distinguish faults from cancellation. Command exit
codes outside 0 through 125 map to 125, including a command exiting with 130;
only an actual cancellation produces cancellation status 130. A last-stage fault
maps to 131. Zero mock stages are an identity experiment with status 0, not the
contract's empty command line (which leaves the previous shell status unchanged).

Launch refusal stops the pipeline: loader rejection or resource refusal maps to
126, and a file disappearing after resolution maps to 127. The typed error
identifies the zero-based stage and reason; the refused stage and every later
stage remain unstarted. Output waiting for that stage is discarded along with
all intermediate scratch data. A scratch destination budget refusal is a launch
resource refusal, not an output overflow. Failure to allocate the initial input
copy is also a resource error (126), but is fixture setup rather than a guest
stage launch. An earlier stage's normal exit or fault cannot override a launch
failure. Cancellation observed at the reachable boundary before a launch
attempt wins with 130. Requests arriving after a refusal are not simulated;
no test claims to establish their ordering using an unreachable boundary.

Oversize mock metadata maps to 2. Only intermediate-stage output length and
multiplication overflow map to 132 and prevent later stages. Pipe resource
refusal wins with 126 when both allocation and output size would fail. Since
these mock stages have known output lengths, oversize output is rejected after
destination allocation but before simulated start or collected-byte production,
rather than running and then cancelling a real producer. This is early host
rejection evidence, not proof of runtime write rejection or process cancellation.
Retained pipe bytes are never exposed as sink output on error. Final-stage
bytes are written incrementally and remain in the returned sink even if a later
write fails or cancellation occurs. Borrowed caller data is never mutated.

RAII drops both scratch buffers on every normal return/error path. Counters are
sampled after those drops, including allocation/release counts and peak/live
payload bytes. Releasing allocations is not secure erasure of freed memory.

## Merged contract coverage and remaining service boundary

This model follows the accepted contract's sequential launch-failure, status,
and collected-output disposal policies. It retains the smaller 16-byte,
four-stage fixture limits instead of treating them as the contract's proposed
1 MiB/eight-stage runtime limits. No defect in the merged contract was identified
during this reconciliation; its proposed numeric/timing limits still need the
service measurements described there.

The contract requires one `shell: <name>: <reason>` diagnostic naming the stage.
The model preserves stage and reason, plus raw exit/termination data for status
diagnostics, but has no command names or stderr and does not render diagnostics.
That presentation belongs to shell integration. Resolution of every stage before
launch, redirection opens/closes, retained file/stderr side effects, terminal I/O,
and real process handles are not modeled. Launch refusal is a mock post-resolution
outcome, not a command lookup implementation or an AD7 service interface.

In streaming mode the contract requires a refused later launch to cancel every
still-running earlier stage and wait until they end, preserving status 126/127
unless cancellation arrived first. **Streaming cancellation is not modeled or
tested here.** Sequential stages have already ended before the next launch, so
there are no active predecessors to cancel or wait for. Adding a fake streaming
mode would not prove blocked-reader/writer release, backpressure, grace-period
termination, redirection cleanup, or the prompt's timing bound. Those remain
service/guest acceptance checkpoints, as do real asynchronous cancellation races.

## Host validation evidence

Executed on 2026-12-08 with installed `rustc 1.100.1 (20ddd0171 2026-11-25)`
and `rustfmt 1.11.0-stable`. No `tcg-timing.active` marker was found in the main
checkout or coordinator tree before host compilation. No VM or reference-machine
boot and no timed measurement was performed.

From this worktree, with the installed Rust binaries on PATH:

```text
rustc --edition 2021 --test tools/experiments/ad9_pipeline.rs -D warnings -o target/ad9-pipeline-tests.exe
./target/ad9-pipeline-tests.exe --nocapture
rustfmt --edition 2021 --check tools/experiments/ad9_pipeline.rs
clippy-driver --edition 2021 --test tools/experiments/ad9_pipeline.rs --emit=metadata -D warnings -o target/ad9-pipeline-clippy.rmeta
cargo fmt --all -- --check
git diff --check
```

All fourteen host tests passed after the final-sink repair. Assertions observed
these exact resource results:

- A 16-byte input through four copy stages returned identical bytes, published
  three intermediate stages, allocated/released four buffers, and peaked at
  32 heap payload bytes. The final stage wrote directly to the sink.
- Nine bytes expanded twofold as a single or final stage produced 18 sink bytes
  with status 0. The same expansion in a middle stage returned 132, started no
  subsequent stage, and left the sink empty. A single final stage needed only
  the 16-byte input allocation, even with 18 bytes of output.
- An intermediate-stage 18-byte result or multiplication overflow with only a
  16-byte heap budget returned launch refusal 126. With a 32-byte budget, pipe
  allocation succeeded before the size/overflow check returned 132. No bytes
  were produced and all allocations were released.
- Exactly 32 final bytes fit the sink. A 33rd write or `usize::MAX` final
  repetition returned `SinkFull`/1 with all 32 earlier bytes retained. A cancel
  before final byte 18 retained the 17 bytes already written and returned 130.
- All 33 budgets from 0 through 32 were exercised: below 16 no allocation was
  admitted; 16 through 31 admitted only input and rejected the destination;
  exactly 32 completed the two-copy-stage pipeline. A zero-stage identity and
  a single final-stage copy required only 16.
- All 13 reachable cancellation boundaries in a two-byte/two-copy-stage fixture
  returned the exact cancellation location, including both sides of intermediate
  publication. Final publication boundaries do not exist. Sink prefixes survived
  cancellation, and retained pipe buffers were released.
- Nonzero exits after 0, 2, 4, or `usize::MAX` requested prefix bytes passed
  actual lengths 0, 2, 4, and 4 to a later stage; its status 0 won. A fault's
  bytes also reached the next stage. Last-stage faults returned 131; normal exit
  codes 126, 127, 130, 300 and -1 returned 125 without losing their raw codes.
- All three launch refusals were tested at the first stage and after success,
  nonzero exit and fault. Status 126/127 won over earlier statuses; no refused or
  subsequent stage started. Cancellation observed immediately before the launch
  attempt returned 130. All waiting pipe bytes were released, with no sink
  output. Sentinel inputs stayed unchanged.
- Cancellation while producing partial output recorded a cancelled stage and
  stopped later launches. Cancellation after a stage exited but before buffer
  publication kept its exit record and returned 130 with no output. An already
  requested cancellation also won over invalid metadata without allocating.
  At the unspecified late `BeforeReturn` boundary, both stages retained their
  normal exit records, status was 130, and the complete sink output stayed.
- All success/error paths checked by the tests ended with zero live scratch
  payload and matching allocation/release counts. Oversize input/stage metadata
  allocated nothing. Empty-input and zero-stage cases also passed.

Formatting, diff whitespace, and byte-level LF/no-CR checks passed for the two
owned files. Direct code review and simplification checked ownership transitions,
checked arithmetic, bounded loops, error precedence, and publication boundaries.
Review findings PR115-F1 (final output), PR115-F4 (check order), PR115-F3
(unreachable cancellation test), and PR115-F5 (late cancellation documentation)
are addressed in this slice; the fresh recheck is coordinator-owned. PR115-F2
(shared Layout/Commands/README) remains coordinator-owned, with no shared-file
edits in this repair.
No unsafe code, firmware/disk parser, or JIT was changed, so no security-review
gate applies. The requested repair gates (direct tests, rustfmt, direct Clippy,
and workspace formatting) passed. Workspace Clippy and default-member tests also
passed before this repair on head `26f2a53`; they were not rerun because the
unregistered experiment changes no crate code. That Cargo run's existing
original-dependent tests self-skipped
because this worktree has no extracted tree/ISO; corpus, differential and original
layout/reference equivalence are therefore not established by that run. Its
output is in the ignored local `target/ad9-workspace-tests.log`. No reference
assets were copied or changed. This file is unregistered, so its direct Rust
tests and direct Clippy invocation above are the feature evidence. No kernel or
VM acceptance is claimed. No dependencies or toolchains were installed.

## Dependency checkpoint

The #44 contract is merged and its modeled policies have been reconciled. Do not
consume pending PR #106's commands, unpublished policy modules, or unaccepted
guest process interfaces. The following still gate product integration and #45
acceptance:

1. Implement the #44 parser/expander and diagnostic presentation with the selected
   application language. Run its vectors; this byte/stage model does not parse
   commands or establish that the whole shell contract is implemented.
2. Phase 9 process/loader services (AD6/AD7, including #41) and #43 storage must
   provide the accepted handles, lifecycle, standard streams, isolation, and
   interruption/cleanup semantics.
   Decide real stream ownership, allocation limits and allocation-failure policy
   there, rather than promoting these fixture constants or mock errors to an ABI.
3. Update onto the integrated service contracts and add guest command/stream
   integration with malformed/oversize input, failure, cancellation and retained-resource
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
