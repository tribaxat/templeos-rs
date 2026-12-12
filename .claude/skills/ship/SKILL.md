---
name: ship
description: Finish and ship a change of the TempleOS Rust port. Use when the user asks to create a pull request, merge, ship or close a branch, and before reporting any piece of work as done. Covers the definition of done, the documentation check, the pull request, the merge and the final report.
---

# Ship

Built-in commands such as `/ship` do nothing in T3 Code sessions. Do these steps directly. Shipping happens when the user asks for it; the definition of done applies to every change.

## 1. Definition of done

1. The gates. Follow the [kernel-gates](../kernel-gates/SKILL.md) skill; long gates run in the background while the next steps proceed.
2. `code-review` on the diff. Fix what it finds. A finding about HolyC behaviour is first checked on the reference machine ([ref-check](../ref-check/SKILL.md)); several past findings were the original's own behaviour.
3. `security-review` when `unsafe` code, a parser of disk or firmware data, or the JIT changed.
4. `simplify`, then `ponytail:ponytail-audit` at the end of a phase or a large change.
5. The documentation check below.

## 2. Documentation

1. Go through the table under "Documentation" in `CLAUDE.md` and update every file whose trigger applies, in the same change as the code.
2. A new document gets a line in `docs/README.md`. A new skill gets a row in "Skills to use" of `CLAUDE.md`. A new command goes to `docs/Commands.md`.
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
3. When the merge changed `CLAUDE.md`, `AGENTS.md`, `README.md`, `docs/`, `.claude/`, `.codex/`, `.agents/` or a local agent guide, refresh the main checkout's copies, which threads started in the project root read. Never pull, reset or switch that checkout. Use Git Bash for the binary archive pipeline and preserve any independent edits.

```sh
git -C C:/Projects/TempleOS fetch -q origin main
cd C:/Projects/TempleOS && git archive origin/main CLAUDE.md AGENTS.md README.md docs .claude .codex .agents holyc/AGENTS.md holyc/CLAUDE.md klib/AGENTS.md klib/CLAUDE.md tools/scripts/probes/AGENTS.md tools/scripts/probes/CLAUDE.md | tar -x -C .
```

## 5. Final report

State which steps of the definition of done ran and which were skipped, and which documents were updated or that none needed it. End with the branch, the commits, the pull request and its merge state, and a short list of what is left for the user to do.
