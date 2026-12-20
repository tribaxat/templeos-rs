# AD34.5 subscription sign-in inside Eve

The developer image supports direct ChatGPT plan access through Agent
Panel in QEMU. A Claude subscription still requires a different route.
The [original assessment](https://github.com/AMisljenovic/templeos-rs/issues/626)
at `59ab6f2d` on 2026-12-16 covered the two official coding clients.
[D34](Agent-Desktop-Plan.md#phase-135-eve-ai-independence) permits one
external login approval. Eve must then maintain the account and run each
turn with host services off.

## Agent Panel

Open a project in the installed developer desktop, then press **Ctrl+K**
and **4**. The [setup instructions](Commands.md#chatgpt-in-agent-panel)
cover the host helper, first pairing and later sign-ins. The
[account chooser](screenshots/2026-12-20-114436-ad15-chatgpt-accounts.png)
shows the billing method, model, build location and data sent. Eve
supports four independent registrations. Choose an empty slot to add
another account or workspace. Selecting an existing slot repeats browser
approval for the issued client. The account label combines the slot
number and an abbreviated identity digest. **F**, then **Y**, forgets
the selected registration in Eve. Disconnect the app separately in
ChatGPT settings to remove its remote permission.

### What the helper does

The [one-shot helper](../tools/scripts/chatgpt_signin.py) binds only to
IPv4 loopback on the QEMU computer. It stores its local TLS identity in
the current user's `TempleOS/chatgpt-signin` application data directory.
The public pairing code is the first 16 bytes of the SHA-256 digest of
the DER certificate, displayed in hex. The guest requests that public
certificate at `10.0.2.2:47823`, checks the fingerprint before starting
TLS, then verifies the helper name. A replacement certificate needs
explicit pairing with **P**. Never pair a code supplied by a project
or model. The host's private key stays on the host.

The [guest](../tools/apps/chatgpt/mod.rs) creates fresh state, a nonce
and a PKCE verifier. The browser page and the guest display the first
eight hex digits of the authorization request digest so the user can
match them. The helper accepts one callback at
`http://127.0.0.1:47824/auth/callback`, checks state and registration
and returns the code over the guest's TLS connection. It also supplies
IPv4 routing hints because the guest resolver skips CNAME records.
The live helper closes before inference. It never receives the verifier,
provider tokens, user prompts or tool results.

Agent verifies the public origins with Mozilla roots, checks the discovery
document, exchanges the code directly with OpenAI and checks the identity
signature against OpenAI's signing keys. The issuer, nonce, lifetime and
audience must match. Multiple audiences also require the matching
authorized party. Both `resource.invoke` and `chatgpt.tokens.use.direct`
must be granted. A signed identity alone cannot fund a turn. The
[ready page](screenshots/2026-12-20-114615-ad15-chatgpt-ready.png)
identifies the selected account. No user instruction is sent by sign-in.

### Registration and session lifetime

The top-level `ChatGPT.ID` contains the line `eve-chatgpt 1`, an opaque
UUIDv4 host URI, the public helper pin or a dash, then at most four
space-separated rows of zero-based slot, issued client ID and hex identity
digest. The digest binds host, client and verified subject. This file
holds no email or token. The host ID is saved before authorization.
Agent checks the selected registration snapshot before sign-in and
before replacing it with a single file-service transaction. Corrupt
metadata, a different verified identity or a failed save stops sign-in.
The file is outside confined workspaces and exports. As with API slots,
unconfined programs and disk owners are trusted. They can change or roll
back metadata. Do not clone a registered disk as a new installation.

The account session lives only in the project's Agent process. A token
that would expire during the next exchange is renewed before that
exchange. The existing project deadline still applies. **Esc** during
approval, a switch, expiry and shutdown stop new work. **Ctrl+K** locks
and signs out, including during a turn. A lock discards a late success.
Agent attempts to revoke the latest refresh token before releasing it.
On a lost token reply, interrupted rotation, uncertain sign-out, forced
termination or power loss, check access in ChatGPT settings. Reopening
the project or rebooting requires fresh authorization.

### Workspace tools and verification

The [plan adapter](../tools/apps/chatgpt/response.rs) sends a bounded
conversation to the public Responses API with streaming on and storage
off. It exposes only the namespaced `eve.workspace` function and allows
one function invocation per reply. It verifies the event stream and HTTP
framing before accepting the command. Plain assistant text cannot supply
a tool. The existing [AD15 work record](AD15-Agent.md#native-call-records)
binds the call ID to the real output. The [guest result](screenshots/2026-12-20-114745-ad15-chatgpt-reply.png)
uses the ordinary workspace limits, cancellation and confirmation rules.
The plan never selects another account or API billing after a refusal,
unavailable model or limit.

On 2026-12-20 the user approved one live panel sign-in and at most two
short requests. WHPX run `20261220-115243-34460-0` at `06a8d9e8` used a
freshly installed test disk with the AD15 supervisor. The smoke build
allowed only one `list` and at most two requests. The helper bound the
approval to that guest's request digest. The guest verified the grant,
executed the list, sent its result to GPT-6.2 Sol, received `EVE_OK` and
confirmed sign-out. Both requests used the ChatGPT plan. The test did not
inspect credit balances. The serial log SHA-256 was
`bb440b2c7a670a3738a30360baa12e4b8e81b17d593031122108c20973d8c79b`.
The following lines omit account data.

```text
proc 1: panel chatgpt ready
proc 1: panel agent agent exchange 1 inference remote model gpt-6.2-sol at api.openai.com:443 using ChatGPT plan
proc 1: panel agent agent tool 1 list location guest deadline 5s
proc 1: panel agent agent result 1 success
proc 1: panel agent agent exchange 2 inference remote model gpt-6.2-sol at api.openai.com:443 using ChatGPT plan
proc 1: panel agent agent say EVE_OK
proc 1: panel agent agent native chatgpt signed out
proc 1: sup AgentPanel exit 0
```

Account switching, refresh, cancellation and stricter stream rejection
are verified with synthetic data. No live reauthorization or real account
refresh was attempted. The three panel screenshots above use fixtures.

## Direct ChatGPT plan prototype

The [standalone account window](../tools/prototypes/siwc/guest.rs) tests
[OpenAI's open-source sign-in flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in).
This is a separate option from running the Codex app-server. The window
runs separately from Agent Panel under the modern kernel in QEMU.
See the [test commands](Commands.md#chatgpt-plan-prototype).

The [offline screen](screenshots/2026-12-20-104454-siwc-start.png) uses
a local test issuer, signing key and one restricted QEMU forwarding rule.
The test browser follows the same loopback routes as the real browser.
The fixture rotates the refresh token before the first turn. It checks
which token was used for the request and for [sign-out](screenshots/2026-12-20-104727-siwc-end.png).
The screenshots show synthetic data only.

For a live run the launcher resolves IPv4 addresses on the host because
[Eve's resolver](AD13-IP-Stack.md#scope) skips CNAME targets. Eve verifies
the fixed OpenAI host names with the Mozilla roots. It checks the discovery
document and fetches the public signing keys over HTTPS.

1. The launcher makes a disposable VM with its own opaque host ID. Eve
   creates fresh state, nonce and PKCE verifier. It sends the challenge and
   public authorization parameters over TLS to the [browser helper](../tools/scripts/chatgpt_signin.py).
   The test image trusts a per-run local certificate for this channel alone.
2. The helper matches the request digest to this VM and offers a browser
   page on the same computer. Only the user can approve in the real browser.
   The helper checks the loopback callback and returns the one-time result
   over the pending connection. It has no model or token endpoint.
3. [Eve](../tools/apps/chatgpt/oauth.rs) checks state again, exchanges
   the code with the issued client ID and verifier, and checks the signed
   identity, issuer, audience, time and nonce. The grant must include
   `resource.invoke` and `chatgpt.tokens.use.direct`. Identity alone
   gives no access to inference.
4. Eve sends [one fixed text request](../tools/prototypes/siwc/turn.rs)
   to the [public Responses endpoint](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)
   with storage off and streaming on. No tools, files, previous messages,
   API keys, alternative providers or automatic retries are involved.
   Eve checks the expected text from deltas against a completed assistant
   message in the stream or final output. The created and completed
   responses must have the same ID. A late failure or truncated body fails
   the test. This reader accepts one JSON data line per event and checks
   the full bounded body before reporting success.
5. Eve attempts [revocation](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions#end-the-renewable-session)
   even when a later check fails. Local session cleanup and remote
   confirmation have separate results. On an interrupted or unconfirmed
   sign-out, disconnect the app in ChatGPT settings.

The guest has no persistent data disk. Each run creates a fresh disposable
installation with a new host ID. Credentials live in memory. The host,
browser, kernel and live VM memory are trusted. Sign-out ends a renewable
session and can leave an app registration in ChatGPT settings. Repeated
prototype runs may create separate registrations. The panel integration
above handles accounts and workspace tools. Neither path establishes a
browser callback on standalone hardware.

### Live QEMU evidence

On `173f88f2`, WHPX run `20261220-110225-5352-0` used GPT-6.2 Sol
with the user's browser approval. The companion shut down after the
callback. The guest sent its own token, Responses and revocation requests.
The only uncommitted diff recorded in the run was the screenshot gallery.
The RAM image SHA-256 was
`c2c90ead5ef826d92769c8620c483cc062fba5f48bfd1cc46aa162e2882a24fe`.
Selected lines of the guest serial log follow.

```text
proc 1: siwc callback matched
proc 1: OIDC verified an audience list
proc 1: siwc identity verified
proc 1: siwc plan authorized
proc 1: siwc dispatch once
proc 1: Responses HTTP 200 media absent
proc 1: Responses metadata events 1
proc 1: siwc completed EVE_OK
proc 1: siwc local session cleared
proc 1: siwc revocation confirmed
proc 1: siwc finished
proc 1 exit 0
net: pass case=https rx=85 tx=67 freed=25
```

The [OpenAI client](https://github.com/openai/sign-in-with-chatgpt-devkit/blob/main/packages/local/src/responses.ts)
allows absent Content-Type on this route. The guest still rejects a
conflicting media type. One extra metadata event was ignored. Earlier
tests stopped at the identity check or after HTTP 200 before confirming
a complete reply. Across the approved attempts, three prompts were
dispatched and only the last reply was verified. All four token exchanges
had confirmed revocation. A separate waiting test was cancelled before
any callback. No live long-term refresh, quota balance or billing total
was tested.

After the live run, `90299bec` tightened the reply checks. The live
revision required the exact streamed text and a completion event but
could accept missing IDs or a missing message snapshot. The revised
checks were exercised only with synthetic data. No response body was
retained for replay.

### Offline QEMU evidence

On `90299bec`, run `20261220-110929-36508-0` started with an
isolated simulated issuer. The guest checked the signature and audience
list, rotated the synthetic token, sent one request with the replacement,
verified the completed message and revoked the replacement. It exited
with status 0. Frame and handle counts returned to their initial values.
The fixture found none of its sampled credentials in the run artifacts.
Both window captures matched the archived prototype at 1280 by 800.

The negative scenarios are individual boots. A pass requires a guest
refusal, the expected request counts at the fixture and clean VM shutdown.

| Scenario | Expected evidence |
|---|---|
| Cancel, deny or stale state | No token exchange and no model request |
| Bad signature, mismatched nonce, expired identity or missing plan access | No model request. The returned refresh token is revoked |
| Cut token exchange | No model request. The guest reports that remote revocation is unconfirmed |
| Truncated stream or late limit error | No completed reply even after the expected text arrives |
| Revocation service unavailable | Two revocation attempts. The local session is cleared and the remote outcome stays unconfirmed |

The Windows QEMU socket backend reported `WSAEventSelect` warnings during
restricted forwarding. Each successful result required the actual guest
and fixture checks above. The production client has no such forwarding rule.

## What the installed agent can do

[The agent](../tools/apps/agent.rs) selects a model transport from its
configuration, reads a credential file and bounds the exchange with
cancellation and deadlines. [The adapters](../klib/src/model.rs) cover
Anthropic Messages, OpenAI Responses and the bridge. The installed
[AD14 fixtures](AD14-Model.md) exercise streamed API requests over TLS.
The early live Anthropic API smoke ran on the host. Later live tests
also reached both providers directly from installed Eve.

- For [#622](https://github.com/AMisljenovic/templeos-rs/issues/622),
  [PR #699](https://github.com/AMisljenovic/templeos-rs/pull/699) records
  a successful `claude-haiku-5-5` reply in installed QEMU with host
  services off. The first billed attempt stopped at the token limit.
- For [#623](https://github.com/AMisljenovic/templeos-rs/issues/623),
  [PR #704](https://github.com/AMisljenovic/templeos-rs/pull/704) tested
  Responses with fixtures. A separate installed Eve run verified the
  OpenAI endpoint over HTTPS on [tested commit `7635fa3b`](https://github.com/AMisljenovic/templeos-rs/commit/7635fa3ba1b40774a782d49504ec8008853993f1).
  These selected lines come from the sanitized live log.

  ```text
  agent exchange 1 inference remote model gpt-5.4-nano-2026-03-17 at api.openai.com:443
  agent say [redacted reply line, 152 chars]
  agent end waiting the model waits for the user
  net: pass case=https rx=30 tx=20 freed=25
  ```

These live replies establish direct API access only. API billing requires
separate approval and must never be selected as a subscription fallback.

[Codex](https://github.com/AMisljenovic/templeos-rs/issues/540) and
[Claude Code](https://github.com/AMisljenovic/templeos-rs/issues/292)
run on the host in [AD14](AD14-Bridge.md). The guest token and pinned
certificate authenticate the bridge connection. The provider session
stays on the host. The [OpenCode experiment](https://github.com/AMisljenovic/templeos-rs/issues/618)
also used a Windows process and scripted inference. Removing those
processes removes the clients that would handle sign-in and inference.
Never import their sessions.

## Shared runtime boundary

Eve runs [protected applications](AD6-Process-Contract.md) built as
[`no_std` static PIEs for `x86_64-unknown-none`](../tools/apps/AGENTS.md).
Eve supplies [channel-backed standard streams](AD7-Services.md) through
the child's start block. A matching CPU and an ELF loader do not supply
Linux system calls or a Unix user profile. Measure memory separately.
The default process grant is 16 MiB and the providers quote whole-system
requirements.
[Phase 15](Agent-Desktop-Plan.md#phase-15-third-party-wasi-applications)
describes a compiler-oriented WASI runtime and an optional browser.
Neither an upstream WASI client nor an installed browser capable of
provider sign-in and redirects was established.

The installed Responses fixture covers cancellation, retry and recovery
of a tool result across reboot. It never cancels a pending OAuth grant
or refreshes an account. The plaintext model key file cannot protect a
refresh token. Keep login state out of projects, exports, logs and work
records. Session-only access must disappear on restart. Optional persistence
requires independent unlock and safe replacement under AD34.3.

## Codex with ChatGPT

**Blocked at client launch.** OpenAI documents an app-server integration
for custom frontends. No supported Eve build or verified guest port was
identified. The following upstream sources were checked on 2026-12-16.

**Authentication scope.** [OpenAI's app-server guidance](https://developers.openai.com/codex/app-server/#auth-endpoints)
allows existing local or open-source applications already using app-server
authentication to continue doing so. OpenAI has never permitted that
authentication for commercial or hosted services. It recommends migrating
to [Sign in with ChatGPT](https://developers.openai.com/siwc) for greater
user visibility and control over usage and offers it for those services.
The Agent Panel uses the public plan grant above. Confirm eligibility
before pursuing the separate app-server protocol below.

**Platform and distribution.** The [installation guide](https://github.com/openai/codex/blob/main/docs/install.md)
lists macOS 12+, Ubuntu 20.04+, Debian 10+ and Windows 11 via WSL2,
with 4 GB minimum RAM. The [CLI distribution](https://github.com/openai/codex#installing-and-running-codex-cli)
also provides Windows installation and Linux musl builds. Even a static
Linux build needs the Linux ABI. The [Apache 2.0 license](https://github.com/openai/codex/blob/main/LICENSE)
allows porting subject to its terms. For distribution include the license,
mark modified files, retain applicable notices and carry required NOTICE
attributions. Review bundled dependencies separately. Source licensing
does not establish service access or support for a modified client.

**Authorization.** Under [OpenAI authentication](https://developers.openai.com/codex/auth/),
check ChatGPT entitlement, workspace policy and whether the user or admin
has enabled beta device login. In the [app-server protocol](https://developers.openai.com/codex/app-server/),
start `account/login/start` with `chatgptDeviceCode`. Eve can display
`verificationUrl` and `userCode` for one phone approval. The server must
stay in Eve to finish the exchange. Match `account/login/completed` to the
current `loginId` and confirm the account and plan with `account/read`.
The `chatgpt` browser alternative opens `authUrl` and returns to the
server's localhost callback. Opening that URL on a phone alone would
send the redirect to the phone. Eve lacks a proven browser and callback
pair. Neither route authorizes API-key spending.

**Ongoing inference.** Port or obtain a supported build and verify the
[server runtime](https://github.com/openai/codex/blob/main/codex-rs/app-server/Cargo.toml),
including Tokio I/O, processes, timers, filesystem, HTTPS and platform
isolation. Adapt Eve's channels to the runtime's standard streams. Frame
JSON-RPC by newline (JSONL) across 4,096-byte message boundaries, handle
multiple lines per message and keep standard error separate. First prove
an offline launch and `initialize` / `initialized` handshake.
Then prove managed refresh and `thread/start`, `turn/start`, streamed
events and terminal `turn/completed` inside Eve. Preserve Eve's tool and
workspace authority. Keep credentials in the server's ephemeral store
for session tests and exclude automatic fallback to plaintext storage.
Use `account/login/cancel` for pending login, `turn/interrupt` for a
running turn and `account/logout` for sign-out. Race cancellation against
completion. A [`notFound` cancellation result](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/src/protocol/v2/account.rs)
can mean login already finished. Read actual account state after cancellation
and any late completion. Isolate attempts so only the cancelled attempt's
session is discarded. Verify a newer login survives even for the same
account. Never issue a blanket logout against a newer session.
Never pass Codex's own session to either Responses adapter.

## Claude subscriptions

**Blocked at platform support and integration scope.** The documented
option is for the user to operate Anthropic's own client. No supported
Eve binary or separate Anthropic agreement for an Eve agent integration
was established. These sources were checked on 2026-12-16.

**Platform and runtime.** [Claude Code requirements](https://code.claude.com/docs/en/setup#system-requirements)
list macOS 13+, Windows 10 1809+ or Server 2019+, Ubuntu 20.04+,
Debian 10+ or Alpine 3.19+, x64 or ARM64, at least 4 GB RAM, internet
access in a supported location and Bash, Zsh, PowerShell or CMD.
Eve's terminal supplies neither a listed OS environment nor a verified
shell and runtime for that binary. First obtain a supported distribution
that runs unchanged inside Eve and verify launch, storage isolation,
network access and process cancellation offline or with local fixtures.

**Distribution and account policy.** Under [Anthropic's product and credential rules](https://code.claude.com/docs/en/legal-and-compliance),
absent a different agreement, offering the client in a product requires
accepting the [Commercial Terms](https://www.anthropic.com/legal/commercial-terms).
Run the published binary unchanged, preserve every built-in authentication
option, respect branding limits and let end users authenticate and pay
directly under their own applicable terms. Do not pay for usage on users'
behalf, resell it or act as an intermediary. Individual plans have
[Consumer Terms](https://www.anthropic.com/legal/consumer-terms).
Confirm the distributor can meet those conditions before packaging.

**Authorization and inference.** [Claude Code login](https://code.claude.com/docs/en/authentication)
opens a browser. The user can copy the URL and, when offered, paste the
returned code directly into Claude Code. Verify that flow with a phone
before relying on it. Only the official client may manage its session,
including protected profile storage, refresh and logout. Prove that the
client can make its own turn under the selected subscription. Hosting
that client grants no permission to offer Claude.ai login in Agent Panel,
handle tokens or route users' plan usage through Eve's own agent.
That integration would need explicit Anthropic authorization covering
the client, authentication, distribution and ongoing requests. API or
cloud-provider developer access has separate billing.

## Acceptance for installed Eve

The original client assessment was a source and documentation review.
The panel and prototype evidence above covers specific QEMU scenarios.
New routes and other environments still need the following tests.
Recheck provider terms and platform support for each candidate.

1. Boot installed Eve in QEMU with ordinary internet and all host agents,
   proxies, bridges, model fixtures and build services off. Check that an
   unsupported route stays unavailable and manual work remains usable.
2. With explicit account approval, sign in from a clean profile. Verify
   the intended identity, plan and billing mode. Cancel, deny and let a
   fresh attempt expire in separate runs. Retry and deliver stale success
   after cancellation or account switch. Confirm no failed attempt leaves
   a usable session, including in the client cache after restart.
3. Test an expired Claude subscription login that cannot refresh with
   another saved credential available. [Claude Code may use that credential](https://code.claude.com/docs/en/authentication)
   and bill its organization. Verify that work stops before any alternate
   request or charge and requires explicit sign-in again. Keep every
   built-in authentication choice intact. If the unchanged supported
   client cannot enforce this boundary, keep the route unavailable.
4. With separate usage and cost approval, verify one bounded streamed
   reply from the intended provider. Check interruption and late output
   without repeating tools, changing account or falling back to API billing.
5. Restart and verify session loss or explicitly unlocked recovery and
   refresh. Sign out during pending work, reject late results and reboot.
   Confirm no account can resume without fresh authorization and no secret
   appears in diagnostics or exports.
