---
name: templeos-issues
description: Draft, create or update TempleOS GitHub issues with observable edge cases, acceptance, dependencies, overlap, scope and review checkpoints.
---

# Issues

Usage — `/issues [#N, plan ID or description] [--apply]`.

Without `--apply` this is a dry run: it prints the title, the labels and the proposed body or its difference, and changes nothing on GitHub. Publish only with `--apply` and when the user asked for the issue, or the [coordination policy](../../../docs/Coordination-Policy.md) gives the coordinator that step. A request to audit, review or plan never authorizes publication. An owner or reviewer under a coordinator returns the dry run to the coordinator instead of publishing.

## 1. Find what exists

1. Resolve the request to stable IDs in the [implementation plan](../../../docs/Implementation-Plan.md) and the [decisions](../../../docs/Decision-Index.md). Quote back a bare number before using it.
2. Search open and closed issues for the ID and the main terms with `gh issue list --state all --search`. Update the existing issue instead of creating a second one. Reopen nothing; link a closed issue as history.
3. For an update, read the whole issue and its comments first. Text the user or another person wrote is theirs.

## 2. Write the managed block

For existing tickets, use the whole issue as the specification. Keep the existing outcome, scope and exclusions in place and add only missing details. A compact update can combine acceptance and edge cases with dependencies, overlap and review checkpoints. For active work spell out the invariant and a concrete Given/when/then transition. Distinguish a proposed overlap check from a confirmed dependency. Supersede stale routing or readiness instructions inside the block and preserve the original body.

A new issue starts from the headings of [the task template](../../../.github/ISSUE_TEMPLATE/task.md) or, for a fault or a failing gate, [the bug template](../../../.github/ISSUE_TEMPLATE/bug.md). Drop a heading that has nothing to say.

Write the block to a file with Write or Edit. Use numbered lists, not task-list checkboxes, so nobody edits the block by ticking it. Cite original sources as `Kernel/KMain.HC:216` and say "unchecked" for behaviour nobody verified. Leave out personal details, credentials, absolute paths of this machine and private conversation.

- **Outcome.** One sentence a user or a test can observe.
- **Current state.** What exists and what is missing, with `path:line` evidence.
- **Steps.** Ordered, each with the check that proves it. Name the files, not only the goal. A step that can merge alone and takes more than a day becomes its own issue.
- **Scope.** What changes, and the interface or image affected. For application, SDK or packaging work name the host SDK, the AD17 guest volume or both ([Distribution](../../../docs/Distribution.md)).
- **Out of scope.** What a reader might expect and will not get, with the issue that covers it when one exists.
- **Edge cases and state transitions.** State the invariant. Then one line per case as "Given state, when event, then observable result". Consider the reverse operation, an interruption between two steps, stale or cached input, each boundary value and a competing event. Write "not applicable" with the reason for a class that does not arise. A case without an observable result is not finished.
- **Acceptance.** Numbered criteria. Each names the command or scenario and the evidence that passes it, and at least one is a successful control that distinguishes the fix from doing nothing. Give the expected `py -I tools/scripts/gate_overlap.py --focus` and `--gates` commands when the paths are known.
- **Dependencies.** Issues, PRs and decisions this waits for, and what it blocks. An undecided contract is a dependency.
- **Overlap.** Expected paths and the `inputs` that `py -I tools/scripts/gate_overlap.py --plan PATH ...` prints for them, shared contracts, and whether the AD17 SDK generation or the generated bindings change. Run it against active reservations as described in [Commands](../../../docs/Commands.md#focused-checks) and record any integration order.
- **Review checkpoints.** What the independent reviewer checks at the focused checkpoint of [Fast path item 21](../../../docs/Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below), which final gates remain after it, and whether `unsafe` code, a disk or firmware parser or the JIT makes a security review due.

## 3. Merge without losing anyone's text

Save the present body to a file (`gh issue view N --json body -q .body`), or use an empty file for a new issue. The capture appends one newline that the issue does not hold: drop it before merging, so repeated updates do not grow the body. Then run:

```sh
py -I .claude/skills/issues/block.py CURRENT BLOCK OUT
```

It replaces only the text between its two markers and keeps everything else byte for byte. Exit 3 means the issue already holds this block: publish nothing. Exit 2 means it refused, because markers are damaged or someone edited the block by hand. Read that edit, carry what still holds into the new block or into the text outside it, and only then use `--replace-edited`. For damaged markers, publish nothing and report the refusal to the user, who repairs the body. Never rewrite a body by hand, and never edit or delete a comment.

## 4. Publish with --apply

1. Check `gh auth status` and that `gh repo view --json viewerPermission` allows writing. Without it, stop and report the dry run.
2. Show the user the difference the tool printed when the change removes or rewrites existing block text.
3. Immediately before writing, compare the current body and open state with the snapshot. If either changed, re-read and rebuild the proposal. After an ambiguous write, check GitHub before retrying. Create with `gh issue create --title TITLE --body-file OUT`, or update with `gh issue edit N --body-file OUT`. Change the title, labels, milestone, assignees or state only when the request names that change. Never close, transfer, lock or delete.
4. Read the issue back and run the merge again on the new body: it must report "unchanged". Link the issue to the thread when the host offers that.
5. Record a scope change as a comment that says what changed and why, so subscribers see it.

## Report

Give the issue links, what was created, updated or left unchanged, anything refused and why, and the open questions that block dispatch. Say plainly when nothing was published.

[Claude command](../../../.claude/skills/issues/SKILL.md)
