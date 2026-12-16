# AD14: the model contract, provider adapters and credentials

This document describes the model service of the modern profile ([issue #56](https://github.com/AMisljenovic/templeos-rs/issues/56)): the provider-neutral contract of a request and its streamed response, cancellation and errors, the Anthropic Messages and OpenAI Responses adapters, how a credential is held, and how they are tested. The design decision is I79 in section 10 of [RustPort-Plan.md](RustPort-Plan.md). The TLS client and the TCP service under it are [AD13-TLS.md](AD13-TLS.md).

## Status

Implemented: `klib::model`, the contract and the adapter as code without input or output, with host tests; the credential file on drive C; the fixture application `tools/fixtures/ad14/model.rs`, which streams requests from a protected process through the `tls` crate and call 35 in the debug `KERNEL_NET=qemu KERNEL_NET_CASE=https` build; and the QEMU test `tools/scripts/test_ad14_model.py` against the host fixture server, which passes. The real-service smoke test `tls/tests/model_live.rs` runs on the host and passed on 2026-12-10 against `api.anthropic.com` (main 25fc997, `claude-opus-5-5`, status 200, stop `end_turn`, reply "pong"). The agent runtime that uses the service is AD15's ([AD15-Agent.md](AD15-Agent.md)); AD14's build-service adapter is implemented separately (#57, [AD14-Remote-Build.md](AD14-Remote-Build.md)).

## The contract

`klib::model` holds no `crate::` path, so a guest application includes it with `#[path]`, as the shell includes `klib::shell`. It reads and writes no connection: the caller sends the request's bytes, feeds every received byte to the decoder and takes the events out.

- `Request { model, system, messages, max_tokens }`: the model's name, an optional system prompt, the conversation as `Message { role, text }` with the roles `User` and `Assistant`, and the most tokens the model may produce. The response always streams. Tools, images and other content are not part of the contract yet; AD15 adds what it needs.
- `Event::Text(String)`: text as the model produces it, in order. `Event::End(reason)`: the response is complete; the provider's stop reason (`end_turn`, `max_tokens`, `refusal`, and so on) is passed on unchanged.
- `Error`, final once returned:
  - `Refused { status, kind, message }`: the service answered with an HTTP status other than 200. `kind` and `message` come from the documented error object and are empty when the body is not one (a proxy's HTML page, for example).
  - `Failed { kind, message }`: the service reported an error inside the stream, after status 200 (for example `overloaded_error`).
  - `Disconnected`: the connection ended before the response's end event, whether the TLS stream was cut (`tls::Error::Truncated`) or closed cleanly too early.
  - `Cancelled`: the caller cancelled.
  - `Transport(text)`: TLS, certificate or transport failure, described by the caller.
  - `Protocol(rule)`: the bytes break HTTP, chunked framing, the event stream or JSON.
  - `TooLarge`: a part exceeds its bound (below).
  - `Invalid(what)`: the request cannot be sent (a credential, host or request the adapter refuses).
  - `Stopped(reason)`: the caller's verdict on a complete response that did not finish its turn. `model::finished(reason)` returns this for any stop reason other than `end_turn` and `stop_sequence`, such as `max_tokens` or `refusal` (#622). A request that sets no stop sequences never gets `stop_sequence`, so for the agent only `end_turn` finishes a turn.

Text that arrived before an error belongs to an incomplete response; a caller must not present it as a complete answer. Text that ends with a reason `finished` refuses is incomplete in the same way.

Cancellation belongs to the caller, because only the caller owns the connection: it stops feeding the decoder, closes the connection (in the guest, by closing its channel handles, which ends the TCP connection) and reports `Cancelled`. The decoder holds nothing that needs releasing.

Deadlines also belong to the caller. The decoder never waits, and call 6 `recv` of the guest has no timeout, so a server that accepts the connection and then stays silent, or sends only `ping` events, holds a caller that only reads. Each caller bounds its requests itself: the agent runtime of AD15 sets its own, and the fixture below gives every request 15 seconds from its connection. A request past its deadline ends as `Transport("deadline")`; like a cancel, the caller then closes the connection.

## The Anthropic adapter

`klib::model::anthropic` implements `POST /v1/messages` on `api.anthropic.com` with `"stream": true`, from Anthropic's API documentation (platform.claude.com): the headers `x-api-key`, `anthropic-version: 2026-10-21` and `content-type: application/json`, and the server-sent events `message_start`, `content_block_start`, `content_block_delta`, `content_block_stop`, `message_delta`, `message_stop`, `ping` and `error`. The request asks for `Connection: close`, so one connection carries one request.

`anthropic::request(req, host, key)` builds the HTTP/1.1 request; the body is JSON written with escaped strings. `anthropic::Response` decodes the response in four layers, each bounded:

1. Status line and headers, at most `HEAD_MAX` (16 KiB). HTTP/1.1 or 1.0, a three-digit status; an interim 1xx status is a protocol error. Status 200 must carry `Content-Type: text/event-stream`.
2. The body's framing: `Transfer-Encoding: chunked` (chunk-size lines of at most 8 hex digits and 1 KiB with extensions; trailers are skipped), `Content-Length` (two different values are refused), or neither, when the body ends with the connection. Bytes after the body's end are ignored.
3. For status 200, the event stream (WHATWG server-sent events): lines end with LF or CRLF, are at most `LINE_MAX` (1 MiB) long, `data` lines of one event are joined, comments and the `event`, `id` and `retry` fields are ignored. For another status, the error body, at most `ERROR_MAX` (64 KiB).
4. Each event's data is a JSON object whose `type` selects the event, read by the in-house reader `klib::model::json` (RFC 8259; nesting at most 32; strings with escapes and surrogate pairs checked; numbers checked and dropped). Text comes from `text_delta` deltas and from a text block's initial text; thinking blocks, signatures and tool input deltas are skipped; `message_delta` gives the stop reason and `message_stop` ends the response. Unknown event types are ignored, as the documentation asks of clients, and `error` becomes `Failed`.

`Response::finish` is called when the connection ended cleanly. It returns `Ok` only after `message_stop`; an error body read up to the end of the connection becomes `Refused` there.

## OpenAI Responses

AD34.2 uses [Responses streaming events](https://developers.openai.com/api/reference/resources/responses/streaming-events/) and [function calls](https://developers.openai.com/api/docs/guides/function-calling/). The installed agent posts to `/v1/responses` with Bearer authentication after the same verified handshake as Messages. Each exchange resolves the host again. The request sets `store: false`, disables parallel calls and uses the [agent's token limit](AD15-Agent.md#starting-the-agent). This adapter targets non-reasoning text models such as [GPT-4.1 nano](https://developers.openai.com/api/docs/models/gpt-4.1-nano/).

`Response::responses()` uses the existing HTTP and SSE reader. It checks consecutive sequence numbers, response and item IDs, output and content indices and the order of part, argument and item completions. It accepts one assistant text part and an optional `workspace` call, or the call alone. Text streams as `Event::Text`. The agent buffers it until success. Argument deltas must reconstruct the complete JSON object with one string field `command`. Both text and argument buffers have a 32 KiB limit, IDs have a 256-byte limit and the exchange accepts at most 65,536 events. The assembled AD15 reply must also fit 32 KiB.

Only matching completed output and a complete HTTP body expose `call()` and `End("end_turn")`. Unknown events, duplicate keys, missing or late fragments, empty output, refusals and interruptions fail closed. A cancel discards the pending exchange. HTTP 429 reports `RateLimited` with [Retry-After seconds](https://developers.openai.com/api/docs/guides/rate-limits/) when present. There is no automatic retry.

`--responses` exercises the installed agent against a local TLS endpoint, including a fragmented call, its result, a replay, malformed and late data, 429, interruption, text impersonating a tool and cancellation followed by retry. The text-only session uses the same disposable dummy as the other sessions. The runner checks cleanup after both boots. The [billed command](Commands.md#ad13-and-ad14-tls-network-model-bridge-and-remote-build) uses guest DNS and Mozilla roots with no host fixture. It requires separate approval. ChatGPT sign-in is outside this path.

The [function item schema](https://github.com/openai/openai-python/blob/main/src/openai/types/responses/response_function_tool_call.py) allows omitted status on a function call. Supplied status must agree with its phase. Final snapshots compare objects by key, arrays in order and argument strings exactly. The Responses reader checks the complete event-stream media type, CRLF chunk delimiters and trailer fields before commit. Premature EOF permanently fails that decoder.

The installed fixture also drops a result exchange before its first byte, cuts its retry midstream and resumes from the same disk on a second boot. It checks the original call and output on all three requests and counts one local invocation. Separate cases cancel after SSE completion while the terminal chunk is pending and reject a malformed trailer after a valid call.

The strict reader requires media parameters such as `charset=utf-8` without whitespace beside the equals sign. HTTP chunk extensions keep their own whitespace grammar. Cancellation consumed by the transport while sending TLS close notification also discards the reply, even after decoder completion. The installed fixture exercises that ordering and switches a Messages record containing an ordinary `@openai` line to Responses to check [native call records](AD15-Agent.md#native-call-records).

## Credentials

`Credential` holds the secret that authenticates requests (the API key). It accepts 1 to 512 bytes of printable ASCII without spaces, after dropping trailing white space such as a file's final line end, so a key can never end the `x-api-key` header line or add another header. `Debug` prints `Credential([redacted])`, and `Credential::redact(text)` replaces every occurrence of the secret in a text with `[redacted]`; callers pass every line they log or show through it. Dropping a credential overwrites its bytes. Copies that the caller makes (the request's bytes) are the caller's to clear.

The credential never appears in a request body, an event or an error, only in the request's header line.

### Where the credential is kept

In the guest, the credential is the file `Model.KEY` at the top level of the file service, `C:/Modern/Files/Model.KEY` on drive C, one key with an optional final line end. It lies outside every project: a confined process cannot name the top level (AD16, [AD16-Policy.md](AD16-Policy.md), whose scenario checks that a confined probe reads neither a top-level stand-in key nor one in another project), checkpoints copy projects only, and installed images come from a validated manifest of a project. So no workspace, checkpoint, generated program or tool output carries it. A process reads it with `file_open` and `read` (calls 12 and 13), passes the bytes to `Credential::new` and clears its own buffer; the fixture refuses a file longer than a key and its line end.

The modern profile has no call that creates the file. The user stores it from the compatibility profile or the host, as the QEMU test does with `FileWrite`; a store command for the agent runtime belongs to AD15.

### At-rest protection

The file is stored in plain text. The protection is access control, not encryption:

- Confined processes, the tools that the agent runtime runs on a workspace, cannot open, list, rename or remove it (AD16).
- Every unconfined process can read it: the supervisor, the images of `/Modern/Run.TXT`, the shell and the commands it starts unconfined (for example `cat Model.KEY`), and the desktop applications. The modern profile has no user accounts or per-file permissions that could narrow this further.
- Anyone who can read the disk image or the drive outside the guest (the host, a compatibility boot, which runs HolyC in ring 0 with no protection at all, or a copy of the disk) reads the key. There is no disk encryption and no hardware key store.
- RedSea and the journal do not scrub freed blocks: after the file is replaced or removed, earlier contents can stay in free blocks and in the journal partition until they are overwritten.
- While a process reads it, the kernel holds the file's bytes in its heap until the handle is closed, and frees them without clearing them; the process keeps the key in its own memory for as long as it uses it, and in the request it builds. The fixture wipes its read buffer, each request after sending it and the buffer it redacts its log line from; Rust's `String` copies made by `redact` never hold the key.

A credential that must not be readable in these ways should not be stored in the guest: revoke and replace it at the provider when a disk or image leaves the user's control.

## The guest application

`tools/fixtures/ad14/model.rs` is a protected application, built like AD13's HTTPS fixture with `rustc --extern tls=...`, that includes `klib/src/model.rs` with `#[path]`. It reads the credential, logs the request's first line and its `x-api-key` header through `redact` (`x-api-key: [redacted]`), and runs one request per case argument against `10.0.2.2` with the name `tls.test`, trusting only the test root. Transport errors map to the contract: after the handshake, `tls::Error::Truncated` and a failed channel are `Disconnected`; a connection that fails before or during the handshake (no listener, a reset), certificate errors, other TLS errors and a passed deadline are `Transport`. Its receive polls the channel (`wait_poll`) and gives up at the request's deadline, 15 seconds after the connection. The case `wronghost` verifies the name `other.test`; the single argument `nokey` reads a key file that does not exist, logs `model key err -9` (`E_NOENT`) and exits with 1, and the case `nokey` starts that process and logs its exit status. It cancels the case `cancel` after three text events by dropping the TLS client, which closes both channel handles of call 35; the kernel then aborts the TCP connection with RST, because a process closed both of its handles while the connection was open ([AD13-TLS.md](AD13-TLS.md)). Every line it logs passes through `redact`.

A guest client may find the service's address with call 44 `dns_resolve` (AD13, [AD13-IP-Stack.md](AD13-IP-Stack.md)) or be given it; certificate verification against the name does not depend on either.

## Tests

`cargo test -p klib --lib -- model::` runs the host tests. They check the request's exact bytes with escaping, refused hosts and requests; the credential rules, its `Debug` output and redaction; a response with thinking blocks, pings, an unknown event and multi-byte text fed at every split size from 1 byte upward, under chunked, length and read-to-close framing with CRLF lines; joined `data` lines and comments; cuts before the end and a chunked body that ends without `message_stop` (`Disconnected`); refusals with status 401, 529, 502 and 500 under each framing; an error event after text; 21 protocol violations; each bound; bytes after the end; and 4,000 mutated or random responses fed in random pieces, which must not panic and must keep an error final.

`py -I tools/scripts/test_ad14_model.py` runs the deterministic fixtures in QEMU under WHPX with `-cpu host`, in three boots. Two compatibility boots of a `KERNEL_NVME=qemu` kernel install onto `target/ad14model/disk.img` and store the fixture credential `model_server.KEY` (a made-up value, not a real key) as `Model.KEY`. The modern boot of a `KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https` kernel then runs the fixture application against `tools/scripts/model_server.py`. That server (Python standard library, its own `--selftest`) stands in for the Messages API over HTTPS with the test PKI of `tls/tests/certs/` and checks every request's line, `x-api-key`, `anthropic-version`, `content-type` and JSON body, answering 400 when a check fails; it never logs the key it receives. Its modes and the lines the oracle wants:

| Case (server mode) | The server sends | The application logs |
|---|---|---|
| good | Status 200 in 5-byte chunks: a thinking block, a comment, `ping`, text with multi-byte characters, an unknown event, `end_turn` | `ok end_turn` and the text |
| auth | 401 `authentication_error` with `Content-Length` | `Refused { status: 401, kind: "authentication_error", ... }` |
| overload | 529 `overloaded_error`, chunked | `Refused { status: 529, kind: "overloaded_error", ... }` |
| midstream | 200, text, then an `error` event | `Failed { kind: "overloaded_error", ... }` after the text |
| drop | 200, text, then a TCP close without `close_notify` | `Disconnected` after the text |
| early | 200, text, then `close_notify` before `message_stop` and the last chunk | `Disconnected` after the text |
| garbage | 200 with an event whose data is not JSON | `Protocol("event json")` |
| cancel (slow) | 200, then up to 400 text deltas 50 ms apart | `Cancelled` after three deltas; the server records `cancelled` |
| wronghost (good) | The good server's certificate, verified as `other.test` | `Transport("Tls(InvalidCertificate(NotValidForName ...` |
| refused (no server) | Nothing: no process listens on the port; QEMU's user network does not pass the host's refusal on, so the guest sees silence | `Transport("deadline")` after 15 s |
| silent (silent) | Reads the request, then sends nothing | `Transport("deadline")` after 15 s; the server records `silent` when the guest aborts |
| nokey (a second process) | Nothing: the fixture starts the second image of `Run.TXT`, itself with the argument `nokey`, which reads a key file that does not exist | The child logs `model key err -9` and exits with 1, which the parent logs as `model nokey exit 1` |

The oracle also wants the redacted request line, the fixture credential nowhere in the serial log, drive C mounted, the lease, the kernel's counts equal at the start and the end with no file, handle, channel or queued byte left, every process ended, the NIC stopped, and the server's log in order: the seven served or dropped responses, the cancelled one, the handshake the wronghost case left, and the silent one. The unavailable-service cases (refused, silent, nokey) end with the same checks as the others: every process ended, counts equal, no fault. Since every mode refuses a wrong key with 400, the good case also shows that the key read from drive C reached the server unchanged. 

A fourth boot, on its own disk `target/ad14direct/disk.img`, checks the installed AD15 agent against the service by name (#622). The supervisor `tools/fixtures/ad14/direct_sup.rs` installs the agent, built with the test root. It drives nine sessions whose `Agent.CFG` holds a `model dns 443 <host> fixture-model` line ([AD15-Agent.md](AD15-Agent.md)), and the test build's `Hosts.TST` answers for the name. The model server's `agent` mode plays a scripted model, a second instance does the same on another port, and a third presents a leaf for `tls.test` from another CA (`rogue`). A plain listener never answers the handshake (`deaf`). Each served request's note records its `max_tokens`. `--direct` runs only this boot.

| Session | Set-up | The oracle wants |
|---|---|---|
| Good | `tls.test` at the good port; after the tool runs, `Hosts.TST` moves the name to the second server | A text reply that calls `list`, the tool's success and a second reply, which only the second server serves; the agent waits |
| Wrong | `wrong.test` at the good port | `model address ... failed before the request: Transport("certificate NotValidForName...`, then `incomplete`; the server got no request |
| Stale | `tls.test` at the deaf port, the rogue port, then the good port | `handshake deadline` for the first address after 15 s, `certificate UnknownIssuer` for the second, then the reply through the third; the rogue server only saw failed handshakes |
| Refusal | Stop reason `refusal`; `tokens 64`, `thinking off` | `model error Stopped("refusal")`, no reply shown; the request carried `max_tokens` 64 and disabled thinking, and no other request disabled it |
| Truncated | One whole `list` call, then stop reason `max_tokens`; `tokens 9999` | `model error Stopped("max_tokens")`, no tool run; the request carried `max_tokens` 4096 |
| Refused | A 404 `not_found_error` for the model | `model error Refused { status: 404, kind: "not_found_error", ... }` |
| Drop | A cut stream | `model error Disconnected` |
| Cancel | A stream of one line every 0.25 s; `cancel` 3 s after the exchange starts, then `retry` | `work cancelled`; the server logs the stream cancelled early, and the retry's request holds no assistant message and none of the cancelled text |
| Timeout | The silent port; `limits 8 1800` | `model error Transport("deadline")`; the silent port was reached |

Every session must exit 0, no session but Good may run a tool, and the common AD15 checks apply: no credential in the log, equal counts and every process ended.

`py -I tools/scripts/test_ad14_model.py --live KEYFILE MODEL` is the billed check from installed QEMU. Run it only with the user's approval. It builds the production agent with Mozilla's roots and no test hooks, installs the key from `KEYFILE` as `Model.KEY`, and writes `model dns 443 api.anthropic.com MODEL`, `tokens 256` and `thinking off`. The first live run, without `thinking off`, ended in `max_tokens` on `claude-haiku-5-5`, which thinks by default. It starts no host service and runs one turn through guest DNS, trusted time and verified HTTPS. It wants one reply, no tool and one exchange, and no key in the log. A reply that ends with `Stopped("max_tokens")` or any other unfinished stop reason fails the check; it is not a transport fault. It writes `target/ad14direct/live.log` with the reply redacted. Afterwards, even when a step fails, it deletes the install script, the disk, and every file of the run directories made during the call that holds the key, such as the `esp/Test.HC` copies `run_kernel.py` makes. It then fails if any file under `target/runs` or `target/ad14direct` still holds the key. `--scrub KEY` makes the same deletion for every run directory; use it only for the fixture key, since a command line is not secret.

`tls/tests/model_live.rs` is the real-service smoke test. It is ignored by default because it needs the network and a credential: it reads the credential at run time from the file `TOS_MODEL_KEY_FILE` names, which must lie outside the repository, or from `ANTHROPIC_API_KEY`, and writes it nowhere. It sends one streamed request to `api.anthropic.com` through the `tls` crate on the host with Mozilla's roots, and wants status 200, the stop reason `end_turn` and a reply that contains `pong`. Every line it prints passes through `redact`. The command is in [Commands.md](Commands.md). On 2026-12-10, run with a deliberately invalid key, it completed the handshake with the real service and decoded its answer as `Refused { status: 401, kind: "authentication_error", message: "invalid x-api-key" }`. Run with the user's credential, it passed on 2026-12-10 against `api.anthropic.com` (main 25fc997, `claude-opus-5-5`, status 200, stop `end_turn`, reply "pong").
