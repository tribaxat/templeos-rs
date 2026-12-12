---
name: delegate-brief
description: Write the brief for a delegated task, a subagent, a reviewer or a new implementer thread in the TempleOS Rust port, and judge its result. Use before spawning any agent that will read or change this repository, and after a delegate fails.
---

# Delegate brief

A delegate follows its brief. It does not read `CLAUDE.md` reliably and cannot see this conversation, so the brief carries every rule the delegate needs.

## Before delegating

- At most two delegated tasks run at once. Every delegate that failed so far died on the account's usage limit, not on its task, and several at once reach the limit sooner.
- Each delegate owns disjoint files. The parent alone edits shared files such as `klib/src/lib.rs` and `kernel/exports.txt`, and makes the reference outputs the delegates need. Two delegates once ported the same functions.
- A delegate that builds with other `KERNEL_FAULT` or `KERNEL_TRACE` settings gets its own worktree.

## What the brief holds

1. The goal, the acceptance criteria and the stop condition.
2. The files it owns, and the files it must not touch.
3. What is already known and ruled out, and the documents to read: the row for its area in `docs/Decision-Index.md` and the index `docs/README.md`.
4. The exact gates to run (`py -I tools/scripts/gate_overlap.py --gates` lists them), and that it reports what actually ran.
5. "Commit work in progress early in your worktree."
6. For a review: the pull request and the exact head commit to read.
7. The blocks below, verbatim.

### Shell block

> The Bash tool mangles backslashes in heredocs, `sed -i` scripts and `-c` one-liners. Write any text that holds a backslash, or a script that holds it, with the Write or Edit tool (`apply_patch` in Codex), and run scripts as `py -I file.py`. Write paths and values in docs or config with Write or Edit too. Files are LF; a Python script that writes a file opens it with `newline="\n"`. Regenerate `klib/src/hc.rs` and `kernel/src/exports.rs` only with `sh tools/scripts/gen.sh`, and never edit them. HolyC sources hold control bytes that `cat` hides; inspect them with `xxd` or `od -c`. Never write to a physical disk or partition. Never modify `extracted/TempleOS/` or the ISO.

### Code search block

> Code search: skip CodeGraph if `.codegraph/` is absent. If indexed, run `codegraph sync .` after a rebase. For Rust and Python questions in that index (where X is defined, who calls X, what a change affects), use `codegraph explore "<symbols or question>"` or the codegraph_explore MCP tool before grep or reading whole files. For a review in an indexed worktree, also run `codegraph impact <changed symbol>` on each changed function. HolyC in extracted/TempleOS is not indexed; use grep there.

### Worktree block

> In a worktree without `extracted/`, set `TOS_TREE` to `C:/Projects/TempleOS/extracted/TempleOS`, which is read-only. If you link it into the worktree as a junction, remove the link with plain `cmd /c rmdir <link>` before you finish, and never delete recursively through it: that destroys the original source. Stage a new file under `docs/` with `git add -f`. A UI screenshot goes into the pull request with `py -I tools/scripts/shots.py add AREA IMAGE... --note "#ISSUE what it shows"`. A new document gets a line in `docs/README.md`; run `py -I tools/scripts/check_docs.py` before you report.

## After a delegate returns or fails

- A `failed` status says nothing about the work. Check which of its files and commits landed before redoing anything.
- Read its diff, not only its summary. A delegate reports its mistakes in the same confident register as its findings.
- Before cleaning a reviewer worktree, check `extracted` and `extracted/TempleOS` in it for a junction and remove only the link.

Coordinated backlog work, with owners, lanes and reviews, follows the [coordinator](../coordinator/SKILL.md) skill and `docs/Coordination-Policy.md` instead.
