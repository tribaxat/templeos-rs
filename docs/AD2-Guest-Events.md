# AD2 proposed serial events: host recording

This is a host-only preparatory slice of [issue #33](https://github.com/AMisljenovic/templeos-rs/issues/33)
and AD2 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). `tools/scripts/guest_events.py`
implements and tests the proposed wire format below. `run_kernel.py` records decoded evidence in
its existing run manifest. No guest emits these events yet. AD2 remains incomplete. The host
fixtures are not boot or compatibility evidence.

## Existing mechanism and planned boundary

`run_kernel.run` already gives each VM its own `serial.log` using QEMU `-serial file:...`.
It counts readiness text (`prompt` by default), injects keys with monitor `sendkey`, requests
monitor `screendump`, applies a host monotonic timeout and terminates QEMU. The kernel's
`serial::put_char` inserts CR before LF, so the decoder accepts LF and CRLF. None of those
paths change here. `test_kernel_suite.results` currently infers outcomes from textual starts,
faults and subsequent progress; this proposal does not reinterpret that existing evidence as
assertion-based test results. The original suite has no assertions (Track G, section 1).

After protocol review and resource clearance, guest emission must define exact milestones and
test outcome semantics, serialize whole records against concurrent serial writers, and preserve
existing compatibility logs. Any later live readiness integration must match an explicit stage
and must not claim successful completion from malformed, oversized, truncated or budget-limited
evidence, or from a missing expected event. An ordinary polling read with no new bytes is not EOF;
call `finish()` only when serial capture has ended. Host deadlines, process exit and cancellation
remain independent of guest events. The runner must still enforce termination when decoding stops
at a budget. Current integration only records evidence after termination, as described below.
Bounding this decoder does not bound QEMU's serial file on disk or the existing full-log reads
for readiness, screenshots and the return value. No live event CLI or guest entry point exists.

This decoder is a data parser, not an authenticity or process-isolation boundary. Guest code can
write or forge serial events. Returned messages need escaping appropriate to any later display.
No input, command, transfer, shell, networking or execution interface is introduced. An eventual
command/transfer channel requires a separate, explicit development-profile design.

## Proposed version 1 wire format

Each record starts at the beginning of a physical line. Fields are separated by one ASCII TAB
(byte 9); the record ends with LF (byte 10), optionally preceded by one CR (byte 13).
The examples show TAB as `<TAB>` for readability:

```text
@TOS-EVENT<TAB>1<TAB>ready<TAB>desktop
@TOS-EVENT<TAB>1<TAB>diagnostic<TAB>warning<TAB>boot.slow<TAB>Still waiting: 2 tasks
@TOS-EVENT<TAB>1<TAB>test<TAB>mem.copy<TAB>pass
```

The literal first two fields are `@TOS-EVENT` and `1`. Unknown versions, kinds, field counts
and values are rejected, with no fallback to text matching. There is no whitespace trimming,
quoting, escaping, JSON or extension field. LF always ends a record, even inside intended
message text. An emitter must reject or sanitize delimiters before writing a message.

| Kind | Remaining fields | Meaning |
| --- | --- | --- |
| `ready` | `stage` | Guest-reported milestone; `desktop` in fixtures is a proposed stage, not an implemented hook. |
| `diagnostic` | `level`, `code`, `message` | `level` is `info`, `warning` or `error`; code identifies a diagnostic. |
| `test` | `name`, `outcome` | Explicit guest-reported result: `pass`, `fail` or `skip`. No suite completion is implied. |

Stage, code and test name are 1 to 64 ASCII bytes from `A-Z a-z 0-9 _ . : -` without spaces.
Message is 1 to 512 printable ASCII bytes (32 to 126), including spaces. Control bytes, TAB,
non-ASCII text and embedded CR are invalid field contents. A trailing CR belongs to CRLF framing.
Names and messages are data, never filenames or executable instructions. The small ASCII format
avoids a new dependency and a general-purpose nested payload parser at this boundary.

## Decoder and resource contract

`Decoder.feed(bytes)` returns a list of dictionaries in wire order, each with integer `version: 1`,
`kind` and the named fields in the table. Feed an arbitrary split, including inside a marker or
CRLF. Empty chunks do nothing. Other argument types raise `TypeError` before consuming input.
Duplicates are preserved. The decoder neither deduplicates readiness nor aggregates test results.

| Budget per decoder / VM | Bound |
| --- | --- |
| Physical line bytes before LF, including optional CR | 1,024 |
| Total serial bytes consumed, including noise and delimiters | 1,048,576; reaching exactly this size reports `limit: bytes`, even at EOF with nothing dropped. |
| Physical LF-terminated lines, including ignored and malformed lines | 16,384 |
| Emitted events across all feed calls | 4,096 |
| Retained partial input | At most one 1,024-byte line |

An oversized line is counted once as soon as it exceeds its bound, discarded through its LF,
and never scanned for embedded markers. The next line can supply an event. A complete line
starting with `@TOS-EVENT` that fails schema validation increments `malformed_lines`; other
complete lines increment `ignored_lines`. No rejected payload or per-line error list is retained.
`bytes_seen`, `lines_seen`, `events_seen`, `oversized_lines` and `truncated_lines` are also exposed.

Reaching a byte, line or event budget sets `limit` to `bytes`, `lines` or `events`, respectively,
clears pending input and permanently stops consuming that stream. A valid event ending exactly
at a limit can be returned, but `limit` still indicates incomplete evidence; saturation is
conservative even if the stream happens to end there. Event budget takes precedence over line
budget, then byte budget when they coincide. Further feeds return an empty list without changing
counters. Thus even a single huge caller-owned chunk cannot create an unbounded result list or
an unbounded copy inside the decoder. The caller must also bound its read chunks and any storage
or rendering of returned events; the decoder does not retain previously returned event lists.

`finish()` closes the decoder and discards an unterminated final line, counting it as truncated.
It never promotes an EOF fragment to readiness or a result. An oversized EOF fragment counts as
both oversized and truncated. A resource limit already reports discarded pending input through
`limit`. Repeated finish calls are harmless; feeds after finish raise `ValueError`.

## Additive run manifest record

`run_kernel.record_guest_events` records evidence in `run.json` under `guest_events`, immediately
before the existing final manifest write. It runs after QEMU has exited or has been stopped, on
both the normal and exception paths, including failures before launch. It opens this run's
`serial.log` at offset zero, reads blocks of at most 4,096 bytes and feeds the actual decoder.
It stops at EOF or a decoder budget, then calls `finish()`. Bytes read by this new path never
exceed 1,048,576. No second serial channel, live polling state or artifact directory is introduced.
Replays decode their own newly captured serial file; prior decoded evidence is not copied.

| Field under `guest_events` | Recorded value |
| --- | --- |
| `schema` | Integer `1`, the host record schema (separate from each wire event's version). |
| `serial_present` | `true` once opened, `false` if absent, `null` if recording failed before presence was determined. |
| `events` | Validated event dictionaries in wire order, at most 4,096; possibly partial on recording failure. |
| `counters` | Decoder `bytes_seen`, `lines_seen`, `events_seen`, `ignored_lines`, `malformed_lines`, `oversized_lines`, `truncated_lines`; `null` if decoder initialization or finalization failed. |
| `limit` | `null`, `bytes`, `lines` or `events`, as defined above. |
| `error` | `null` or a recording exception description limited to 512 characters. |

Missing serial and empty/no-event legacy serial are different records. Neither implies readiness
or test acceptance. There is no `accepted`, `done` or derived suite outcome. A guest `test pass`,
QEMU exit code zero, absent events or clean parser counters alone do not establish acceptance.
The existing `result`, return text, raw serial bytes/hash, timeout/control behavior and original
raised exception remain independent of this metadata. Malformed/oversized/truncated input and
budget exhaustion remain visible even when the existing runner returns normally.

Ordinary recording exceptions from opening/reading serial, constructing/feeding the decoder or
finalizing counters are retained as `error` without replacing the primary run outcome. Partial
events/counters are diagnostic only when `error` is present. A read error can leave an incomplete
line counted as truncated at finalization. Existing manifest-write failures still follow the
existing runner behavior; this change does not add a second persistence path or suppress failure
to write `run.json`. A `finally` block still attempts the final manifest write if decoding is
interrupted, retaining the already determined run result. The interruption then propagates rather
than becoming a recording diagnostic.

## Validation and dependency checkpoint

Exact runnable host gate from repository root:

```powershell
py -I tools/scripts/test_guest_events.py
py -I tools/scripts/test_run_kernel.py
py -I -m py_compile tools/scripts/guest_events.py tools/scripts/test_guest_events.py tools/scripts/run_kernel.py tools/scripts/test_run_kernel.py
```

The standard-library tests use literal wire fixtures against the actual parser, every two-chunk
split of the mixed serial fixture, one-byte chunks, both newline styles, truncation, malformed
schemas and bytes, field boundaries, oversized-line recovery, spoof-like ordinary text, duplicates,
and byte/line/event saturation across calls. A traced-memory check supplies an already allocated
8 MiB chunk and requires decoder peak allocations below 256 KiB when dropping noise. A separate
event-flood test checks the single-call output count. These are bounded host tests without QEMU,
Rust builds, original assets, external services or dependencies. The runner suite exercises the
actual `run()`/final manifest path with fake QEMU processes and disposable replay inputs, including
fragmented events across file reads, all parser limits, legacy serial, failed launch, timeout,
control errors, nonzero exits, missing logs and recording failures. Instrumented serial reads
verify the chunk and total-byte bounds and partial evidence retention after a read error.

Host validation on 2026-12-08 passed all 23 unchanged parser tests and 25 runner tests (26
discovered, one extracted-tree test skipped because local source assets are absent). Syntax
compilation and whitespace checks passed. Exact evidence is recorded in the PR and issue #33.
Host gates run only outside an active TCG timing reservation. Self-review
covers bounds, framing, data-only handling, original outcome preservation and connected control
code; independent opposite-profile review is required on the integration PR's exact head.

AD1 prerequisite PR #69 is merged (merge commit `424c4f82c2e2acbe792ef2b53544de321307f291`).
The host decoder PR #82 is merged and approved. This recording slice starts from `origin/main`
at `2595045787d30684afa2b50486089cb03aa45177`. The remaining checkpoint is opposite-profile review
of the recording integration's exact head, guest milestone/result semantics and resource/shared-file
ownership clearance before guest emission or live event-driven runner behavior.
No full AD2 acceptance, guest behavior, QEMU compatibility gate or Rust gate is claimed.
