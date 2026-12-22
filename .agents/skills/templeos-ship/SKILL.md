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

Apply "Definition of done" in [AGENTS.md](../../../AGENTS.md), with gates per [kernel-gates](../templeos-kernel-gates/SKILL.md) and the documentation check below. In coordinated work verify the focused verdict and check the subsequent delta. Fix findings, and obtain missing safety-review coverage before completion. A finding about HolyC behaviour is first checked on the reference machine ([ref-check](../templeos-ref-check/SKILL.md)); several past findings were the original's own behaviour.

## 2. Documentation

1. Apply the [documentation checklist](../../../docs/AGENTS.md) in the same change as the code.
2. A new document gets a line in `docs/README.md`. A new skill gets a row in "Skills to use" of `AGENTS.md`. A new command goes to `docs/Commands.md`.
3. Run `py -I tools/scripts/check_docs.py`. It fails on a document that no index links, on a reference to a path that does not exist, and on a file under `docs/` that is not tracked. The merge hook runs the same check on the head of the pull request and refuses the merge when it fails.
4. Stage a changed document with `git add -u <path>` and a new one with `git add -f <path>`: `docs/` is in a local exclude list, so `git status` does not show a new document.

The check proves that a document is referenced and that its references exist. It cannot prove that the text is current; that is step 1.

## 3. Pull request

1. Stage only the files of this task. Other sessions may have changes in the same checkout.
2. Write the commit message with `caveman:caveman-commit`. Cite originals as `Kernel/KMain.HC:216`.
3. Rebase on `origin/main`.
4. Push, open the pull request and link it to the thread.
5. No GitHub check runs on a pull request: the workflows start only by hand. The evidence is the local gate run. Paste the output of `py -I tools/scripts/gate_run.py --evidence` instead of writing the table by hand. It covers one run, so add the table of an earlier one it continues. Call anything outside a table not run, unless you name the command, head and log that show it.

## 4. Merge

1. Merge at the head the gates ran on. The local gates are the checks; `.github/workflows/ci.yml` and `.github/workflows/docs.yml` repeat the host-only ones and run only when started by hand.
2. Delete the branch locally and on the remote, and remove scratch worktrees. Before deleting a worktree, check `extracted` and `extracted/TempleOS` in it for a junction and remove only the link (`cmd /c rmdir <link>`): a recursive delete through the junction destroys the original source.
3. When a merge changes project guides, docs, skills or hooks, refresh the main checkout using [Fast path item 13](../../../docs/Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below). Preserve independent edits and report any blocker.

## 5. Final report

State which steps of the definition of done ran and which were skipped, and which documents were updated or that none needed it. End with the branch, the commits, the pull request and its merge state, and a short list of what is left for the user to do.

[Claude command](../../../.claude/skills/ship/SKILL.md)
