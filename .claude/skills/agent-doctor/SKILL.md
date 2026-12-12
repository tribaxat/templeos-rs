---
name: agent-doctor
description: Diagnose TempleOS agent setup, command discovery and context overhead.
---

# Agent doctor

Usage — `/agent-doctor [--context] [--fix [--ship]]`.

Start with the [setup checks](../../../docs/Commands.md#codex-setup-and-verification). Check paired skills, command examples, rule routing, guide links, hook configuration and tests. Verify available CLI discovery from root and one nested directory without exposing prompt contents. Check CodeGraph only where indexed. Compare coordinator instructions with the current Fast path. Distinguish failed checks from unavailable tools.

With --context focus on [guide maintenance](../guide-maintenance/SKILL.md), repeated reads, broad search results and overlapping instructions. Report measurements separately from estimates. Default to diagnostics. Explicit --fix permits scoped repository configuration repairs on a task branch and retesting. Leave system installs, account settings and live coordination unchanged. Only explicit --fix --ship authorizes [full delivery](../ship/SKILL.md).
