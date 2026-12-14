---
name: templeos-implement
description: Implement an authorized TempleOS issue, plan or agreed recommendations.
---

# Implement

Usage — `/implement <issue, plan or recommendations> [--ship]`.

Resolve the request to stable IDs and acceptance criteria. For recommendations use the agreed set in this conversation. Clarify ambiguity before editing. Check active ownership and preserve unrelated work. Use the assigned checkout or branch from refreshed origin/main. Never edit main.

Follow [project routing](../../../AGENTS.md#read-before-working) and any [coordination policy](../../../docs/Coordination-Policy.md) that applies. When the issue lacks observable edge cases, acceptance or overlap, draft them with [issues](../templeos-issues/SKILL.md) and settle them before editing. Reconcile a scope change the same way, and report new paths to the coordinator before touching them.

Before editing, state the invariant, the state transitions and the observable failure cases: the reverse operation, an interruption, stale input, each boundary and a competing event where they apply. Add the smallest regression tests that distinguish the wrong result, with a successful control. Put a rule that several callers repeat at its shared decision point once the cases show the need.

Implement the complete agreed scope, run focused checks and the feature scenario, fix findings and update documentation. Run the [SDK preflight](../../../docs/Commands.md#focused-checks) before the first boot of an AD17 consumer and after its inputs change. Under a coordinator, commit a stable snapshot, report the focused checkpoint of Fast path item 21 and wait for its independent review before long gates. Use [ship](../templeos-ship/SKILL.md) for completion checks and a task-only local commit. Report evidence and gaps. Only explicit --ship or equivalent user authorization extends this to full delivery. Respect coordinator review and merge ownership.

[Claude command](../../../.claude/skills/implement/SKILL.md)
