---
name: kernel-gates
description: Choose, run and judge the test gates of the TempleOS Rust port. Use before calling a change done, before opening a pull request, when a gate (cargo test, test_kernel.py, test_kernel_ref.py, test_kernel_diff.py, the suite) fails or times out, and after a rebase.
---

# Kernel gates

The rules are in "Testing" and "Git and shipping" of `CLAUDE.md`. This is the order to apply them in. Every command, with its time and what it needs, is in `docs/Commands.md`.

## During implementation

Use `py -I tools/scripts/gate_overlap.py --focus path` for the file being edited. Start with the smallest relevant host test or one named scenario. For a desktop boot check use `py -I tools/scripts/test_kernel.py --smoke`. Run the affected feature scenario once the behavior works. Keep the result if the tested inputs stay unchanged. A focused run never stands in for a broader final command.

Read the area rules once. Reopen them when relevant instructions change. Inspect the first failure and fix it before repeating diagnostics. Review the combined diff while the final commands run and collect findings together. The coordinator's independent review and rebase rules still apply.

## Before a final run

For distribution changes, see [the profile test matrix](../../../docs/Distribution.md#verification).
The host test builds packages without a VM. When first boot or default app selection changes,
also run the installed-image check in [Commands](../../../docs/Commands.md#distributions-and-the-host-sdk).
Report which profile booted and whether its second boot preserved the installations.
For changes to AD27 boot media, run `py -I tools/scripts/test_release.py` and use a distribution
built with `--boot` for the installed-image check.

1. Fetch and rebase on `origin/main`. A finished long run is never repeated because of a later rebase, so the rebase comes first.
2. Run `py -I tools/scripts/gate_overlap.py`. It lists the open pull requests that share files with the branch. One that shares gated files merges first, or is held until this branch merges. Fix that order before the run starts.
3. Run `py -I tools/scripts/gate_overlap.py --gates`. Run the commands it prints and no others. The last one is always `py -I tools/scripts/check_docs.py`.

In a worktree without `extracted/`, set `TOS_TREE` to a read-only extracted tree, for example `C:/Projects/TempleOS/extracted/TempleOS`. `test_kernel_ref.py` needs `vm/ref-base.img`.

## The usual gates

| Command | Time | Covers |
|---|---|---|
| `cargo fmt && cargo clippy --all-targets && cargo test` | minutes | The host crates |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | a minute | The kernel lint |
| `py -I tools/scripts/test_kernel.py` | allow 10 minutes, fifteen boots | Faults, machine set-ups, the desktop, the debugger |
| `py -I tools/scripts/test_kernel_ref.py` | about 40 seconds | Kernel state against the reference machine |
| `py -I tools/scripts/test_kernel_diff.py` | about 40 seconds, one boot | The differential HolyC programs in the kernel |
| `py -I tools/scripts/test_kernel_suite.py` | up to two hours | The OS test suite, only when the change needs it |

Start a long gate in the background and continue with the review or the documentation meanwhile. Concurrent boots in one checkout are safe: each has its own directory under `target/runs/`. Concurrent builds share `target/x86_64-unknown-uefi`, so a build with other `KERNEL_FAULT` or `KERNEL_TRACE` settings belongs in its own worktree.

A `cargo test` that hangs is stopped, not waited on.

## When a gate fails

Do not blame the change yet, and do not bisect.

1. Rerun the failing gate with `TOS_QEMU_ARGS="-accel whpx"`.
2. Rerun it on clean `main`, in a worktree or after `git stash push -u`.
3. Only a gate that passes on `main` and fails on the branch under WHPX is a regression of the branch.

On 2026-12-07 the plain TCG run of `test_kernel_diff.py` and the `-cpu max` and `-m 256` set-ups of `test_kernel.py` failed on `main` itself, each at a different point. Two sessions lost 55 and 28 minutes bisecting them as regressions. Never loosen a timing bound only to make TCG pass.

When the failure is a hang, a reset or corrupted memory, use the [debug-hung-kernel](../debug-hung-kernel/SKILL.md) skill. When the question is what the original does, use [ref-check](../ref-check/SKILL.md).

BattleLines (suite ID 9) is not part of the suite gate. The runner skips it as "skipped: #177", because 5.03 stalls there intermittently too (`docs/G8-Terminal-Stall.md`). Never rerun a chunk because of it.

## After a late rebase

Run `py -I tools/scripts/gate_overlap.py --gated <gated commit>`.

- When only ungated files changed (`docs/`, `*.md`, `.github/`, `.claude/`, `.codex/`, `tools/prototypes/`), the finished run stands.
- Otherwise build the kernel, run both clippy lines and one `test_kernel_diff.py` boot.
- Rerun one long gate only when a conflict was in code that gate covers, and say why in the pull request.

## Report

Name each gate that ran, with its result, and each gate that was skipped, with the reason. Something that was not booted is reported as not booted.
