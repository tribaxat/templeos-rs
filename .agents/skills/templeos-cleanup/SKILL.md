---
name: templeos-cleanup
description: Preview or explicitly clean verified finished TempleOS worktrees.
---

# Cleanup

Usage — `/cleanup [--worktrees] [--apply]`.

Default to a read-only inventory with git worktree list --porcelain and the current [cleanup policy, item 15](../../../docs/Coordination-Policy.md). --worktrees selects this same scope. Check active T3 ownership, merged heads, local changes, recent use, processes, junctions and the retained SDK checkout. Treat missing evidence as a reason to skip. Report candidates, exclusions and available size estimates.

Only an explicit --apply for worktrees authorizes deletion. Recheck the policy and current ownership immediately before running the policy's clean_worktrees.py --apply once. Stop if the approved helper or required evidence is unavailable. Never substitute recursive deletion, remove branches or clean unrelated artifacts. Verify remaining worktrees and report deletions, space freed and failures.

[Claude command](../../../.claude/skills/cleanup/SKILL.md)
