---
name: templeos-review-change
description: Review a TempleOS diff, branch, commit or PR for concrete regressions.
---

# Review change

Usage — `/review-change [branch, SHA or PR]`.

Resolve the target and base, recording exact SHAs. Default to the current branch against its merge base with origin/main plus tracked local edits. Review the complete diff against acceptance criteria with [applicable rules](../../../AGENTS.md#read-before-working). Follow the [review brief](../templeos-delegate-brief/SKILL.md#review-brief) for assigned reviews. Check changed callers, error paths, unsafe invariants, regressions and test coverage. Derive the invariant and its state transitions yourself, then check the reverse operation, an interruption, stale input, each boundary and a competing event, and whether a test would fail on the wrong result. Verify compatibility claims with [ref-check](../templeos-ref-check/SKILL.md).

A review at the focused checkpoint of [Fast path item 21](../../../docs/Coordination-Policy.md) runs before long gates. Missing final logs are expected there and are no finding. List the remaining gates instead. A focused verdict never authorizes a merge. A finding that needs its own ticket is drafted with [issues](../templeos-issues/SKILL.md) as a dry run.

## Independent review

For coordinated work the coordinator dispatches the reviewer under [Fast path items 6 and 21](../../../docs/Coordination-Policy.md). The owner does a lightweight scope and test check before handoff. The independent reviewer performs the full code review, including security review of unsafe boundaries, disk and firmware parsers and JIT memory when touched. Record the reviewed commit, safety coverage and findings. Verify HolyC findings with [ref-check](../templeos-ref-check/SKILL.md) before fixing. Check the delta through the final head, including simplification and conflict resolutions. Material changes require independent delta review. Verify evidence-only updates directly.

Outside coordination, for AI setup changes and changes to boot, recovery, persistent data, isolation, unsafe boundaries, ABI, JIT or public contracts, the owner requests a fresh read-only reviewer before completion. Use the [review brief](../templeos-delegate-brief/SKILL.md#review-brief) and a committed snapshot. Include staged, unstaged and new files in the scope before taking the snapshot. Respect host permissions. If unavailable, report review outstanding. Recheck material fixes on the new head. For other solo work the author reviews the diff and performs the applicable safety checks.

For setup, check rule ownership, imports and command discovery in both tools, hook wiring and positive and negative tests, portability, context cost and whether evaluations distinguish a violation from a passing control. For implementation, use the invariant and caller checks above. For mixed changes give separate findings for each. Do not edit, publish, dispatch further agents or approve your own work.

Lead with findings ordered by severity, file and line, reproduction or triggering input, consequence and suggested correction. Separate missing evidence from defects. If clean, state residual risks and checks actually run. Do not edit, post reviews or merge.

[Claude command](../../../.claude/skills/review-change/SKILL.md)
