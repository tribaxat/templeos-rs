# AD14: the model contract, the Anthropic adapter and credentials

This document describes the model service of the modern profile ([issue #56](https://github.com/AMisljenovic/templeos-rs/issues/56)): the provider-neutral contract of a request and its streamed response, cancellation and errors, the one adapter (Anthropic's Messages API), how a credential is held, and how they are tested. The design decision is I79 in section 10 of [RustPort-Plan.md](RustPort-Plan.md). The TLS client and the TCP service under it are [AD13-TLS.md](AD13-TLS.md).

## Status

Implemented and host-tested: `klib::model`, the contract and the adapter as code without input or output, and the real-service smoke test `tls/tests/model_live.rs`, which waits for a credential. The guest application, the credential file of drive C and the QEMU fixture test are not implemented yet.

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

Text that arrived before an error belongs to an incomplete response; a caller must not present it as a complete answer.

Cancellation belongs to the caller, because only the caller owns the connection: it stops feeding the decoder, closes the connection (in the guest, by closing its channel handles, which ends the TCP connection) and reports `Cancelled`. The decoder holds nothing that needs releasing.

## The Anthropic adapter

`klib::model::anthropic` implements `POST /v1/messages` on `api.anthropic.com` with `"stream": true`, from Anthropic's API documentation (platform.claude.com): the headers `x-api-key`, `anthropic-version: 2026-10-21` and `content-type: application/json`, and the server-sent events `message_start`, `content_block_start`, `content_block_delta`, `content_block_stop`, `message_delta`, `message_stop`, `ping` and `error`. The request asks for `Connection: close`, so one connection carries one request.

`anthropic::request(req, host, key)` builds the HTTP/1.1 request; the body is JSON written with escaped strings. `anthropic::Response` decodes the response in four layers, each bounded:

1. Status line and headers, at most `HEAD_MAX` (16 KiB). HTTP/1.1 or 1.0, a three-digit status; an interim 1xx status is a protocol error. Status 200 must carry `Content-Type: text/event-stream`.
2. The body's framing: `Transfer-Encoding: chunked` (chunk-size lines of at most 8 hex digits and 1 KiB with extensions; trailers are skipped), `Content-Length` (two different values are refused), or neither, when the body ends with the connection. Bytes after the body's end are ignored.
3. For status 200, the event stream (WHATWG server-sent events): lines end with LF or CRLF, are at most `LINE_MAX` (1 MiB) long, `data` lines of one event are joined, comments and the `event`, `id` and `retry` fields are ignored. For another status, the error body, at most `ERROR_MAX` (64 KiB).
4. Each event's data is a JSON object whose `type` selects the event, read by the in-house reader `klib::model::json` (RFC 8259; nesting at most 32; strings with escapes and surrogate pairs checked; numbers checked and dropped). Text comes from `text_delta` deltas and from a text block's initial text; thinking blocks, signatures and tool input deltas are skipped; `message_delta` gives the stop reason and `message_stop` ends the response. Unknown event types are ignored, as the documentation asks of clients, and `error` becomes `Failed`.

`Response::finish` is called when the connection ended cleanly. It returns `Ok` only after `message_stop`; an error body read up to the end of the connection becomes `Refused` there.

## Credentials

`Credential` holds the secret that authenticates requests (the API key). It accepts 1 to 512 bytes of printable ASCII without spaces, after dropping trailing white space such as a file's final line end, so a key can never end the `x-api-key` header line or add another header. `Debug` prints `Credential([redacted])`, and `Credential::redact(text)` replaces every occurrence of the secret in a text with `[redacted]`; callers pass every line they log or show through it. Dropping a credential overwrites its bytes. Copies that the caller makes (the request's bytes) are the caller's to clear.

The credential never appears in a request body, an event or an error, only in the request's header line.

## Tests

`cargo test -p klib --lib -- model::` runs the host tests. They check the request's exact bytes with escaping, refused hosts and requests; the credential rules, its `Debug` output and redaction; a response with thinking blocks, pings, an unknown event and multi-byte text fed at every split size from 1 byte upward, under chunked, length and read-to-close framing with CRLF lines; joined `data` lines and comments; cuts before the end and a chunked body that ends without `message_stop` (`Disconnected`); refusals with status 401, 529, 502 and 500 under each framing; an error event after text; 21 protocol violations; each bound; bytes after the end; and 4,000 mutated or random responses fed in random pieces, which must not panic and must keep an error final.

`tls/tests/model_live.rs` is the real-service smoke test. It is ignored by default because it needs the network and a credential: it reads the credential at run time from the file `TOS_MODEL_KEY_FILE` names, which must lie outside the repository, or from `ANTHROPIC_API_KEY`, and writes it nowhere. It sends one streamed request to `api.anthropic.com` through the `tls` crate on the host with Mozilla's roots, and wants status 200, the stop reason `end_turn` and a reply that contains `pong`. Every line it prints passes through `redact`. The command is in [Commands.md](Commands.md). On 2026-12-10, run with a deliberately invalid key, it completed the handshake with the real service and decoded its answer as `Refused { status: 401, kind: "authentication_error", message: "invalid x-api-key" }`; the passing run waits for the user's credential.
