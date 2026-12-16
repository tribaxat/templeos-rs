# AD34.5 subscription sign-in inside Eve

Keep both subscription choices unavailable in installed Eve. This
[assessment](https://github.com/AMisljenovic/templeos-rs/issues/626)
applies to [D34](Agent-Desktop-Plan.md#phase-135-eve-ai-independence)
at `59ab6f2d` on 2026-12-16. A phone may approve a login once. Eve must
then maintain the account and run each turn with host services off.

## What the installed agent can do

[The agent](../tools/apps/agent.rs) selects a model transport from its
configuration, reads a credential file and bounds the exchange with
cancellation and deadlines. [The adapters](../klib/src/model.rs) cover
Anthropic Messages, OpenAI Responses and the bridge. The installed
[AD14 fixtures](AD14-Model.md) exercise streamed API requests over TLS.
The documented live Anthropic API smoke ran on the host. Neither exercise
establishes subscription access. Direct API keys require separate billing
approval and must never be selected as a fallback.

[Codex](https://github.com/AMisljenovic/templeos-rs/issues/540) and
[Claude Code](https://github.com/AMisljenovic/templeos-rs/issues/292)
run on the host in [AD14](AD14-Bridge.md). The guest token and pinned
certificate authenticate the bridge connection. The provider session
stays on the host. The [OpenCode experiment](https://github.com/AMisljenovic/templeos-rs/issues/618)
also used a Windows process and scripted inference. Removing those
processes removes the clients that would handle sign-in and inference.
Never import their sessions.
