---
name: review-change
description: Review a TempleOS diff, branch, commit or PR for concrete regressions.
---

# Review change

Usage — `/review-change [branch, SHA or PR]`.

Resolve the target and base, recording exact SHAs. Default to the current branch against its merge base with origin/main plus tracked local edits. Review the complete diff against acceptance criteria with [applicable rules](../../../CLAUDE.md#read-before-working). Follow the [review brief](../delegate-brief/SKILL.md#review-brief) for assigned reviews. Check changed callers, error paths, unsafe invariants, regressions and test coverage. Derive the invariant and its state transitions yourself, then check the reverse operation, an interruption, stale input, each boundary and a competing event, and whether a test would fail on the wrong result. Verify compatibility claims with [ref-check](../ref-check/SKILL.md).

A review at the focused checkpoint of [Fast path item 21](../../../docs/Coordination-Policy.md) runs before long gates. Missing final logs are expected there and are no finding. List the remaining gates instead. A focused verdict never authorizes a merge. A finding that needs its own ticket is drafted with [issues](../issues/SKILL.md) as a dry run.

Lead with findings ordered by severity, file and line, reproduction or triggering input, consequence and suggested correction. Separate missing evidence from defects. If clean, state residual risks and checks actually run. Do not edit, post reviews or merge.
