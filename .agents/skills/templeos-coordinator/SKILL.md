---
name: templeos-coordinator
description: Apply the TempleOS T3 backlog policy to owner, reviewer or coordinator work, including lanes and handoffs.
---

# Coordinator

The rules are in `docs/Coordination-Policy.md`. Read its "Fast path" section before acting; it overrides the rest of that document, the scheduled prompt, handoffs and ledger fields. Change it by pull request and record each user decision there with its date.

Resolve the installed t3-task-coordinator skill through host discovery first. The scripts, the task template and the handoff and review packets are in `~/.codex/skills/t3-task-coordinator/` (`scripts/`, `assets/`, `SKILL.md` with the model profiles).

## The points most often missed

- Before every new implementer, reviewer or recheck, follow Fast path item 13 to fast-forward the shared main checkout. Start new issues from the refreshed origin/main and review the assigned PR head.

- The milestone is the ledger's `milestone` record and nothing else. Check the ledger and the tracker before saying which phase is current. Phase 8 waits on the user and is never a milestone.
- Count running, parked and approved-waiting owners against the cap of six implementers before a dispatch.
- During Eve preview, apply Fast path item 20 before item 10. Target two implementers each for 13A, 13B and 13C, lend unused slots and return to normal scheduling when the preview passes.
- A free slot takes an independent issue that one owner can implement now to a mergeable pull request, never an investigation-only one. At most three non-milestone owners run at once.
- Roll a thread over above the running provider’s role threshold in Fast path item 5, at a safe boundary and never during a running gate. Every newly dispatched issue starts in a fresh implementer delegate.
- Keep the coordinator and owner T3 thread IDs across rollovers. Save the handoff, then queue a fresh provider session in the same thread under Fast path item 5. Launch new owners and reviewers as direct delegates of the coordinator and verify their parent. Preserve and link legacy workers until they finish.
- Include [guide maintenance](../templeos-guide-maintenance/SKILL.md) in coordinator handoffs. On resuming, run it once under Fast path item 5.
- On unchanged ticks stop at Fast path item 7. For a changed assignment, report the owner, checkout, head, grant, run, last verified outcome, review still owed and next event once. Link existing evidence instead of copying logs. Keep the full saved handoff and required brief blocks.
- On resume compare the current head and run with that evidence. A changed head needs a delta check. A later gate failure belongs to the existing owner. If the ledger is unavailable, mark ownership unknown and recover the saved handoff before assigning work. Never infer a free slot from missing evidence.
- A finished long gate is never rerun for a rebase ([kernel-gates](../templeos-kernel-gates/SKILL.md)).
- Use Fast path item 19 for the active fleet and Codex discovery, monitoring and investigation assignments. Take every launch, configure and rollover model from `py -I tools/scripts/fleet_profile.py resolve ROLE`. When the user asks for a switch, run `fleet_profile.py set codex|claude [--now]` and apply it as item 19 says. Wait for the evidenced quota reset. A provider content or safety block stops the affected task pending permitted resolution.
- Before a handoff, delete finished worktrees with the policy's `clean_worktrees.py --apply`.
- Follow Fast path item 21. Write or revise the ticket with [issues](../templeos-issues/SKILL.md) before dispatch. Reserve each owner's inputs with `py -I tools/scripts/gate_overlap.py --plan`, including parked work and the SDK generation, and dispatch a disjoint issue first. Send a fresh reviewer at the owner's focused checkpoint, before long gates, and regrant resources for final validation only after its blockers are cleared. Record the ten-issue measurement in the ledger.
- Use the [review brief](../templeos-delegate-brief/SKILL.md#review-brief) for each fresh reviewer and recheck. Every brief carries the three standard blocks of that skill.

When a phase or a gate does not close, use the `phase-stall-triage` skill of the user's profile.

[Claude command](../../../.claude/skills/coordinator/SKILL.md)
