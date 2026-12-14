---
name: templeos-fleet
description: Inspect live TempleOS workers, reviewers, capacity and coordinator drift.
---

# Fleet

Usage — `/fleet [--reviewers] [--audit]`.

Use the [coordinator procedure](../templeos-coordinator/SKILL.md) and the current Fast path. Read only the milestone and active assignments from the ledger. List T3 threads with subagents included and compare live runs with owner reports and current PR heads. Include inherited workers exactly once. Use thread links for actionable findings.

Show assignment, state, last evidence, known context usage, VM and Cargo grants and next action. Count parked and waiting owners as policy requires. Filter the table with --reviewers. With --audit compare actual parentage, profiles, caps, schedule, rollover thresholds and free slots to policy and ledger. Mark inaccessible data unknown. Never dispatch, message, refresh or change settings during inspection.

[Claude command](../../../.claude/skills/fleet/SKILL.md)
