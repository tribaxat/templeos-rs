# Fleet self-healing and neutral bridge plan

Status: proposal accepted 2026-12-17. FA1 (checkpoints, #714) and FA4 (lane release and reaping, #715) merged 2026-12-17; the policy and the coordinator tick use them. FA2 (`rollover.py`), FA3 and FA5 (`fleet_watch.py`) are implemented on branch `fa2-fa3-fleet-watch`. That branch also lets checkpoints accept real T3 thread ids, which contain `:` and `%`. The watchdog's T3 scheduled task is created after merge. NB1 and NB2 are open. Baseline `fd1ff7f8`.

## Goal and scope

When a provider reaches its usage limit, when a context rollover is due, or when the user switches the fleet, every coordinator, implementer and reviewer continues from fresh context without manual repair. VM lanes are released without the user. The Eve subscription bridge follows the fleet switch.

In scope: rollover that does not depend on the outgoing model, detection of quota stops and stalled threads, automatic lane release, parent-link checks, and one neutral bridge that follows `/fleet set`. Out of scope: the role models of [Fast path item 19](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below), the credential work of #624 and #625, and Phase 8.

## Evidence (2026-12-17)

1. Since 2026-12-16 the fleet runs the Codex set. On 2026-12-17 the coordinator fails each scheduled run within seconds with a Codex usage limit that resets on 2026-12-23. The schedule stays enabled and the user is not told. The external skill says to wait for the reset.
2. The owners of #624 and #698 stopped on the same limit at 07:11Z while the ledger still granted them lanes 3 and 1. Only the coordinator could release them. The user released them by hand at 17:25Z.
3. On 2026-12-14 the fleet switch to Claude changed the model of five owners and the coordinator without a fresh session. The coordinator kept 283,000 tokens of context. Nothing checked that a new provider session started.
4. On 2026-12-14 two owners looked stuck for over 90 minutes. They were waiting on long gates. Nothing distinguishes a slow gate from a stalled thread.
5. Between 2026-12-09 and 2026-12-12 successor coordinators were new threads, so earlier children stayed under the old parent. Same-thread rollover (item 5) fixed this. All recent `delegate_task` children have the coordinator as parent.
6. `tools/scripts/verification.py` releases only a secondary lane; the primary lane is released by hand. `workflow_ops.py check` notices lane changes but never reclaims a lane.
7. The guest names the bridge `claude-bridge.internal` (`klib/src/model.rs:173`, `tools/apps/agent.rs:1606`) for both providers. Each bridge has its own port, key and root, so a switch rewrites every installed disk with two compatibility boots (`bridge_profile.py guest`). The fleet switch does not touch the bridge.

Not checked: threads older than the newest hundred, reviewer-only stalls, and whether the ledger's `slotAudit` reclaimed lanes earlier.

## Decisions (user, 2026-12-17)

1. The Codex bridge keeps `gpt-6.2-sol` at high effort with service tier `priority`. The Claude bridge runs `claude-sonnet-5-6` at medium effort (I82g).
2. A quota stop is detected automatically. The user is asked once before the fleet switches provider. This replaces "A quota stop never switches by itself" in item 19.
3. `fleet_profile.py set` also switches the bridge profile.
4. One neutral bridge replaces the two guest-visible bridges.
5. While the coordinator's provider is exhausted, the watchdog pauses the coordinator schedule and re-enables it after the switch.
6. The watchdog runs as a T3 scheduled task on the other provider's least costly model. It runs a script and messages the user only on an event.
7. The guest accepts both `model-bridge.internal` and the legacy `claude-bridge.internal` until every disk is provisioned again; the bridge certificate carries both names.

## Steps

### FA1 Checkpoints replace outgoing handoffs

Each owner, reviewer and the coordinator rewrites `checkpoints/<thread>.json` next to the ledger after every commit, gate result, review result and pull request event: branch, head, pull request, gate results, lane and next action. A rollover sends the fresh session a pointer to its checkpoint, so the outgoing model writes nothing. Writes are atomic. A fresh session compares the recorded head with `git rev-parse` and the pull request head and reconciles any difference. Acceptance: a stopped owner continues on the other provider from its checkpoint alone. Blocks FA2 and FA3.

### FA2 Verified rollover

`tools/scripts/rollover.py` prints the ordered calls (no active turn, `t3_thread_configure` with `fleet_profile.py resolve ROLE`, `t3_thread_send` with `freshContext: true` and the checkpoint pointer) and `verify THREAD` fails unless a new provider session started after the send with occupancy well below the old value. A model-only switch is a failure that is repaired by resending the fresh session. Acceptance: fixture databases for a model-only switch fail and a real fresh session passes. Waits for FA1.

### FA3 Quota and stall watchdog

`tools/scripts/fleet_watch.py` reads run errors and turn activity from T3's state database and classifies each fleet thread as `quota` (usage-limit text and reset time), `stuck` (no turn and no process for longer than the bound while it holds a lane or owes a report), `slow-gate` (a QEMU or Cargo process alive in its run directory) or `ok`. An unreadable schema reports `unknown`. On a quota stop of the coordinator's provider it pauses the schedule and messages the user once with the reset time, affected threads and the exact `/fleet set` command. After the user agrees, FA2 moves every thread from its checkpoint. A stuck owner gets one resume message. Events are deduplicated, a reset that passes first cancels the alert, and a slow gate is never stuck. `--orphans` reports fleet threads whose parent is not the coordinator (FA5). Waits for FA1.

### FA4 Lanes release themselves

`verification.py` gains `release(owner)` for owners to free their own lane at the focused checkpoint, at pull request ready or when blocked, and `reap()`, run by `workflow_ops.py check` and FA3. `reap()` frees a lane only when the owner has no active turn, no process uses that lane's run directory, and the owner's last run ended with an error, a usage limit or completion. A secondary lane is freed with its primary. Never free a lane while its VM runs, and never infer a grant from idle processes. Acceptance: fixture ledgers with lanes granted to stopped owners are reaped and a lane with a live QEMU process is kept. Independent of FA1.

### FA5 Parent-link check

Part of FA3: the coordinator runs `fleet_watch.py --orphans` after each dispatch and rollover. It reports and never moves threads.

### NB1 One neutral bridge

A front listener `tools/scripts/model_bridge.py` on one port with one key and root serves the TLS name `model-bridge.internal`. `claude_bridge.py` and `codex_bridge.py` become its backends and keep their pins and isolation checks. The guest's model line requests `bridge`; the front reads the active profile on each request. A concrete model name is accepted only when it equals the active profile's model; any other gets 400. A request in flight finishes on its backend; a backend that is not initialized or signed in returns 503 without fallback. The guest accepts the legacy name. Disks are provisioned once. Security review required. Coordinate with the owners of #624 and #625, which change the same agent configuration.

### NB2 The fleet switch drives the bridge

`fleet_profile.py set codex|claude` runs `bridge_profile.use` with the same name. When the target backend is not ready, the fleet still switches, the bridge keeps its profile and the command prints the step only the user can take, such as the ChatGPT sign-in. Waits for NB1.

## Gates

FA steps are host-only: `py -I tools/scripts/test_verification.py` and new host tests with fixture databases, then `py -I tools/scripts/check_docs.py`. NB1 runs `cargo test -p klib --lib -- model::`, both bridge self-tests, `test_ad14_bridge.py`, `test_ad14_codex.py`, `test_ad15_ui.py --bridge`, the branch's `gate_overlap.py --gates`, fmt and both clippy lines, and a security review. NB2 runs the `bridge_profile.py` and `fleet_profile.py` self-tests. No step changes the kernel gates.

## Parallel work and issues

FA1 and FA4 run in parallel with disjoint files. FA2 and FA3 follow FA1 with the same owner. NB1 then NB2 run with one owner, serialized with #624 and #625. The parent edits `docs/Coordination-Policy.md` and the external `t3-task-coordinator` skill. Issues are filed for FA1, FA4 and NB1; FA2, FA3 and NB2 are filed when their prerequisites merge.

## Risks

- T3 changes its state database: `fleet_watch.py` reports `unknown`, which a fixture test asserts.
- A checkpoint drifts from Git: the fresh session's comparison reports it.
- `reap()` frees a live lane: the live-process fixture test.
- The neutral name weakens authentication: the impostor case of `test_ad14_bridge.py` still fails its handshake, and the security review.
