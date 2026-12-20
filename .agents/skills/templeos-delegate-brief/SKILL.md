---
name: templeos-delegate-brief
description: Prepare a TempleOS implementer or reviewer brief when delegation is authorized, or recover work after a delegate fails.
---

# Delegate brief

A delegate follows its brief. It does not read `AGENTS.md` reliably and cannot see this conversation, so the brief carries every rule the delegate needs.

## Before delegating

Run the [guide lookup](../../../docs/Commands.md#path-specific-rules) for intended paths. Include applicable constraints and routes in both briefs. Reviewers compare the actual diff with the supplied scope. Resolve additional targets before assessing them, even if CodeGraph supplies all source.

- At most two delegated tasks run at once. Every delegate that failed so far died on the account's usage limit, not on its task, and several at once reach the limit sooner.
- Each delegate owns disjoint files. The parent alone edits shared files such as `klib/src/lib.rs` and `kernel/exports.txt`, and makes the reference outputs the delegates need. Two delegates once ported the same functions.
- A delegate that builds with other `KERNEL_FAULT` or `KERNEL_TRACE` settings gets its own worktree.

## Implementation brief

For application, SDK or packaging work, include [the distribution guide](../../../docs/Distribution.md)
and name the affected image and interface. State whether the brief covers the host SDK,
the AD17 guest volume or both. Keep generated output out of the patch.

Name all applicable local guides from the [root routes](../../../AGENTS.md#read-before-working) and repeat the relevant constraints for implementers and reviewers.

1. The goal, the acceptance criteria, the issue's edge cases and state transitions ([issues](../templeos-issues/SKILL.md)) and the stop condition. Under a coordinator the stop is the focused checkpoint of Fast path item 21: focused tests, the affected scenario, a committed snapshot and a report of base, head, changed paths, evidence and remaining gates, before any long gate.
2. The files it owns, and the files it must not touch. Give the reserved inputs from `py -I tools/scripts/gate_overlap.py --plan`, and tell the owner to report a new path before editing it.
3. What is already known and ruled out, and the documents to read: the row for its area in `docs/Decision-Index.md` and the index `docs/README.md`.
4. The focused test for the edit (`py -I tools/scripts/gate_overlap.py --focus path`), the feature scenario, and the final gates (`py -I tools/scripts/gate_overlap.py --gates`). An AD17 consumer runs `py -I tools/scripts/gate_overlap.py --sdk` before its first boot and after its inputs change. Run each final command once on stable inputs, after the focused review is cleared, check any subsequent delta during long runs and report what actually ran.
5. "Commit work in progress early in your worktree."
6. The blocks below, verbatim.

## Review brief

Use this template for TempleOS reviews and rechecks. Keep the brief short by linking logs and source material. Include every acceptance criterion, safety constraint and known blocker. Omit implementation chats, the owner's conclusions and suggested verdicts.

- **Scope.** Give the issue and PR links, acceptance criteria, explicit exclusions and relevant contracts. State whether this is the first review, a recheck or a continuation. Include [review ownership and safety coverage](../templeos-review-change/SKILL.md#independent-review).
- **Source.** Supply the base and head commit IDs. Verify the checkout matches the head. Use `git diff --name-status BASE...HEAD` and `git diff BASE...HEAD` locally to see the complete change, even if the PR viewer truncates it. Inspect the affected source, tests and callers. If revisions are missing or required coverage is incomplete, report the gap and withhold approval.
- **Evidence.** List commands, tested commits, results, limitations and paths to full logs. Check the evidence independently. At the focused checkpoint give a branch or readable checkout instead of a PR, name the gates still to run, and say that their logs are not expected yet.
- **Edge cases.** Ask the reviewer to derive the invariant and transitions independently and to test the reverse operation, interruption, stale input, boundaries and competing events against the diff and its tests.
- **Recheck only.** Include the previous head, `git diff OLD_HEAD HEAD`, stable finding IDs, violated criteria, impact, reproductions and factual objections. Verify each finding and inspect the repair and affected paths.
- **Continuation only.** Pass the checkpoint and remaining scope.
- **Report.** Review without editing or committing. Return the reviewed head, checks run, coverage gaps and all findings together. Give the location, evidence, impact, severity and smallest correction for each finding. Above the reviewer threshold in Fast path item 5 (160,000 tokens for Codex, 250,000 for Claude), return an incomplete checkpoint at a safe boundary with inspected files, findings, evidence and remaining work.

Append the following three blocks verbatim.

### Shell block

> The Bash tool mangles backslashes in heredocs, `sed -i` scripts and `-c` one-liners. Write any text that holds a backslash, or a script that holds it, with the Write or Edit tool (`apply_patch` in Codex), and run scripts as `py -I file.py`. Write paths and values in docs or config with Write or Edit too. Files are LF; a Python script that writes a file opens it with `newline="\n"`. Regenerate `klib/src/hc.rs` and `kernel/src/exports.rs` only with `sh tools/scripts/gen.sh`, and never edit them. HolyC sources hold control bytes that `cat` hides; inspect them with `xxd` or `od -c`. Never write to a physical disk or partition. Never modify `extracted/TempleOS/` or the ISO.

### Code search block

> Code search: skip CodeGraph without `.codegraph/`. Search HolyC directly. In indexed checkouts sync with `codegraph sync .` after pulls or rebases. For Rust or Python questions use codegraph_explore before grep or file reads. Start with an exact path or symbol and maxFiles 1 (CLI `codegraph explore --max-files 1 <path>`), or 2–3 for a subsystem. Expand as needed for dependencies or architecture. Ignore incidental hits when selecting guides. Follow [cross-directory rules](../../../AGENTS.md#code-search). In indexed reviews run `codegraph impact <changed symbol>` on each changed function.

### Worktree block

> In a worktree without `extracted/`, set `TOS_TREE` to `C:/Projects/TempleOS/extracted/TempleOS`, which is read-only. If you link it into the worktree as a junction, remove the link with plain `cmd /c rmdir <link>` before you finish, and never delete recursively through it: that destroys the original source. Stage a new file under `docs/` with `git add -f`. A UI screenshot goes into the pull request with `py -I tools/scripts/shots.py add AREA IMAGE... --note "#ISSUE what it shows"`. A new document gets a line in `docs/README.md`; run `py -I tools/scripts/check_docs.py` before you report.

## After a delegate returns or fails

- A `failed` status says nothing about the work. Check which of its files and commits landed before redoing anything.
- Read its diff, not only its summary. A delegate reports its mistakes in the same confident register as its findings.
- Before cleaning a reviewer worktree, check `extracted` and `extracted/TempleOS` in it for a junction and remove only the link.

Coordinated backlog work, with owners, lanes and reviews, follows the [coordinator](../templeos-coordinator/SKILL.md) skill and `docs/Coordination-Policy.md` instead.

[Claude command](../../../.claude/skills/delegate-brief/SKILL.md)
