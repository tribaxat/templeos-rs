---
name: templeos-agent-doctor
description: Diagnose TempleOS agent setup, command discovery and context overhead.
---

# Agent doctor

Usage — `/agent-doctor [--context | --eval | --retro] [--fix [--ship]]`.

Start with the [setup checks](../../../docs/Commands.md#codex-setup-and-verification). Check paired skills, command examples, rule routing, guide links, hook configuration and tests. Verify available CLI discovery from root and one nested directory without exposing prompt contents. Check CodeGraph only where indexed. Compare coordinator instructions with the current Fast path. Distinguish failed checks from unavailable tools.

With --eval run the [behavior cases](../../../docs/AI-Setup.md) for the selected host in a disposable checkout, report unobserved evidence and record only aggregate results when requested. With --retro review the recorded measurements, recurring corrections and unused workflows. Propose the smallest change with a cause and a regression case. Run this review after a feature and at quarterly maintenance. Leave configuration unchanged unless --fix was supplied.

With --context focus on [guide maintenance](../templeos-guide-maintenance/SKILL.md), repeated reads, broad search results and overlapping instructions. Report measurements separately from estimates. Default to diagnostics. Explicit --fix permits scoped repository configuration repairs on a task branch and retesting. Leave system installs, account settings and live coordination unchanged. Only explicit --fix --ship authorizes [full delivery](../templeos-ship/SKILL.md).

[Claude command](../../../.claude/skills/agent-doctor/SKILL.md)
