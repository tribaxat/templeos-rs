---
name: templeos-roadmap-audit
description: Reconcile TempleOS plans, decisions, tracker state and merged evidence.
---

# Roadmap audit

Usage — `/roadmap-audit [phase] [--issues]`.

Map stable IDs from the [implementation plan](../../../docs/Implementation-Plan.md) to the relevant [decisions](../../../docs/Decision-Index.md), milestone exit criteria, issues, PRs and acceptance evidence. Scope to the requested phase when given. Compare ledger and tracker when available. Flag stale claims, missing or duplicate tasks, dependency cycles, unresolved decisions and untested completion claims.

Give a prioritized reconciliation table with source links and concrete corrections. With --issues draft missing issues in the form of the [issues](../templeos-issues/SKILL.md) skill, as a dry run, after checking for duplicates. Keep drafts in the response. Never file issues, change plans or advance milestones during this audit.

[Claude command](../../../.claude/skills/roadmap-audit/SKILL.md)
