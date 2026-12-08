# AD14 model contract: provider-neutral preparation

This is a bounded, documentation-only preparation slice for [issue #56](https://github.com/AMisljenovic/templeos-rs/issues/56) and AD14 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). It defines what any future model adapter must accept, emit and refuse. It does not choose a provider, freeze a provider API, add code, add a dependency, store a credential or call a model service. AD14 remains incomplete. Every fixture below is **unexecuted**: no harness exists yet. The remote-build half of AD14 is outside this document.

## Unresolved prerequisites

The contract below must not be implemented as a guest service until these are settled. Each one is a blocker, not a default chosen here.

| ID | Prerequisite | Owner | State on 2026-12-08 |
|---|---|---|---|
| P1 | Authenticated HTTPS client: TLS, certificate and hostname validation, trusted time and entropy | AD13-tls, [issue #55](https://github.com/AMisljenovic/templeos-rs/issues/55) | Open; no accepted implementation on `main`. This contract assumes nothing about TLS success. |
| P2 | Provider selection, from current official documentation, recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md) | AD14 | Not chosen |
| P3 | How a credential enters the guest, where it lives and how it is protected at rest | AD14 with AD6 and AD8 | Not designed; see "Credentials" |
| P4 | Process and service host for the adapter, and the representation of requests and events across that boundary (Rust types, IPC messages or another ABI) | AD6, AD7, AD15 | Not designed. The field lists below are logical, not a guest ABI. |
| P5 | Monotonic clock available to modern-profile processes | AD6 | The compatibility kernel has an HPET tick (`kernel/src/timer.rs`, `hpet`, `jiffies`); no modern-profile clock service exists. |
| P6 | Durable storage for a persisted session counter and any stored credential | AD8, phase 7 | Storage is the volatile RAM disk (`kernel/src/ramdisk.rs`). |
| P7 | Tool-call and structured-output representation for the agent runtime | AD15 | Out of scope; version 1 carries text only. |

## Roles

- **Caller**: the future agent runtime (AD15). It builds a request, consumes events and may cancel.
- **Adapter**: one provider-specific translator. It validates the request, obtains the credential, frames the provider's wire format over the transport, and maps every provider signal onto the events and terminal states below. Provider framing (for example server-sent events or chunked JSON) stays inside the adapter.
- **Credential provider**: resolves an opaque credential reference to a secret only for the adapter, at send time.
- **Transport**: the AD13 HTTPS client (P1). The adapter treats every byte it returns as untrusted input.

The caller never sees provider framing, HTTP headers or the secret. Model output is data, never authority (AD16).

## Request

A request is validated in full before any transport is opened. A validation failure ends as `failed` with class `invalid_request` and `request_sent: no`.

| Field | Rule |
|---|---|
| `request_id` | `<session>/<seq>`. `session` is 1 to 32 bytes of `a-z 0-9 -`, chosen by the caller. `seq` is a decimal `u64` without leading zeros, strictly greater than every earlier `seq` the adapter instance accepted for that session. A reused or lower `seq` is rejected. No entropy is needed. Uniqueness across reboot needs a persisted counter (P6); until then a session name must not be reused after reboot. |
| `model` | 1 to 128 bytes of `A-Z a-z 0-9 . _ : / -`. Opaque to the contract; meaning belongs to the adapter. |
| `messages` | 1 to 512 entries. Each has `role` (`system`, `user` or `assistant`) and `text`, valid UTF-8 of 1 to 262,144 bytes. At most one `system` entry, and only first. |
| Total input | Sum of all `text` bytes at most 1,048,576. |
| `max_output_bytes` | 1 to 1,048,576; default 262,144. Local budget on delivered UTF-8 bytes, independent of any provider token limit. |
| `max_output_tokens` | Optional, 1 to 1,000,000; passed to the provider when it supports such a limit. It does not replace the byte budget. |
| `deadlines` | Optional; the caller may lower but not raise the defaults in "Bounds". |
| `cred_ref` | 1 to 64 bytes of `a-z 0-9 . _ -`. Names a credential; never contains one. |

The adapter also rejects, as `invalid_request`, a request whose message text contains the exact secret bound to `cred_ref`. This catches the simple case of a credential pasted into a prompt; it is not a general secret scanner.

No sampling parameters, tool definitions, attachments or stop sequences are part of version 1. An adapter that needs one adds it through a reviewed contract change, not a pass-through field.

## Events

The adapter emits events in order, each with a `seq` starting at 0 and increasing by one. Exactly one terminal event ends the stream, and nothing follows it.

| Event | Fields | Meaning |
|---|---|---|
| `accepted` | `attempt` | The provider returned a success status for this attempt. Emitted at most once per request. |
| `delta` | `text` | 1 to 16,384 bytes of valid UTF-8, cut only on code-point boundaries. |
| `progress` | `delivered_bytes`, `elapsed_ms` | Emitted only when transport bytes arrive that yield no `delta` (for example provider keep-alive framing) and at least 1 second of monotonic time has passed since the previous event. Carries no provider data. It shows liveness; it does not extend any deadline. |
| terminal | see below | Final state of the request. |

The adapter buffers at most 3 bytes of an incomplete UTF-8 sequence between transport chunks. A larger provider chunk is split into several `delta` events. Provider usage counts, if reported, may be attached to the terminal event as non-negative integers; they are informational and never trusted for budgets.

## Terminal states

Every terminal event carries `state`, `attempts` (1 to 3), `delivered_bytes`, `output` and `request_sent`:

- `output` is `none` when no `delta` was delivered, `partial` when deltas were delivered and the state is not `completed`, and `complete` only for `completed`.
- `request_sent` is `no` when no request byte reached the transport in any attempt, and `maybe` once any byte was handed to it. The adapter cannot know whether the provider processed a request it may have received.

| State | Extra fields | When |
|---|---|---|
| `completed` | `finish`: `end`, `length` or `provider_other` | The provider signalled a normal end and the stream ended cleanly. `length` means the provider stopped at its own output limit. Any stop reason the adapter does not map to `end` or `length` is `provider_other` with a sanitized reason code of 1 to 64 bytes. An unknown reason is never reported as `end`. |
| `cancelled` | none | The caller cancelled before any other terminal state was recorded. |
| `timed_out` | `phase`: `setup`, `first_byte`, `idle` or `total` | A deadline in "Bounds" expired. |
| `disconnected` | none | After `request_sent` became `maybe`, the transport closed, reset or failed before the provider's end signal. |
| `budget_exceeded` | `budget`: `output_bytes` or `events` | A local budget was reached. The adapter closes the transport. |
| `failed` | `class`, `status` (optional), `message` (optional) | Any other error; classes below. |

`failed` classes:

| Class | Meaning | `request_sent` |
|---|---|---|
| `invalid_request` | Local validation failed | `no` |
| `credential_unavailable` | `cred_ref` did not resolve | `no` |
| `transport_setup` | Name resolution, connection or TLS failed before any request byte was written | `no` |
| `auth` | Provider rejected the credential (for example HTTP 401 or 403) | `maybe` |
| `rate_limited` | Provider asked the client to slow down (for example HTTP 429) and no retry remains | `maybe` |
| `unavailable` | Provider reported overload or server failure (for example HTTP 5xx), including an error event inside the stream, and no retry remains | `maybe` |
| `provider_rejected` | Any other provider rejection of the request (other 4xx) | `maybe` |
| `protocol` | Malformed framing, invalid UTF-8 in text, an unexpected event order, or a stream that ends inside a UTF-8 sequence | `maybe` |
| `internal` | An adapter defect, such as a broken invariant | either |

`message` is at most 512 bytes of printable ASCII after redaction. A provider error body is read up to 2,048 bytes, redacted, then reduced to that message; the rest is discarded. The raw body is never logged.

Distinctions the caller relies on:

- `cancelled` is caused only by the caller. A transport close the caller did not request is `disconnected`, even if it follows a caller-visible stall.
- `disconnected` differs from `failed` / `transport_setup` by `request_sent`: only the former may have reached the provider and been billed.
- `timed_out` is local. A provider message about its own timeout is `unavailable`.
- Partial output is never presented as a finished answer: only `output: complete` is.

## State machine and races

States: `validating`, `sending`, `waiting` (request written, no status), `streaming`, `backoff`, `done`. A terminal event moves to `done` exactly once.

- Cancel in `validating` or before the first attempt's transport opens gives `cancelled` with `request_sent: no`.
- Cancel in any later non-`done` state gives `cancelled`; the adapter closes the transport within 1 second and discards any later bytes.
- Cancel in `done` is a no-op and returns the recorded terminal state. A second cancel is the same no-op.
- When a cancel and another terminal condition are observed in the same adapter step, the one recorded first wins; recording is single-threaded per request.
- Bytes after the provider's end signal are ignored; the terminal state stays `completed`.
- After `done`, the adapter holds no transport, buffer or credential copy for the request.

## Bounds

All times use a monotonic clock (P5); wall-clock time is not used for deadlines.

| Bound | Default and hard cap | Phase |
|---|---|---|
| Setup: resolve, connect, TLS, write request | 30 s per attempt | `setup` |
| First byte: request written to first status byte | 120 s | `first_byte` |
| Idle: gap between received transport bytes after `accepted` | 60 s | `idle` |
| Total: request start to terminal, including backoff | 600 s | `total` |
| Delivered output | `max_output_bytes`, cap 1,048,576 | `budget_exceeded` / `output_bytes` |
| Events per request | 65,536, terminal included | `budget_exceeded` / `events` |
| Retained provider error body | 2,048 bytes before redaction | |
| Pending partial UTF-8 | 3 bytes | |

A `delta` that would exceed `max_output_bytes` is not delivered in part; the terminal state follows it immediately. The event budget leaves room for the terminal: at most 65,535 non-terminal events.

## Retry and idempotency

No provider idempotency key is assumed. Whether a selected provider documents one is part of P2; until then, a request that may have reached the provider is never retried automatically.

- At most 3 attempts per request, all within the total deadline and all with the same `request_id`.
- Retry is allowed only for `transport_setup` (no request byte written), and for `rate_limited` or `unavailable` when the provider answered with a status before any `delta` was delivered.
- Delay: a provider `retry-after` of 0 to 60 seconds is honoured; above 60 seconds, or in a form the adapter cannot parse, no retry happens. Without one, wait 1 second before attempt 2 and 2 seconds before attempt 3. There is no jitter, so fixtures stay deterministic.
- Never retry after any `delta`, after `disconnected`, `timed_out`, `cancelled`, `auth`, `provider_rejected`, `protocol`, `credential_unavailable` or `invalid_request`. Partial outputs from different attempts are never spliced.
- A retry may be billed again by the provider; the terminal event's `attempts` makes this visible.
- Caller-level retry is a new request with a new `seq`.

## Credentials

### Scope

- The secret exists only inside the credential provider and, transiently, in the adapter's outgoing authentication header for one attempt. The caller, the request, events, terminal states and tool outputs carry at most `cred_ref`.
- A secret never appears in project files, workspaces, generated programs, build inputs, model prompts, tool output, guest events, serial logs, `run.json`, screenshots or crash dumps.
- Host development must never pass a secret through `TOS_QEMU_ARGS` or typed keys: `run_kernel.run` writes the QEMU arguments and the typed keys into `run.json` (`tools/scripts/run_kernel.py`, `manifest['qemu']` and `manifest.update(... keys=keys ...)`), and the serial log is kept under `target/runs/<id>/`.
- The compatibility profile runs HolyC in ring 0 with one address space; any code can read any memory. Credentials must never be loaded in that profile (decision 12 in `CLAUDE.md`, AD16).
- An `auth` failure does not delete or rotate the credential; that is a user action.

### Redaction

- Before any provider text (error body, stop reason, header value) is retained, the adapter replaces each exact occurrence of the bound secret with `[REDACTED]`. Text is read only up to its 2,048-byte bound, so a secret may be cut at the end; after replacement the adapter also drops any trailing fragment that equals a proper prefix of the secret. Truncation to the 512-byte message happens after both steps and applies the same trailing-fragment rule.
- Values of the headers `authorization`, `proxy-authorization`, `x-api-key`, `cookie` and `set-cookie`, compared without case, are never retained in any form.
- If redaction cannot run, the text is dropped, not logged unredacted.
- Logs name the credential only by `cred_ref`.

Exact-match redaction does not detect encoded or transformed secrets. It is a last line of defence; the scope rules above are the boundary.

Secret buffers are overwritten after use where the implementation controls them. Rust and the transport may still leave copies (moved values, TLS buffers); the selected implementation must state what it guarantees.

### At-rest protection

No at-rest protection exists, and this document does not claim one. Today the only guest storage is a volatile RAM disk, and there is no process isolation, sealed storage or trusted entropy. Until P3 is decided and implemented, a credential is held in memory only for the duration of a boot. Persisting a credential requires, at minimum, protected process separation (AD6), a durable filesystem with defined permissions (AD8), and a documented decision on encryption or sealing, including where its key comes from. Until then the honest statement is "not stored".

## Deterministic fixture matrix

Each fixture drives the adapter-independent state machine with a scripted upstream and a simulated monotonic clock. No network, credential or model service is used. Every fixture is **unexecuted**; the harness, its crate and its command are pending (P2, P4).

Script steps: `open-fail` (transport setup fails), `write` (request bytes handed to transport), `status N` (provider status, with optional `retry-after S`), `chunk "<text>"` or `chunk hex:<bytes>` (provider text after adapter framing), `end <reason>` (provider end signal, mapped reason in parentheses), `error-event` (provider error inside the stream), `eof` (clean close without end signal), `reset` (transport reset), `wait T` (advance the clock), `cancel` (caller cancel). Unless a fixture says otherwise: `request_id = fx/1`, `model = fixture-model`, one `user` message `hi`, `cred_ref = fixture`, default bounds, and the credential provider maps `fixture` to the non-secret sentinel `FIXTURE-NOT-A-SECRET-7f3a`.

The expected event list is `accepted` (only after a 2xx `status`, once per request), then the listed deltas, then the terminal event; no fixture produces `progress`. For every fixture, the expected outcome also includes: event `seq` contiguous from 0; exactly one terminal event, last; no occurrence of `FIXTURE-NOT-A-SECRET-7f3a` in any event, retained message or log line; no transport or credential copy held after the terminal event.

| ID | Setup and script | Expected deltas | Expected terminal |
|---|---|---|---|
| M01 | `write`, `status 200`, `chunk "Hel"`, `chunk "lo"`, `end (end)` | `Hel`, `lo` | `completed` `end`, `output complete`, 5 bytes, attempts 1, sent `maybe` |
| M02 | `write`, `status 200`, `end (end)` | none | `completed` `end`, `output complete`, 0 bytes |
| M03 | `write`, `status 200`, `chunk "ab"`, `end (length)` | `ab` | `completed` `length`, `output complete` |
| M04 | `write`, `status 200`, `chunk "ab"`, `end (unmapped "safety")` | `ab` | `completed` `provider_other`, reason `safety` |
| M05 | `max_output_bytes = 8`; `write`, `status 200`, `chunk "abcde"`, `chunk "fghij"` | `abcde` | `budget_exceeded` `output_bytes`, `partial`, 5 bytes; transport closed |
| M06 | `cancel` before first step | none | `cancelled`, `output none`, sent `no`, transport never opened |
| M07 | `write`, `status 200`, `cancel`, then `chunk "late"` | none | `cancelled`, `output none`, sent `maybe`; `late` discarded |
| M08 | `write`, `status 200`, `chunk "abc"`, `cancel`, `chunk "def"`, `end (end)` | `abc` | `cancelled`, `partial`, 3 bytes |
| M09 | M01, then `cancel`, then `cancel` | as M01 | `completed` unchanged; both cancels return it |
| M10 | `write`, `status 200`, `chunk "abc"`, `eof` | `abc` | `disconnected`, `partial`, attempts 1 (no retry) |
| M11 | `write`, `reset` | none | `disconnected`, `output none`, sent `maybe`, attempts 1 (no retry) |
| M12 | `open-fail`, `wait 1 s`, `write`, `status 200`, `chunk "ok"`, `end (end)` | `ok` | `completed` `end`, attempts 2 |
| M13 | `open-fail`, `wait 1 s`, `open-fail`, `wait 2 s`, `open-fail` | none | `failed` `transport_setup`, sent `no`, attempts 3 |
| M14 | `write`, `status 429 retry-after 2`, `wait 2 s`, `write`, `status 200`, `chunk "ok"`, `end (end)` | `ok` | `completed` `end`, attempts 2 |
| M15 | `write`, `status 429 retry-after 120` | none | `failed` `rate_limited` status 429, attempts 1 |
| M16 | `write`, `status 503`, `wait 1 s`, `write`, `status 503`, `wait 2 s`, `write`, `status 503` | none | `failed` `unavailable` status 503, attempts 3 |
| M17 | `write`, `status 401` with body `bad key FIXTURE-NOT-A-SECRET-7f3a` | none | `failed` `auth` status 401, message `bad key [REDACTED]`, attempts 1 |
| M18 | `write`, `status 400` | none | `failed` `provider_rejected` status 400, attempts 1 |
| M19 | `messages` empty | none | `failed` `invalid_request`, sent `no`, transport never opened |
| M20 | `model = "bad model"` (space) | none | `failed` `invalid_request`, sent `no` |
| M21 | total input 1,048,577 bytes | none | `failed` `invalid_request`, sent `no` |
| M22 | M01 with `request_id = fx/1` again on the same adapter instance | none | `failed` `invalid_request`, sent `no` |
| M23 | message text contains `FIXTURE-NOT-A-SECRET-7f3a` | none | `failed` `invalid_request`, sent `no` |
| M24 | `cred_ref = missing` | none | `failed` `credential_unavailable`, sent `no` |
| M25 | `write`, `wait 120 s` | none | `timed_out` `first_byte`, sent `maybe` |
| M26 | `write`, `status 200`, `chunk "abc"`, `wait 60 s` | `abc` | `timed_out` `idle`, `partial` |
| M27 | `write`, `status 200`, then `chunk "x"` and `wait 50 s` repeated 12 times | `x` 12 times | `timed_out` `total` at 600 s, `partial`, 12 bytes |
| M28 | `write`, `status 200`, `chunk "ab"`, `chunk hex:ff` | `ab` | `failed` `protocol`, `partial` |
| M29 | `write`, `status 200`, `chunk hex:e282`, `chunk hex:ac`, `end (end)` | `€` (one delta) | `completed` `end`, 3 bytes |
| M30 | `write`, `status 200`, `chunk hex:e282`, `end (end)` | none | `failed` `protocol` (stream ended inside a code point) |
| M31 | M01, then `chunk "extra"` after `end` | as M01 | `completed` `end`; `extra` ignored |
| M32 | `write`, `status 200`, one `chunk` of 20,000 bytes `a`, `end (end)` | 16,384 bytes, then 3,616 bytes | `completed` `end`, 20,000 bytes |
| M33 | `write`, `status 200`, 65,536 `chunk "a"` | 65,534 deltas (after `accepted`) | `budget_exceeded` `events`, `partial`, 65,534 bytes |
| M34 | `write`, `status 200`, `chunk "ab"`, `error-event` | `ab` | `failed` `unavailable`, `partial`, attempts 1 (no retry after a delta) |
| M35 | `write`, `status 200`, `chunk "ab"`, `cancel` and `eof` in the same step, cancel recorded first | `ab` | `cancelled`, `partial` |
| M36 | `open-fail` with `cancel` during the 1 s backoff | none | `cancelled`, sent `no`, attempts 1 |

Coverage check: request identity (M22), each terminal state (`completed` M01–M04, `cancelled` M06–M08, `timed_out` M25–M27, `disconnected` M10–M11, `budget_exceeded` M05 and M33, `failed` M13 and M15–M24, M28, M30, M34), each `failed` class except `internal`, each retry rule (M12–M16, M34), redaction (M17, M23 and the invariant above), and the cancel races (M09, M35, M36). `internal` has no fixture because it marks an adapter defect.

Each selected adapter adds its own framing fixtures that turn recorded provider wire bytes into the steps above, and one opt-in smoke test against the real service. The smoke test is never part of the default gates and needs a real credential supplied outside the repository.

## Integration checklist

1. P1 merged: AD13 TLS accepted on `main`, with its certificate, hostname, time and entropy evidence.
2. P2 recorded: provider chosen from official documentation, with the mapping of its status codes, stop reasons, stream framing and retry guidance onto this contract, and any dependency approved under decision 2.
3. P3 recorded: credential entry, in-memory lifetime, at-rest decision and its limits.
4. P4 and P5: adapter host process, boundary representation and monotonic clock exist.
5. State machine and fixtures M01–M36 implemented as host tests, plus the adapter's framing fixtures.
6. Redaction test: a run that uses the sentinel credential leaves no occurrence of it in serial logs, `run.json`, guest events or screenshots.
7. Real-service smoke test run once by the user, with its evidence recorded in the issue.
8. AD14 entry in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) updated only after that evidence exists.

Pending commands: the host test command for M01–M36, the framing-fixture command and the smoke-test command do not exist yet. None of them has passed.

## Decisions not taken here

- The provider, its API version and endpoint.
- Whether to use a provider idempotency key.
- Credential storage format, encryption or sealing, and key source.
- The guest boundary type for requests and events.
- Tool-call, image, and structured-output content.
- Token-based budgets beyond the optional pass-through limit.
- Whether `progress` events are worth keeping once a real caller exists.
