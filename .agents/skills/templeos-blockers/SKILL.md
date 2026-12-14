---
name: templeos-blockers
description: Diagnose stalled TempleOS issues, gates or recurring review cycles.
---

# Blockers

Usage — `/blockers [issue, PR or phase]`.

Trace the requested item or the active milestone from the last confirmed progress through dependencies, owner reports, reviews, checks and resource waits. Compare timestamps and the tested SHA with the current head. Use [fleet](../templeos-fleet/SKILL.md) for contention and phase-stall-triage when available. Consult [kernel-gates](../templeos-kernel-gates/SKILL.md) before interpreting failed or repeated boots.

Rank blockers by what they hold up. Give evidence, elapsed time when known, responsible role, smallest next action and the event that would clear each. Distinguish an active long check from a stall. Do not restart runs, change ownership, send messages or alter checks.

[Claude command](../../../.claude/skills/blockers/SKILL.md)
