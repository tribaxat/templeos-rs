---
name: templeos-next
description: Rank actionable TempleOS work using dependencies and milestone priorities.
---

# Next

Usage — `/next [--top N]`.

Check the active milestone, [plan](../../../docs/Implementation-Plan.md), open issues, ownership, open PRs and [scheduling policy](../../../docs/Coordination-Policy.md). Exclude assigned duplicates, unmet prerequisites and postponed hardware work. Flag capacity or overlapping gates separately from implementation readiness.

Recommend up to three items by default or the requested positive count. Give each stable ID, reason for priority, deliverable, acceptance check and dependency it unlocks. If nothing is ready, name the first unblock event. Do not dispatch or edit the backlog.

[Claude command](../../../.claude/skills/next/SKILL.md)
