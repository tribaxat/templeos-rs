# Fleet provider switch plan

Status: implemented (2026-12-15). The rules live in [Fast path item 19](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below); this page keeps the design and invariants.

## Goal

One command switches the whole coordinator fleet between Codex and Claude models. The switch takes effect through the existing same-thread context rollover ([Fast path item 5](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below)), either at each thread's next natural rollover or immediately when the user asks for it.

## Profiles

Both sets live in one place and replace the single Claude table of [Fast path item 19](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below).

| Set | Role | Provider instance | Model ID | Options |
| --- | --- | --- | --- | --- |
| `codex` | Coordinator | `codex` | `gpt-6.2-sol` | `reasoningEffort: medium`, `serviceTier: default` |
| `codex` | Discovery | `codex` | `gpt-6.1-terra` | `reasoningEffort: medium`, `serviceTier: default` |
| `codex` | Monitoring | `codex` | `gpt-6.1-terra` | `reasoningEffort: low`, `serviceTier: default` |
| `codex` | Investigation | `codex` | `gpt-6.2-sol` | `reasoningEffort: high`, `serviceTier: default` |
| `codex` | Implementer and repairs | `codex` | `gpt-6.3-astra` | `reasoningEffort: medium`, `serviceTier: default` |
| `codex` | Independent reviewer and rechecks | `codex` | `gpt-6.2-sol` | `reasoningEffort: high`, `serviceTier: default` |
| `claude` | Coordinator and discovery | `claudeAgent` | `claude-sonnet-5-6` | `effort: medium` |
| `claude` | Implementer and repairs | `claudeAgent` | `claude-opus-5-6` | `effort: medium`, `fastMode: false` |
| `claude` | Independent reviewer and rechecks | `claudeAgent` | `claude-sonnet-5-6` | `effort: high` |

T3 uses `serviceTier: default` for Standard speed. The three extra Codex assignments are read-only and follow Fast path item 19.

Reselecting Codex refreshes stale role settings while preserving pending rollovers.

- The Claude reviewer passes `high` explicitly instead of omitting effort. Sonnet 5.6 already defaults to `high`, so behaviour is unchanged until that default moves.

## Command

```
py -I tools/scripts/fleet_profile.py show
py -I tools/scripts/fleet_profile.py set codex|claude [--now]
py -I tools/scripts/fleet_profile.py resolve ROLE      # see roles above
```

- `show` prints the active set, the time and author of the last switch, and whether `--now` is pending.
- `set` writes the active set. Without `--now` each thread moves at its next rollover or dispatch. With `--now` the coordinator rolls itself over at its next safe boundary and asks each owner to roll over at its next safe boundary.
- `resolve` prints the `providerInstanceId`, `model` and `options` JSON for one role of the active set. The coordinator pastes this into `delegate_task` `target` and `t3_thread_configure` `modelSelection` instead of copying a table by hand.

In chat the user runs `/fleet set codex|claude [--now]`, which calls the same script and tells the coordinator thread. The user can also ask the coordinator directly to switch. See [Commands](Commands.md).

### Where the state lives

- Both profile sets are a constant in `fleet_profile.py`, the single source; item 19 shows the same table for readers.
- The active selection is a `fleetProfile` record in the coordinator ledger, written under the existing dispatch lock: `{ "set", "since", "by", "applyNow", "previous", "pending": ["coordinator", "owners"], "roles" }`. The coordinator narrows `pending` to the thread IDs still on the old set and removes each when it moves. The first `set` replaces the old `modelPolicy` record with a pointer to `fleetProfile`. A ledger without `fleetProfile` runs the Claude set.
- `--ledger PATH` points at another ledger, like `preview_status.py`. Reselecting the active set without `--now` preserves pending work and refreshes the Codex role snapshot if applicable.

## How the switch is applied

The coordinator does this on every scheduled tick, after the usual preflight. Nothing runs if the active set has not changed and `pending` is empty.

1. **Check availability.** Call `orchestrator_capabilities` once and confirm every model and option of the new set. If one is missing, keep the old set active, record the blocker and report it. Do not substitute another model.
2. **New work.** Every new implementer delegate, review and recheck uses `resolve ROLE` from the new set at once. Fresh delegates need no rollover.
3. **Owners (implementers with work in progress).** At the owner's next safe boundary (never during a gate, VM run or atomic edit), request the standard implementation handoff, then call `t3_thread_configure` on the owner's thread with the implementer `modelSelection`, then queue the existing same-thread `t3_thread_send` with `mode: queue`, `freshContext: true` and a stable `clientRequestId`. The worktree, branch, PR and repair counters stay. Without `--now` this happens only when the owner would roll over anyway (Fast path item 5) or finishes its task.
4. **Running reviews** finish on the model they started with, as today. Rechecks use the new set.
5. **The coordinator itself** moves last, after step 3 is queued for every owner that is due. It writes its normal rollover handoff (item 15 cleanup first), configures its own thread with the coordinator `modelSelection`, and queues its fresh session the same way. Without `--now` it waits for the coordinator threshold in Fast path item 5.
6. **Schedule.** The scheduled prompt names `fleet_profile.py resolve` instead of literal models, so the schedule needs no edit on a switch. It is updated once when this plan lands.
7. **Verify and record.** After each fresh session starts, `t3_thread_configure` (read form) on the thread must show the new provider and model. Remove the thread from `pending`. Ledger task records keep the model that actually ran each turn, as historical evidence.

### Invariants

- One T3 thread per role holder before and after the switch; only its provider session changes.
- At no time are two writers on one worktree.
- A thread is never configured while a turn is running.
- A failed configure or send leaves the thread on its old model and in `pending`, and the next tick retries once under the existing "reconcile ambiguous sends" rule.
- A mixed fleet during the transition is normal and is reported by `/fleet`, not treated as drift.

### Quota and blocks

Quota stops follow "Provider usage-window recovery" unchanged. A quota stop does not switch providers by itself; the user decides with `set`. Switching away from a quota-stopped provider is allowed: the stopped owner moves at its resume point instead of waiting for the reset. A provider content or safety block still stops the affected task; switching does not clear it without the user's permission.

## Where it is wired in

| File | Role |
| --- | --- |
| `tools/scripts/fleet_profile.py` | Profile constant, `show`, `set`, `resolve`, ledger write under the dispatch lock, and `--self-test`. |
| `docs/Coordination-Policy.md` | Item 19 and "Coordinator context rollover" (configure before the fresh send). |
| `.agents/skills/templeos-coordinator/SKILL.md` | Resolve every launch, configure and rollover model; switch on request. |
| `.agents/skills/templeos-fleet/SKILL.md` | `/fleet set` and the active set in every report. |

The external `~/.codex/skills/t3-task-coordinator/` skill keeps its own Codex table, which item 19 already overrides. Its `agents/openai.yaml` default prompt still says "medium" for the coordinator; the user may update it locally, but the repository rule wins either way.

## Not included

- No automatic provider failover on quota or errors.
- No per-role mixing (for example Claude implementers with Codex reviewers). The table supports it later by adding a set; nobody has asked for it.
- No change to context thresholds per provider.

## Acceptance

1. `fleet_profile.py --self-test` passes. It covers both sets, a no-op re-set, the held lock, unknown names and a missing ledger.
2. `resolve reviewer --set claude` prints `claudeAgent`, `claude-sonnet-5-6`, `{"effort": "high"}`; `resolve coordinator --set codex` prints `codex`, `gpt-6.2-sol`, `{"reasoningEffort": "medium", "serviceTier": "default"}`.
3. A live trial with one owner and the coordinator: after `set codex --now`, both threads keep their T3 IDs and worktree, `t3_thread_configure` shows the Codex models, and the owner's next commit lands on the same branch.
4. `py -I tools/scripts/check_docs.py` passes.
