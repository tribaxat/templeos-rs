---
name: templeos-kernel-gates
description: Choose TempleOS test gates, investigate failures and check results after a rebase.
---

# Kernel gates

The rules are in "Testing" and "Git and shipping" of `AGENTS.md`. This is the order to apply them in. Every command, with its time and what it needs, is in `docs/Commands.md`.

## During implementation

Use `py -I tools/scripts/gate_overlap.py --focus path` for the file being edited. Start with the smallest relevant host test or one named scenario. For a desktop boot check use `py -I tools/scripts/test_kernel.py --smoke`. Run the affected feature scenario once the behavior works. Keep the result if the tested inputs stay unchanged. A focused run never stands in for a broader final command.

`--focus` and `--gates` print `py -I tools/scripts/gate_overlap.py --sdk` first when a listed test boots the AD17 volume. Run it before the first boot and again after `tools/sdk/`, the compiler pins or the image change. It needs no VM and rebuilds a missing or stale image itself from the shared compiler cache. A failure means the image is in use by a boot, `tools/sdk/` changed without its manifest (run it with `--manifest` and commit the manifest), or the compiler pins changed (rebuild the compiler by hand). Never boot past a failure: the guest would fail minutes later for a reason unrelated to the change. It also names cached consumer disks older than the volume. Start their tests from the beginning, without `--from`, a stage argument or `--reuse`.

Under a coordinator, stop at the focused checkpoint of Fast path item 21 and start no long gate until the independent review is cleared.

Read the area rules once. Reopen them when relevant instructions change. Inspect the first failure and fix it before repeating diagnostics. During final commands follow [review ownership](../templeos-review-change/SKILL.md#independent-review) and gather evidence. The coordinator's independent review and rebase rules still apply.

## Before a final run

For distribution changes, see [the profile test matrix](../../../docs/Distribution.md#verification).
The host test builds packages without a VM. When first boot or default app selection changes,
also run the installed-image check in [Commands](../../../docs/Commands.md#distributions-and-the-host-sdk).
Report which profile booted and whether its second boot preserved the installations.
For changes to AD27 boot media, run `py -I tools/scripts/test_release.py` and use a distribution
built with `--boot` for the installed-image check.

Work through this checklist in order. Steps 1 to 6 take a few minutes. `gate_run.py` then does steps 3, 4 and 7 itself before any long gate starts, and stops at the first failure there, so do them by hand only to find a failure sooner.

1. **Rebase and settle the merge order.** Fetch and rebase on `origin/main`. A finished long run is never repeated because of a later rebase, so the rebase comes first. Then run `py -I tools/scripts/gate_overlap.py`. It lists the open pull requests that share files with the branch. One that shares gated files merges first, or is held until this branch merges. Fix that order before the run starts.
2. **List and count the gates.** Run `py -I tools/scripts/gate_overlap.py --gates` and count the commands it prints. Run those commands and no others. The last one is always `py -I tools/scripts/check_docs.py`. A change to a shared script such as `run_kernel.py` can select every QEMU test, so plan lanes and time from the count, not from a guess.
3. **Lint and docs.** `cargo fmt`, `cargo clippy --all-targets`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `py -I tools/scripts/arch_check.py` and `py -I tools/scripts/check_docs.py`, as far as `--gates` lists them.
4. **Host tests.** The `cargo test` and host self-test commands `--gates` lists.
5. **Independent review.** Get the review of [review ownership](../templeos-review-change/SKILL.md#independent-review) and fix what it finds now. A fix after the full run would repeat it.
6. **Prepare the inputs.** `py -I tools/scripts/gate_overlap.py --prepare` in each lane worktree.
7. **Canary.** `py -I tools/scripts/test_kernel_diff.py`, one WHPX boot of about a minute, when `--gates` lists it. The runner runs it with the quick checks.
8. **The full set, in parallel and detached.** `py -I tools/scripts/gate_run.py --detach` with one worktree per lane you hold (see [Commands](../../../docs/Commands.md)). It returns at once; poll `py -I tools/scripts/gate_run.py --status` (exit 3 while it runs, 4 when the runner was killed) no more than every few minutes. It runs the quick checks first, then the other `--gates` commands from one queue, longest first, and applies the flake rule below. A run that was stopped, or one whose failure you fixed without changing the head, continues with `--resume`, which skips what already passed at this head.

In a worktree without `extracted/`, set `TOS_TREE` to a read-only extracted tree, for example `C:/Projects/TempleOS/extracted/TempleOS`. `test_kernel_ref.py` needs `vm/ref-base.img`.

### Lanes

- The coordinator hands out VM lanes ([coordination policy](../../../docs/Coordination-Policy.md) item 2). Boot only on lanes granted to you.
- Never run two sessions' VMs at the same time on lanes nobody granted. Concurrent load is what triggers the known flaky gates.
- Ask for every free lane at final validation ([coordination policy](../../../docs/Coordination-Policy.md) item 2) and say how many commands `--gates` lists. On 2026-12-19 a 55-command run on one lane took five hours while three lanes stood free.
- Never start the full set as a foreground or background command of the agent itself: its two-hour limit ends the run. Use `--detach`. Never split the list into hand-made chunks; use `--resume`.
- With two or more lanes, set `TOS_KERNEL_JOBS=2` for the run: the scenario tests that support it then boot two VMs each.
- Every boot takes one of the machine's VM slots (`TOS_VM_SLOTS`, default 8) and waits for a free one before its timeout starts. Leave the variable alone.
- Run the full set with `gate_run.py` across your lanes. Never run the gates one by one by hand or from a hand-written script: the AE set of 67 commands took about 2.5 hours by hand and 82 minutes with `gate_run.py` on six lanes ([GT7](../../../docs/Gate-Speed-Plan.md#gt7-preparation-and-a-lane-runner)).

## The usual gates

| Command | Time | Covers |
|---|---|---|
| `cargo fmt && cargo clippy --all-targets && cargo test` | minutes | The host crates |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | a minute | The kernel lint |
| `py -I tools/scripts/test_kernel.py` | allow 10 minutes, fifteen boots | Faults, machine set-ups, the desktop, the debugger |
| `py -I tools/scripts/test_kernel_ref.py` | about 110 seconds under TCG, 75 under WHPX, always the full 60 s boot | Kernel state against the reference machine |
| `py -I tools/scripts/test_kernel_diff.py` | about 60 seconds, one WHPX boot (TCG with `TOS_QEMU_ARGS="-accel tcg"` exceeds 300 s, #233) | The differential HolyC programs in the kernel |
| `py -I tools/scripts/test_kernel_suite.py` | up to two hours | The OS test suite, only when the change needs it |

Start a long gate in the background and continue with the review or the documentation meanwhile. Concurrent boots in one checkout are safe: each has its own directory under `target/runs/`. Concurrent builds share `target/x86_64-unknown-uefi`, so a build with other `KERNEL_FAULT` or `KERNEL_TRACE` settings belongs in its own worktree.

A `cargo test` that hangs is stopped, not waited on.

## When a gate fails

Do not blame the change yet, and do not bisect.

1. Rerun the failing gate with `TOS_QEMU_ARGS="-accel whpx"`.
2. Rerun it on clean `main`, in a worktree or after `git stash push -u`.
3. Only a gate that passes on `main` and fails on the branch under WHPX is a regression of the branch.

On 2026-12-07 the plain TCG run of `test_kernel_diff.py` and the `-cpu max` and `-m 256` set-ups of `test_kernel.py` failed on `main` itself, each at a different point. Two sessions lost 55 and 28 minutes bisecting them as regressions. Never loosen a timing bound only to make TCG pass.

### The flake rule

A gate that fails on a load or timing symptom (a timeout, a missing frame, event or guest message, or the error its register row names) gets one rerun, by itself, with no other VM running. No automatic retries and no second rerun. The rerun pass counts only when the gate has a row with an open issue in [the flake register](../../../docs/Gate-Flakes.md), added in the same pull request if missing. The pull request or owner report links the row and records both run directories and the QEMU processes running at the rerun. The reviewer confirms that the failed run's symptom matches the row exactly. A build, lint, host test or output comparison failure is deterministic and is never rerun into a pass. A deterministic failure, or a failed rerun, is a real failure: continue with the steps above. Typing failures of `test_kernel.py` follow "An intermittent typing failure" below, not this rule. The full rule is in the register (Fast path item 11 (g) of the [coordination policy](../../../docs/Coordination-Policy.md)).

### An intermittent typing failure

When one machine set-up of `test_kernel.py` fails at a typed step (`'42'` or `'392'` missing, or a run that fails at stage keys) and the others pass, isolate that set-up instead of repeating the whole gate:

1. Keep the failed run's directory from the last "recorded in" line. Its `run.json` holds the typed keys, the guest events and the stage that failed.
2. Run `py -I tools/scripts/test_kernel.py --typing <set-up> 10` with `smp4`, `ram5g`, `q35`, `ram256`, `cpu-max` or `whpx`. It boots that set-up unchanged up to ten times and stops at the first failure. Unset `TOS_SMP` first.
3. Run the same command on clean `main`. A failure rate that `main` shares is not a regression of the branch: file it with both rates and the run records, name the issue in the pull request, and keep the gate's result as it was.
4. A failure only the branch shows is a regression. Compare the failed and a passed `run.json` before changing code.

An isolated run is a diagnostic. It never replaces the full gate, and it is never a reason to loosen a timing bound.

When the failure is a hang, a reset or corrupted memory, use the [debug-hung-kernel](../templeos-debug-hung-kernel/SKILL.md) skill. When the question is what the original does, use [ref-check](../templeos-ref-check/SKILL.md).

BattleLines (suite ID 9) is not part of the suite gate. The runner skips it as "skipped: #177", because 5.03 stalls there intermittently too (`docs/G8-Terminal-Stall.md`). Never rerun a chunk because of it.

## After a late rebase

Run `py -I tools/scripts/gate_overlap.py --gated <gated commit>`.

- When only ungated files changed (`docs/`, `*.md`, `.github/`, `.githooks/`, `.claude/`, `.codex/`, `tools/prototypes/`), the finished run stands.
- Otherwise build the kernel, run both clippy lines and one `test_kernel_diff.py` boot.
- Rerun one long gate only when a conflict was in code that gate covers, and say why in the pull request.

## Report

Name each gate that ran, with its result, and each gate that was skipped, with the reason. Something that was not booted is reported as not booted.

[Claude command](../../../.claude/skills/kernel-gates/SKILL.md)
