# AD2 serial events: development emission and host recording

This is the bounded development-event implementation for [issue #33](https://github.com/AMisljenovic/templeos-rs/issues/33)
and AD2 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). `tools/scripts/guest_events.py`
implements and tests the proposed wire format below. `run_kernel.py` records decoded evidence in
its existing run manifest. Opt-in development builds emit the events listed below. The kernel,
reference, differential and focused VM gates passed on the pinned source in
[the validation report](evidence/AD2-2026-12-08.md). An independent review of the exact head found
no remaining acceptance gap, and PR #95 merged it; AD2 is complete. Its accepted limits are stated
in the sections below and in the validation report.

## Existing mechanism and planned boundary

`run_kernel.run` already gives each VM its own `serial.log` using QEMU `-serial file:...`.
It counts readiness text (`prompt` by default), injects keys with monitor `sendkey`, requests
monitor `screendump`, applies a host monotonic timeout and terminates QEMU. The kernel's
`serial::put_char` inserts CR before LF, so the decoder accepts LF and CRLF. The serial transport,
QEMU controls and deadline path are reused. `test_kernel_suite.results` currently infers outcomes from textual starts,
faults and subsequent progress; this proposal does not reinterpret that existing evidence as
assertion-based test results. The original suite has no assertions (Track G, section 1).

Live readiness now counts validated `ready` events matching the requested stage (`prompt` by
default). Once a line begins with `@TOS-EVENT`, text counts cannot satisfy readiness; malformed,
oversized or budget-limited snapshots fail closed. A partial final frame supplies no event.
Logs with no protocol marker retain the existing text matching, including replayed older kernels.
The readiness check decodes a bounded prefix of the existing log snapshot; it does not finalize
the decoder while the VM is live. Final recording remains incremental after termination below.
Host deadlines, process exit and cancellation remain independent of guest events. No guest clock
or deadline event is invented: the existing host monotonic deadline still stops an unready guest.
Bounding this decoder does not bound QEMU's serial file on disk or the existing full-log reads
for readiness, screenshots and the return value. No live event CLI or guest entry point exists.

This decoder is a data parser, not an authenticity or process-isolation boundary. Guest code can
write or forge serial events. Returned messages need escaping appropriate to any later display.
No input, command, transfer, shell, networking or execution interface is introduced. An eventual
command/transfer channel requires a separate, explicit development-profile design.

## Development emission

`run_kernel.py` builds with `--features dev-guest-events`. The kernel build script enables the
formatter only when that feature is selected and Cargo's `PROFILE` is `debug`. Release-profile
builds compile emission out even if the feature is requested; overriding debug assertions cannot
enable it. A plain kernel build without the feature retains legacy serial output. The recorded
build command includes the feature; replay retains the recorded kernel bytes.

All port access remains in `serial.rs`. Its event wrapper uses a pure allocation-free formatter,
validates fields before writing, and masks local interrupts across the whole frame. Every frame
starts with an isolating LF and ends with LF (COM1 converts both to CRLF). This prevents local
interrupt/task writers from splitting a frame on the current single active core. Multicore serial
writers will require cross-core serialization before claiming the same guarantee. Invalid fields
produce a fixed `diagnostic/error/event.invalid` record instead of an unbounded or escaped payload.
No exported HolyC ABI, generated bindings or reference sources change.

| Hook | Version-1 record | Meaning and limit |
| --- | --- | --- |
| Non-raw `cmd_line_pmt`, beside the existing `prompt` line | `diagnostic`, `info`, `prompt.task`, the task number; then `ready`, stage `prompt` | One terminal input prompt, not full boot or test acceptance. The diagnostic names which terminal prompted (I47). Debugger raw prompts are excluded. |
| `<CTRL-ALT-T>` handler, after `User` spawned the terminal | `diagnostic`, `info`, `ctrlaltt.task`, the new task's number | Which terminal the key opened, so the runner waits for that task's prompt (I47). Not proof that it prompted. |
| Before each Test.HC bundle program | `diagnostic`, `info`, `test.start`, program name | Execution is about to enter that program. |
| Bundle program returns | `test`, program name, `pass` or `fail` | `pass` means no compilation error or uncaught throw; program assertions/output remain a separate oracle. |
| Compilation error / uncaught throw | `diagnostic/error/test.compile` and/or `test ... fail` | A throw emits failure after the existing guarded call returns. A hang or terminal fault supplies no fabricated test end. |
| Rust panic handler | `diagnostic/error/kernel.panic` | Fixed bounded message alongside the existing full legacy panic text. |
| Boot-profile choice, modern or refused (I54) | `diagnostic/error/profile.modern`, `diagnostic/error/profile.invalid` | The modern profile could not start its supervisor (no `/Modern/Run.TXT` and no `/Modern/Session.ELF`, a bad image), or `Profile.TXT` was refused. Emitted before the halt's `termination.halt`. |
| Modern profile (#38, #39) | `diagnostic/error/profile.cpu`; `diagnostic/info/proc.start` and `proc.end` with the process number; `diagnostic/error/proc.deadlock`; `diagnostic/error/proc.session` | A missing CPU feature halted the modern profile; a modern process started or ended (exit, fault or cancellation), with its terminal record in the log line before `proc.end`; every process left is blocked; the session supervisor `/Modern/Session.ELF` ended once more after its 8 restarts, or a restart could not load it, and is not started again (I106). See `docs/AD6-Process-Contract.md`. |
| Modern application diagnostic (#41) | `diagnostic`, `info`/`warning`/`error`, `app.source`, `proc <pid> <path>:<line>:<column>: <text>` | An application's own claim through `diagnose`, validated and bounded to 64 a process plus one error; never evidence of how it ended. See `docs/AD7-Services.md`. |
| `qemu_exit` / HolyC `Reboot` | `diagnostic/info/termination.halt` or `termination.reboot` | Intent only, not proof that QEMU exited or reset succeeded. Host termination can have no guest event. |

Bundle names keep their existing source identity; result tokens must satisfy the 64-byte wire
grammar. Invalid or long names cannot supply a valid result and are not silently truncated into
colliding identities. No new owned values are held across HolyC callbacks/throws. Prompt and reboot
compatibility behavior follows `Compiler/CMisc.HC:127` and `Kernel/KMain.HC:122`; events are new
development evidence, not original-TempleOS behavior.

The exact-output comparator `test_kernel_diff.py` removes only parser-validated complete event
frames plus their isolating newline from its comparison view. This restores even output without
a final newline. Invalid/truncated frames stay visible as differences. Raw serial, hashes and
`run_kernel.run()` return text keep every byte. Reserved protocol-looking program output is guest
data on this unauthenticated development channel, not a security boundary.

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
| `ready` | `stage` | Guest-reported milestone; `prompt` is implemented, while `desktop` remains only a parser fixture. `modern` is emitted once the modern profile's supervisor is loaded (#38). The modern supervisor may emit other stages with `ready <stage>`; `windows` tells `test_ad11_windows.py` to start typing (#49). |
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
rustc --edition=2024 --test kernel/src/serial_events.rs -o target/test-serial-events.exe
./target/test-serial-events.exe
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

The original 23 decoder tests remain, with lifecycle and comparison fixtures added. The formatter
has pure Rust tests runnable without a VM. Runner fixtures exercise actual key injection with
legacy, structured and incomplete readiness. Exact gate results are recorded in the PR and issue #33.
The extra release-image link check fails with unresolved `hc_put_hex_u64/u32/u16/u8`, `hc_put_chars`
and `hc_put_str`; an archived clean build of the pinned main base reproduces the same failure (exit 101).
The build-script guard was separately executed with debug+feature, release+feature and debug
without feature, enabling emission only in the first case. No working release image is claimed.
Host gates run only outside an active TCG timing reservation. Self-review
covers bounds, framing, data-only handling, original outcome preservation and connected control
code; independent opposite-profile review is required on the integration PR's exact head.

AD1 prerequisite PR #69 is merged (merge commit `424c4f82c2e2acbe792ef2b53544de321307f291`).
The host decoder PR #82 and recording PR #88 are merged. The VM-tested source is
`4db1046046a7d1930f2cb24f5f7a05e27bb354a4`, rebased onto main
`639db762ccd594e5c02309b2a6ebea883b4a0aa9`. All four required commands below passed; the reference,
differential and smoke commands used the supported `TOS_QEMU_ARGS='-accel whpx'` setup.
The matrix kept its own TCG/WHPX options and unchanged deadlines. Exact run IDs, source/build
hashes, profile on/off proof, input/screenshot/deadline evidence and limitations are retained in
[the report](evidence/AD2-2026-12-08.md) and [JSON evidence](evidence/AD2-2026-12-08.json).

```powershell
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
py -I tools/scripts/test_kernel_diff.py
py -I tools/scripts/run_kernel.py
```

The VM lease was released with QEMU count zero after the runs. Fresh coordinator-owned review
of the pushed head remains required; AD2 stays unchecked and issue #33 remains open.
