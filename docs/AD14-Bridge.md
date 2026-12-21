# AD14 subscription bridges

## Switch the modern agent between Claude and Codex

Two bridges serve subscription runs, and `tools/scripts/bridge_profile.py` selects the active one (I82d, user decision 2026-12-15):

| Profile | Listener | Model | Port |
|---|---|---|---|
| `claude` (default) | `claude_bridge.py` | `claude-sonnet-5-6` at medium effort (`--effort=medium`) | 47821 |
| `codex` | `codex_bridge.py` | `gpt-6.2-sol` at high effort with Codex's Fast speed (service tier `priority`, twice the speed at increased subscription usage) | 47822 |

Each bridge refuses any other model with 400. Both listeners speak the same streamed Messages protocol, so the modern agent, its work record and its tool loop stay unchanged. The TLS name `claude-bridge.internal` is the existing guest selector for the pinned bridge transport. The port, certificate root, token and model select the installation.

The active profile is one word in `%LOCALAPPDATA%/TempleOS/bridge-profile`, next to both bridge directories. Without that file the profile is `claude`. `bridge_profile.py show` prints the profile, its model line and whether its directory is initialized. `use claude|codex` switches. `serve` starts the active listener with that listener's defaults and passes further options through. The live harnesses `test_ad15_ui.py --bridge` and `test_ad20_product.py --bridge` default to the active profile's model, and `codex_bridge.pick` starts the matching bridge. An explicit model name still overrides the profile.

To switch an installed disk:

1. Initialize the target bridge's directory once, as [Commands.md](Commands.md) describes. The Codex directory must also be signed in with ChatGPT. A Codex directory initialized before the Fast speed has an older `models.json`, which the bridge refuses as an isolation error; initialize a new directory and sign it in again. Neither bridge needs an API key.
2. Run `bridge_profile.py use codex` or `use claude`. Stop the old listener and start `bridge_profile.py serve`. Neither listener starts the other.
3. Stop the disk's QEMU and run `bridge_profile.py guest IMAGE`. Two compatibility boots of this checkout's kernel read `C:/Modern/Files/Agent.CFG` and then write the active directory's `Bridge.KEY` and `Bridge.CA` and an `Agent.CFG` whose model line names the active profile. It keeps every other line, such as the build and limits lines. The second boot reads the three files back, and the command fails when they differ from what it wrote. It refuses an image without `Agent.CFG`, before writing anything, and an image another process holds open on Windows. Never copy a host `codex/` directory into the guest. The credential and disk limits below apply to both bridges.

## Codex isolation and stream

`tools/scripts/codex_bridge.py` reuses the loopback listener, private directory, PKI, constant-time token check, bounded request parser, turn fences and event encoding described below. Its deadline defaults to 110 seconds. Each accepted request starts a fresh [Codex app-server](https://learn.chatgpt.com/docs/app-server) over private stdio. Both the system text and the conversation travel as text on stdin after preflight. No session is resumed. The bridge discards stderr and never prints RPCs, prompts, sign-in details or provider errors. Only the current turn's final assistant text deltas reach the guest. A matching completed message and successful turn are required for `end_turn`. A refusal, reroute, unexpected item, malformed stream or premature exit cannot complete the exchange. Disconnect and timeout stop the process tree as below.

The bridge counts every incoming Codex message, including RPC replies and notifications that arrive while waiting for a reply. It accepts at most 65,536 per exchange. A reroute fails the exchange even before the turn ID arrives. Empty deltas count toward the limit but send no text. At most 64 events wait for the guest at a time. A second completion of the same assistant message fails the turn.

The [headless CLI](https://learn.chatgpt.com/docs/non-interactive-mode) and [read-only sandbox](https://learn.chatgpt.com/docs/agent-approvals-security) alone still allow tools. The bridge uses the [configuration reference](https://developers.openai.com/codex/config-reference) and the versioned [thread environment contract](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/app-server-protocol/src/protocol/v2/thread.rs). The experimental environment fields require the exact tested release. Recheck isolation before changing that pin.

- A dedicated `CODEX_HOME`, empty working directory and allowlisted environment isolate [ChatGPT sign-in](https://learn.chatgpt.com/docs/auth). The CLI owns credentials. The bridge requires a ChatGPT account and rejects additional configuration layers and managed overrides. It disables history, analytics and feedback and uses an ephemeral thread. Host files remain under the host user's control.
- An installation-local, checked `model_catalog_json` has one model, one effort, one service tier and no tool capabilities. This matters because [the model's tool mode takes precedence over feature flags](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/core/src/tools/mod.rs). The bridge disables shell, code mode, apps, plugins, agents, hooks, image and web tools, supplies no dynamic tools and selects zero environments on both thread and turn. It disables profile skills by path because hiding their listing still permits explicit mentions.
- Before sending guest text it checks the version, configuration, requirements, MCP, hooks, skills, empty environment selection, instruction sources, sandbox, provider, model, effort and service tier. Thread and turn both request tier `priority`. Any unmet condition stops the request. An isolation error means the required configuration could not be established. A model error means the requested model, effort or tier was unavailable or the turn failed. The local catalog cannot prove subscription entitlement. No provider fallback is allowed.

`test_ad14_codex.py` runs host negatives with `codex_standin.py`, then boots the normal agent with its production trust path. The first streamed reply requests `list`, which runs in TempleOS. The next reply depends on seeing its result. The optional offline native probe uses a fresh, unsigned-in home and a loopback Responses fixture. It checks the outgoing model, effort, service tier, empty tool set, rejection of an unsolicited clock call, omission of a planted project instruction and absence of the prompt marker in host state. This does not test live entitlement.

**Live use requires separate approval.** The prior Claude ladder (#444) does not authorize Codex. With explicit approval for one subscription exchange, start the listener on a disposable installation and use the bounded smoke in [Commands.md](Commands.md). Do not run the ladder, migrate a live workspace, retry automatically or use API credit.

## Explicit Claude route and shared transport

This document describes the bridge of [issue #292](https://github.com/AMisljenovic/templeos-rs/issues/292): a host program that lets the guest use the user's Claude subscription. On the host, the Claude Code CLI runs headless, signed in with the subscription; the bridge puts it behind the streamed Messages wire format that `klib::model`'s Anthropic adapter already parses ([AD14-Model.md](AD14-Model.md)). The design decision is I82 in section 10 of [RustPort-Plan.md](RustPort-Plan.md). The user checks separately that the subscription's terms allow this personal bridge.

## Status

Implemented: the host bridge `tools/scripts/claude_bridge.py` with its `--selftest`, the guest provider `klib::model::bridge` with host tests, the bridge mode of the fixture `tools/fixtures/ad14/model.rs`, and the QEMU test `tools/scripts/test_ad14_bridge.py`, which runs the guest against the bridge with the stand-in `tools/scripts/claude_standin.py` in place of the CLI, so no subscription is used. The run against the real subscription is a manual check by the user (the command is in [Commands.md](Commands.md)); with the user's leave an agent ran it on 2026-12-11 (#313): `ok end_turn "pong"`, bridge log `served`. Before judging, the test stops both bridges with `Bridge.stop`, which waits up to 30 s for the request in flight, including the CLI's exit, and then removes its temporary directory, retrying for 10 s while Windows still holds the workspace.

## Parts

| Part | Role |
|---|---|
| `tools/scripts/claude_bridge.py init` | Makes the bridge directory: a TLS root and server certificate, a token, the CLI's workspace, and the two files the guest stores |
| `tools/scripts/claude_bridge.py serve` | The bridge: TLS on `127.0.0.1`, token check, one CLI run per request, the CLI's stream turned into Messages events |
| `klib::model::bridge` | The guest provider: the certificate name, port, file names and the reader of the root file. Requests and responses are `anthropic`'s |
| `tools/fixtures/ad14/model.rs` | With the first argument `bridge`, the fixture uses the bridge instead of the fixture model server |
| `tools/scripts/claude_standin.py` | A stand-in for `claude -p` that checks its flags and working directory and plays scripted runs |
| `tools/scripts/test_ad14_bridge.py` | The QEMU test, and with `--live` the manual run against the real CLI |

Python's standard library is the only dependency of the bridge (decision 2 of `AGENTS.md`); `init` also runs the `openssl` command (3.4 or later, for `-not_before`), as `build_server.py` and the test PKI's `gen.py` already do.

## The bridge directory

`init --dir DIR` makes, by default under `%LOCALAPPDATA%/TempleOS/claude-bridge` (`~/.local/state/TempleOS/claude-bridge` without `LOCALAPPDATA`):

| File | Content |
|---|---|
| `token` | 64 hex digits (256 bits from `secrets`), the guest's credential |
| `server.key`, `server.pem` | The bridge's P-256 key and its certificate for `claude-bridge.internal`, signed by the root |
| `workspace/` | The CLI's working directory; the CLI is offered no tools |
| `guest/Bridge.KEY` | The token again, for the guest |
| `guest/Bridge.CA` | The root certificate's DER in hex digits, for the guest |

The root's private key is made in a temporary directory and deleted after it signs the server certificate, so no further certificate can be issued under the root. The certificates are valid from a day before `init` for ten years. `init` refuses a directory whose `workspace` would be the home directory or hold it, lie inside this repository or hold it, or lie inside any git repository (a `.git` entry in it or a parent), and a directory that already holds a token. Before it writes anything, `init` limits the directory to the current user: mode 0700 on POSIX systems, and on Windows an access list without inherited entries that grants only the current user's SID full control (`icacls /inheritance:r /grant:r`), which every file made in it inherits, wherever the directory lies. The token and guest files are created new (`O_EXCL`, mode 0600), so a file left at their path makes `init` fail instead of being reused.

The user copies `Bridge.KEY` and `Bridge.CA` to the guest's `C:/Modern/Files/`, the file service's top level, which no confined process can name (AD16, [AD16-Policy.md](AD16-Policy.md)), as `Model.KEY` is kept. The at-rest limits of `Model.KEY` in [AD14-Model.md](AD14-Model.md) apply to the token unchanged: every unconfined guest process and anyone with the disk image can read it.

## Authentication (I82)

Both directions are authenticated, with no new code of cryptography:

- The guest authenticates the bridge by TLS: the fixture trusts only the root of `Bridge.CA`, read through `bridge::root`, and verifies the name `claude-bridge.internal` (`bridge::NAME`). A process on the host that took the bridge's port, or another bridge directory's server, fails the handshake, so it never sees the token or a prompt. (Every bridge root carries the same name, so against another bridge's server webpki reports `BadSignature` rather than `UnknownIssuer`.)
- The bridge authenticates the guest by the token, sent as `x-api-key` exactly as an API key is, and compared with `hmac.compare_digest`. The token is checked right after the request head arrives; a wrong or missing token gets `401 authentication_error` before the body is read or anything else is checked, so a caller without it learns nothing about the bridge.

Why both: the bridge must listen on the host's loopback (below), where every local process can connect. The token alone would protect the bridge but would let a local process that took the port first collect the token and the guest's prompts; TLS with a pinned root alone would not stop other local processes from using the subscription through the bridge. The pair reuses what the guest already has: the `tls` crate with a caller-chosen root (AD13) and `Credential`, which never prints and is redacted from every logged line (AD14). The token is not the subscription's session and grants nothing outside the bridge: revoking it is deleting the bridge directory and running `init` again.

## Where it listens

`serve` binds `127.0.0.1` only, port 47821 by default (`bridge::PORT`). QEMU's user network with `restrict=off` lets the guest reach the host's loopback as 10.0.2.2, as AD13's tests use it. No other interface or machine can reach the bridge. `restrict=on` refuses that direct path. A non-reconnecting socket forward is limited to one connection. The [AD24 offline TLS fixture](AD24-First-Driver.md#restricted-mock-transport-and-offline-session-preflight) used `guestfwd` with `reconnect-ms=1000` for two successive connections to a loopback mock on Windows QEMU 11.1.0. That fixture did not exercise the bridge protocol or a live provider.

## What a request may be

The bridge accepts what `anthropic::request` sends and nothing more:

- `POST /v1/messages HTTP/1.1`, a head of at most 16 KiB, no repeated or malformed header, `content-type: application/json`, a `content-length` of at most 4 MiB (the agent's 512 KiB work record JSON-escaped at worst, [AD15-Agent.md](AD15-Agent.md)) and no `transfer-encoding`. The handshake and the head must arrive within 10 seconds of the connection. Once the token and the length are checked, the body may take until the later of that end and 10 seconds plus its length at 128 KiB a second (42 seconds for 4 MiB), for the guest's TCP under QEMU; that stays inside the guest's 120-second exchange, which the upload then shortens.
- A JSON object with `"stream": true`, a model name of 1 to 64 letters, digits and `._:[]-` that starts with a letter or digit, a positive integer `max_tokens`, an optional system prompt of at most 8 KiB (it travels on the command line, which Windows caps at 32,767 characters after quoting), and a conversation of 1 to 129 messages of non-empty text (the agent, which merges adjacent turns of one role, sends at most 127 for its 64 exchanges, so 129 keeps a margin of 2) that alternate from the user to the assistant and end with the user's. No NUL anywhere.

Refusals use the documented error object, which the guest decodes as `Refused`: 401 `authentication_error`, 404 `not_found_error` for another method or path, 400 `invalid_request_error`, 413 `request_too_large`, 429 `rate_limit_error` while another request runs, since the bridge runs one at a time, and 500 `api_error` when the CLI cannot be started. `max_tokens` is checked but not applied; the CLI has no such limit.

`claude -p` takes one prompt, and the bridge keeps no session (below), so a conversation travels as one prompt. A single message is the prompt unchanged. A longer conversation becomes a short instruction to write only the assistant's next reply, followed by each message in order, fenced as `<turn-N role="user|assistant">` ... `</turn-N>`. N is 16 random hex digits chosen per request, so text inside a message cannot close its fence or pose as another turn. This is how the guest agent (AD15), which sends its whole conversation with every exchange, uses the bridge.

## The CLI run

For an accepted request the bridge answers `200` with `content-type: text/event-stream`, a `message_start` and a text block's start, then runs the CLI in `DIR/workspace`, with the prompt on standard input and these arguments (`claude --help` of Claude Code 2.1.339):

| Argument | Effect |
|---|---|
| `-p` | Print mode: one prompt, no interactive session; it skips the workspace trust dialog |
| `--output-format=stream-json --verbose --include-partial-messages` | One JSON object per line, with the model's stream events as they arrive |
| `--model=<model>` | The request's model |
| `--effort=medium` | The pinned effort |
| `--tools=` | No built-in tool is offered to the model (the CLI's `init` line lists `tools: []`): the model only answers, and the guest runs its own tools |
| `--permission-mode=dontAsk`, `--permission-prompts=none` | Anything not allowed is denied; nobody is asked |
| `--restricted` | Removes the code-running tools and WebFetch, ignores the user, project and local settings files, confines file tools to the working directory and refuses `bypassPermissions` |
| `--safe-mode` | Disables `CLAUDE.md` and memory files, skills, plugins, hooks, MCP servers, custom commands and agents; authentication works normally |
| `--strict-mcp-config` | No MCP server, since none is given |
| `--disable-slash-commands` | No skills or commands from the prompt |
| `--no-session-persistence` | No transcript is saved; no session can be resumed |
| `--append-system-prompt=<system>` | The request's system prompt, after Claude Code's own |

Every value is passed as `--flag=value`, so a model name or system prompt cannot become another flag, and the prompt itself travels on standard input. The bridge refuses a CLI path ending in `.cmd` or `.bat`, because `cmd.exe` would parse the arguments again. The CLI gets the bridge's environment without every variable that starts with `ANTHROPIC_` (API keys, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL`, the Foundry settings), `CLAUDE_CODE_USE_` (the Bedrock, Vertex and Foundry switches) or `AWS_BEARER_TOKEN_BEDROCK`. With any of them the CLI would silently bill an API account or another provider instead of the subscription. It also gets no `CLAUDE_CODE_EFFORT_LEVEL`, which would override `--effort`. `CLAUDE_CODE_OAUTH_TOKEN`, a subscription token from `claude setup-token`, stays; otherwise the CLI finds the user's sign-in in its configuration directory as usual. The bridge never reads, copies or passes the credentials itself.

Before each run the bridge removes `.claude`, `.mcp.json` and every `CLAUDE*.md` from the top of the workspace (a link is removed as a link, never followed), so that settings, hooks, MCP servers or instructions that an earlier run wrote there cannot configure the next one, even if `--restricted` or `--safe-mode` did not already ignore them.

The CLI's output is translated, not forwarded: of its lines, only the top-level `stream_event` lines count (a subagent's, with a `parent_tool_use_id`, are dropped). Their `text_delta` deltas become the guest's `content_block_delta` events, with a blank line between the text of two model turns (a turn that called a tool, then the turn after the tool's result). Thinking, tool calls and their input, whole-message lines, the session's `init` line and everything else are dropped. The final `result` line becomes `message_delta` with its stop reason (`end_turn` when it gives none) and `message_stop`, or, when it reports an error, an `error` event `api_error` "Claude Code ended with <subtype>" (`error_result` for an error result whose subtype is `success`, as an API error such as a usage limit reports). The CLI's standard error goes nowhere.

## What the guest can reach on the host

Through the bridge, the guest reaches exactly what the CLI run above can do, and through its prompts it decides what the model asks for:

- The model, under the user's subscription and its usage limits, with any model name the CLI accepts.
- Nothing else: no tool at all (no file access, command execution, web fetch or search), no MCP server, no settings, hooks, plugins or memory files, no earlier session. The bridge's request format carries no tool definitions or files, only text. The user chose this on 2026-12-11, replacing the file tools in `DIR/workspace` that the bridge first offered: the agent runs its tools in the guest (AD15), and host tools would let the model act on the host instead.

These limits are Claude Code's own: the bridge chooses the flags, and Claude Code enforces them. `DIR/workspace` remains the CLI's working directory, and the bridge still cleans it before each run. Claude Code's administrator-managed settings and the hooks of managed plugins still apply, as both `--restricted` and `--safe-mode` state. The CLI keeps its own state in the user's Claude Code configuration directory (sign-in, settings, caches); it saves no transcript of bridge requests.

## Cancellation and deadlines

- **Guest cancel.** A guest cancels by closing the connection, as with any provider (AD14-Model). The guest sends nothing after its request, so the bridge treats any readable byte or close on the socket, or a failed write, as the cancel: it stops, kills the CLI's process tree (`taskkill /T /F` by its PID on Windows, the whole process group elsewhere, also after the CLI itself exited) and logs `cancelled`. While the CLI runs, a send to the guest may block for at most 30 seconds; a guest that stops reading longer is treated as gone.
- **Bridge deadline.** Every CLI run ends `serve --deadline` seconds (600 by default) after it starts. Then the bridge sends an `error` event `timeout_error` "the bridge deadline passed", which the guest decodes as `Failed`, and kills the CLI's tree.
- **Guest deadline.** The guest still bounds each request itself, since call 6 `recv` has no timeout: the fixture gives a bridge request 300 seconds from its connection, ending as `Transport("deadline")`. A caller should set its deadline above the bridge's, so that it sees the bridge's reason.
- **A CLI that ends without a result** (a crash, a refused sign-in) becomes the `error` event `api_error` "Claude Code ended without a result". The guest sees no exit status or error text of the CLI.
- **A CLI that gave its result** gets two seconds to exit on its own before its tree is killed.

## Logging

The bridge prints one line per connection, `bridge: request <n>: <outcome>`: `served`, `cancelled`, `deadline`, `cli failed <subtype>`, `cli ended <status>`, `refused <status> <type>`, `handshake failed` or `connection failed`. It never logs the token, the request's headers or prompts, the CLI's output, its session id, cost or errors, or anything of the subscription's sign-in. The guest's fixture logs only what AD14-Model describes, with the token redacted.

## Running it

```sh
py -I tools/scripts/claude_bridge.py init
py -I tools/scripts/claude_bridge.py serve
```

Then copy `guest/Bridge.KEY` and `guest/Bridge.CA` to `C:/Modern/Files/` on drive C. The guest clients are the fixture and the AD15 agent, which uses the bridge when the model line of its `Agent.CFG` names the host `claude-bridge.internal` ([AD15-Agent.md](AD15-Agent.md)); `test_ad15_ui.py --bridge` runs the agent panel through it. The user's manual check against the real subscription is `test_ad14_bridge.py --live` (see [Commands.md](Commands.md)): it makes a bridge directory in a temporary directory, runs the real `claude` from `PATH`, boots the guest and wants one reply that ends with `end_turn` and contains "pong".

## Tests

`cargo test -p klib --lib -- model::` includes `bridge_root_and_request`: the root file's hex rules and bounds, and the request head the bridge receives.

`py -I tools/scripts/claude_bridge.py --selftest` runs `init` and `serve` in a temporary directory with the stand-in and Python's TLS client, with `ANTHROPIC_API_KEY` set and `CLAUDE.md`, `.mcp.json` and `.claude/settings.json` planted in the workspace: a request while another runs (429), an oversized head (400) and body (413), another path and method (404), a body that is not JSON, nested 100,000 deep, not streamed or with a model name that looks like a flag (400), a good request, a wrong token, an impostor's root, two messages, a conversation of exactly 4 MiB padded with control bytes, which JSON escapes to six bytes each, and one of 1 MiB sent over 13 seconds (both served), a failed, crashed, hanging and cancelled CLI run; that 129 alternating messages parse and 131 are refused; that the workspace checks refuse the home directory and the repository; that the cancelled run and the grandchild it started both stop; that the stand-in found its flags, environment and directory right (no `ANTHROPIC_` variable, no planted file); and that no token or session id reaches the bridge's log.

`py -I tools/scripts/test_ad14_bridge.py` runs the guest in QEMU under WHPX with `-cpu host`, in three boots like `test_ad14_model.py`: two compatibility boots install `target/ad14bridge/disk.img` and store `Bridge.KEY` and `Bridge.CA`, and a modern boot of a `KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https` kernel runs the fixture against the bridge (5-second deadline) and an impostor bridge with its own root and token:

| Case | The stand-in or bridge does | The fixture logs |
|---|---|---|
| good | Two turns: text with multi-byte characters, a tool call and a subagent's text, then text; result `end_turn` | `ok end_turn` and both turns' text without the subagent's (the serial log shows non-ASCII bytes as `?`) |
| badkey | The bridge refuses a wrong token; the CLI never starts | `Refused { status: 401, kind: "authentication_error", ... }` |
| fail | One delta, then an error result | `Failed { kind: "api_error", ... error_during_execution }` |
| crash | One delta, then exit 3 without a result | `Failed { kind: "api_error", message: "Claude Code ended without a result" }` |
| timeout | One delta, then nothing | `Failed { kind: "timeout_error", ... }` after 5 s |
| cancel | Deltas 50 ms apart | `Cancelled` after three; the stand-in's ticks stop |
| impostor | The second bridge, whose root the guest does not trust | `Transport("Tls(InvalidCertificate(BadSignature))")` |

The oracle also wants the redacted request line; neither token nor any of the stand-in's session ids in the serial log or the bridges' output; the kernel's counts equal at the start and the end; every process ended and the NIC stopped; the bridge's log in order; one `handshake failed` in the impostor's log; and the stand-in's own log, which shows that every run it saw had the flags above and a working directory named `workspace` outside any git repository, and that neither badkey nor impostor started it.

## Limits

- On Windows the CLI's tree is found through the CLI's own process, so a process the CLI started is not reached once the CLI itself has exited; POSIX systems kill the whole process group in every case. The stand-in's grandchild shows the tree dies when the CLI is cancelled while running.
- The bridge reads the CLI's output in lines of at most 1 MiB (a longer line arrives in parts that are not JSON and is dropped) into a queue without a bound; the CLI's output rate and the deadline bound it.

- No sessions: the guest sends the whole conversation each time, and the bridge folds it into one fenced prompt, so each exchange costs the whole conversation again and the model sees past turns as quoted text, not as its own messages.
- One request at a time, as `klib::net` holds one TCP connection for the machine anyway.
- `max_tokens` is not enforced, the usage numbers of `message_start` and `message_delta` are zero, and the stop reason is the CLI's (`end_turn` when it gives none).
- The token is stored in plain text on the host and in the guest; see "The bridge directory".
- The system prompt travels on the CLI's command line, which other processes of the host can read (the prompt itself goes on standard input). A system prompt should hold nothing secret.
- Each connection gets a thread that waits at most 10 seconds for its request, and nothing bounds the number of connections: a local process can slow the bridge down, but not use it without the token.
- The CLI's flags were taken from `claude --help` of version 2.1.339; a later version that renames or drops one makes the run fail rather than widen it, except where a flag's meaning changes.
