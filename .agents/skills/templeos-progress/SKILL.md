---
name: templeos-progress
description: Report verified TempleOS progress, active milestones and remaining work.
---

# Progress

Usage — `/progress [--phase N] [--remaining]`.

Read the [implementation plan](../../../docs/Implementation-Plan.md) for the requested phase or overall status. Check the [port plan](../../../docs/RustPort-Plan.md) exit criteria against merged commits, tracker state and available acceptance evidence. For coordinated work check the ledger milestone under [Fast path](../../../docs/Coordination-Policy.md). If inaccessible, label the milestone unverified.

Lead with the current milestone and the date or revision checked. Group recent completions, active issues and PRs, review or test waits, blockers, next steps and user decisions by workstream. With --remaining show only unfinished criteria, owners and dependencies. Give counts with denominators only for comparable items. Separate merged, tested and estimated progress. Keep this read-only.

[Claude command](../../../.claude/skills/progress/SKILL.md)
