---
name: templeos-ship
description: Check completion of TempleOS work and report results. Use --commit, --pr, --merge or --full only as authorized.
---

# Ship

Usage — `/ship [--commit | --pr | --merge | --full]`.

Run sections 1 and 2 for completion checks. Report under section 5 at every stopping point. In T3 perform the procedure directly. Use only the delivery scope explicitly requested by the user. Reading this skill or a bare invocation alone grants no publication or deletion authority.

- --commit runs section 3 steps 1 and 2 and creates a local task-only commit. Stop before pushing.
- --pr prepares the branch, commits, rebases, pushes and opens or updates the linked PR. Stop before merge.
- --merge requires an existing identified PR. Verify its current head, reviews, checks and gate evidence, including section 3 step 5. Merge that head only. Leave branch cleanup for --full or explicit authorization.
- --full delivers through sections 3 and 4, including task branch cleanup after a verified merge.

Recheck gates after any head change per kernel-gates. Never override a coordinator's merge ownership. If the mode or target is ambiguous, stop before side effects.

## 1. Definition of done

1. The gates. Follow the [kernel-gates](../templeos-kernel-gates/SKILL.md) skill; long gates run in the background while the next steps proceed. In coordinated work the focused checkpoint and its independent review come before long gates (Fast path item 21).
2. Apply [review ownership](../templeos-review-change/SKILL.md#independent-review). In coordinated work verify the focused verdict and check the subsequent delta. Fix findings. A finding about HolyC behaviour is first checked on the reference machine ([ref-check](../templeos-ref-check/SKILL.md)); several past findings were the original's own behaviour.
3. Confirm the applicable safety checks are covered by that review. Obtain missing coverage before completion.
4. `simplify`, then `ponytail:ponytail-audit` at the end of a phase or a large change.
5. The documentation check below.

## 2. Documentation

1. Apply the [documentation checklist](../../../docs/AGENTS.md) in the same change as the code.
2. A new document gets a line in `docs/README.md`. A new skill gets a row in "Skills to use" of `AGENTS.md`. A new command goes to `docs/Commands.md`.
3. Run `py -I tools/scripts/check_docs.py`. It fails on a document that no index links, on a reference to a path that does not exist, and on a file under `docs/` that is not tracked. The merge hook runs the same check on the head of the pull request and refuses the merge when it fails.
4. Stage a changed document with `git add -u <path>` and a new one with `git add -f <path>`: `docs/` is in a local exclude list, so `git status` does not show a new document.

The check proves that a document is referenced and that its references exist. It cannot prove that the text is current; that is step 1.

## 3. Pull request

1. Stage only the files of this task. Other sessions may have changes in the same checkout.
2. Write the commit message with `caveman:caveman-commit`. Cite originals as `Kernel/KMain.HC:216`.
3. Rebase on `origin/main`. `docs/Implementation-Plan.md` and `docs/RustPort-Plan.md` merge by union on this machine; after a rebase that touched them, read their diff for a line that now appears twice or in two versions.
4. Push, open the pull request and link it to the thread.
5. Read a red CI run before the merge. A failure the pull request caused is fixed in it. A failure it did not cause is filed as a GitHub issue with the run's number, the failing line and what is known, and the pull request names that issue.

## 4. Merge

1. Merge at the head the gates ran on. The local gates are the checks; `.github/workflows/ci.yml` and `.github/workflows/docs.yml` repeat the host-only ones and are advisory.
2. Delete the branch locally and on the remote, and remove scratch worktrees. Before deleting a worktree, check `extracted` and `extracted/TempleOS` in it for a junction and remove only the link (`cmd /c rmdir <link>`): a recursive delete through the junction destroys the original source.
3. When a merge changes project guides, docs, skills or hooks, refresh the main checkout using [Fast path item 13](../../../docs/Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below). Preserve independent edits and report any blocker.

## 5. Final report

State which steps of the definition of done ran and which were skipped, and which documents were updated or that none needed it. End with the branch, the commits, the pull request and its merge state, and a short list of what is left for the user to do.

[Claude command](../../../.claude/skills/ship/SKILL.md)
