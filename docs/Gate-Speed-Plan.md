# Faster and steadier gates

Status: accepted 2026-12-18; issues #733 to #740 filed. GT1 measured and GT2 merged (#744); GT7 merged (#747); GT6 merged (#748); GT3 and GT4 implemented on branch `gt3-parallel-boots` for three of the five tests (follow-ups #745, #746), measured at 54 to 57% with two workers; GT8 implemented 2026-12-19. Baseline `04d78c0b` (branch `ae-architecture-enforcement`, on `main` `ab6f9c85`), 2026-12-18.

## Goal and scope

An owner's final gates for a typical change finish in under 30 minutes of wall time on the lanes they hold. A gate that fails only under concurrent VM load is either fixed or listed in a flake register with an issue. A change to a desktop or kernel module runs the scenario tests that exercise it.

- In scope: parallel boots inside the slowest scenario tests, a split `test_kernel_diff.py`, the flake rule and register, module-to-scenario gate selection, and preparation of a fresh worktree. All four approaches were chosen by the user on 2026-12-18.
- Out of scope: fewer boots or display sizes per test (rejected for now: it lowers coverage); faster hardware or more lanes; the HolyC suite chunks (`tos_suite.py`, #177), which run on the reference machine and are not per-change gates; TCG timing runs (item 2 of the [coordination policy](Coordination-Policy.md)).

## Evidence

Durations are the average of the runs of 2026-12-17 and 2026-12-18 for HS3 (#730) and AE, measured with six WHPX VMs running at once unless noted. They come from the gate runner's per-command summaries, not from `run.json`.

| Gate | Minutes | Runs | Failed | Notes |
|---|---|---|---|---|
| `test_ad12_editor.py` | 29 | 9 | 3 | 30 boots one after another: about 20 of 23–50 s, then two scenarios of about 6 min, at two display sizes |
| `test_gui31_files.py` | 24 | 1 | 0 | |
| `test_ad20_release.py` | 22 | 1 | 0 | |
| `test_eve_preview.py` | 20 | 1 | 0 | needs `mkrelease.py` first |
| `test_ad12_terminal.py` | 14 | 1 | 0 | |
| `test_ad12_shell.py` | 12 | 1 | 0 | |
| `test_kernel.py` | 9 | 1 | 0 | already boots in parallel with `TOS_KERNEL_JOBS` (`tools/scripts/verification.py:355`) |
| `test_kernel_diff.py` | 4.5 | 4 | 1 | one boot, 300 s timeout (`tools/scripts/test_kernel_diff.py:30`) |
| `test_ad15_agent.py` | 6.6 | 2 | 1 | failed under load, passed alone |

- Gate selection is narrow for most changes. `gate_overlap.gates()` gives 8 commands for `desktop/src/win/panel.rs`, `desktop/src/term.rs` or `klib/src/date.rs`; 6 for `kernel/src/pci.rs`, `kernel/src/proc/files.rs` or `tls/src/lib.rs`; 11 for `klib/src/sys.rs`; 10 for `tools/apps/edit.rs`. HS3 needed about 60 commands only because it changed shared scripts, the SDK and many apps.
- That narrowness is also a coverage gap. Those 8 commands for `desktop/src/win/panel.rs` are formatting, clippy, `cargo test` and the three kernel checks; no window or shell scenario such as `test_ad11_windows.py` or `test_ad12_shell.py`. `users()` (`tools/scripts/gate_overlap.py:136`) finds tests by the app or fixture paths they name, and the kernel's use of `desktop` is not one of them. The `klib::{look, ui}` import left in `tools/apps/logview.rs` by HS3 surfaced only in the full run.
- `test_kernel_diff.py` takes 253 to 260 s alone against its 300 s timeout. Its docstring, written in `b9db947d` on 2026-12-07, says "about 40 seconds", and one ledger entry records 52 s. Under six VMs it timed out twice in two days (`No exit after 300 s`), each time partway through a program and not in the same one. The ledger's `gateFailureSignal` of 2026-12-14 records three owners timing out on it at once; #233 tracks a Carry stall of the same test under TCG.
- Flake history: #521 (`test_ad17_local`, open), #693 (same test, closed), #673 (`test_gui26_procs` hash, closed), #214 (a typed key lost under TCG, in the ledger), #177 (suite chunk, out of scope). The race in `test_ad12_editor.py`'s project step, where the scan finished before Esc arrived, was fixed in #730 by a larger fixture. Its final screen check, which raced with the fixture's hash log, was fixed in #749.
- A fresh worktree fails several gates at once on missing inputs, and `--gates` does not say what to prepare: `target/sdk/sdk.img` (`gate_overlap.py --sdk`), `target/TempleOS.img` (`mkrelease.py`, for `test_eve_preview.py`), the AD26 download cache under `target/ad26/` (`test_ad26_wasi.py --fetch`), and `vm/ref-base.img` (copied from the main checkout).
- Running gates on several lanes is done by hand: one worktree per lane, a hand-split command list, and serialised preparation. In three runs a lane stopped right after `test_ad26_wasi.py --fetch` with no failure recorded. The cause was the hand-made runner: it read its command list from stdin in a `while read` loop, and WSL, started by `--fetch`, consumed the rest of that stdin. Running each command with `< /dev/null` fixed it.
- The AE gate run (#732, 68 commands at `dc6cb7bf`) added two load failures that passed alone: `test_ad8_install.py` (`app install refused: image 1: manifest error -8`, 254 s alone) and `test_ad11_windows.py` (`no final frame after 'proc 1: test windows.children pass'`, 224 s alone).

Not verified:

- Why `test_kernel_diff.py` went from about 40 s to about 255 s alone: more programs (47 now), a slower boot or compile, or both.
- Why `test_ad8_install.py` returns `manifest error -8` under load: an error code, not a timeout, so possibly a real race.

## Decisions for the user

Decided on 2026-12-18:

1. Slow scenario tests run their independent boots in parallel on the lanes their owner holds, as `test_kernel.py` does with `TOS_KERNEL_JOBS`. No boot or display size is dropped.
2. `test_kernel_diff.py` is split into several boots that each stay well under 300 s, run in parallel. No timeout is raised. (Superseded by GT1's result: the gate ran under TCG against policy; it now runs under WHPX in about a minute, see GT2.)
3. A gate that fails gets one rerun with no other VM running. A pass then counts only when the rerun is recorded, and the gate goes into a flake register with an issue until it is fixed. There are no automatic or silent retries.
4. `gate_overlap.py` selects the scenario tests whose code uses a changed `desktop`, `klib` or `kernel` module.

Decided on 2026-12-18, the recommendations accepted:

5. A test's boots use as many lanes as the owner holds, up to the policy's per-task grant, following the existing `TOS_KERNEL_JOBS` and `TOS_SUITE_JOBS` rules and the coordinator's admission.
6. The flake register is a table in `docs/Gate-Flakes.md`, one row per gate with its issue, symptom, first and last seen, so it is reviewed in pull requests and readable offline.

## Steps

Ordered by risk and payoff: first measure and fix the shared runner pieces, then the slowest tests.

### GT1: measure `test_kernel_diff.py`

- Files: none changed; a measurement note in this plan.
- Work: boot it alone on `main` and at `b9db947d`, recording the time to the first program and per program from the serial events. Bisect only if the per-boot overhead, not the program count, explains the growth.
- Invariant: no code change; a finding either names the commit or component that slowed the boot, or shows the growth is the added programs.
- Acceptance: the note states the split for GT2 (how many programs per boot) with each boot's measured time.
- Blocks: GT2. A boot-time regression found here gets its own issue and owner.

### GT1 result

Measured on 2026-12-18 on one lane (details in #733): the full set times out at 300 s under the default accelerator even at `b9db947d`, the commit whose docstring says "about 40 seconds", so the code did not regress. The default accelerator is TCG: neither `test_kernel_diff.py` nor `run_kernel.run` adds one, and `--gates` prints the plain command. Under `-accel whpx` all 47 programs pass in 49 to 57 s. Coordination policy item 8 already requires this gate under WHPX.

### GT2: run `test_kernel_diff.py` under WHPX by default

- Changed by GT1's result: the split is no longer needed. `test_kernel_diff.py` passes `-accel whpx` unless `TOS_QEMU_ARGS` is set, so a TCG run (#233) stays possible with `TOS_QEMU_ARGS="-accel tcg"`.
- Files: `tools/scripts/test_kernel_diff.py`, `docs/Commands.md`, `docs/AD3-Development-Recipe.md`, the kernel-gates skill.
- Acceptance: the default run records `-accel whpx` and passes all programs in about a minute; `TOS_QEMU_ARGS="-accel tcg"` records TCG.
- The split described in decision 2 is kept in reserve for when the WHPX time passes about 150 s.

### GT3: a shared boot pool for scenario tests

- Files: `tools/scripts/verification.py` (the pool already used by `test_kernel.py`), `tools/scripts/test_ad12_editor.py`, `tools/scripts/run_kernel.py` (one boot's build environment, the selector built under the kernel's lock, a stop event) and the self-tests `tools/scripts/test_verification.py` and `tools/scripts/test_run_kernel.py`. GT4 adds `test_ad12_terminal.py` and `test_gui31_files.py`.
- Change: expose the pool as a small helper that takes a list of independent boot functions and runs them with `TOS_KERNEL_JOBS` workers, each with its own run directory, disk copy and display output. Convert the editor's independent boots to it.
- Invariant: each boot gets the same image, keys and checks as when run alone; results are reported in the original order; the test fails if any boot fails.
- Edge cases: boots that share a disk file or a screenshot path are not run concurrently (each boot copies its disk first, as `run_kernel.run` does today); an interrupted test stops its running boots; `TOS_KERNEL_JOBS=1` gives today's order and output.
- Acceptance: `test_ad12_editor.py` with two workers finishes in at most 60% of its one-worker time, passes three runs in a row, and its log lists the same checks.
- Waits for: decision 5. Blocks: GT4.

### GT4: convert the other slow tests

- Files: `tools/scripts/test_gui31_files.py`, `test_ad20_release.py`, `test_ad12_terminal.py`, `test_ad12_shell.py`. `test_eve_preview.py` follows one disposable disk through a chain of boots and stays sequential.
- Change: per test, confirm which boots are independent (a boot that reads the disk another wrote is not), then move those to the GT3 pool.
- Acceptance: per test as in GT3, with the measured times recorded in this plan.
- Waits for: GT3. Blocks: nothing.

### GT3 and GT4 result

Implemented on branch `gt3-parallel-boots` (#734). `verification.boots` runs cases of boots with `TOS_KERNEL_JOBS` workers; a case may wait for the earlier case whose disk it starts from. `run_kernel.run` takes `build_env` for one boot's fault build and builds the NVMe selector under the same lock as the kernel. Boot independence, read from the sources:

| Test | Boots | Cases |
|---|---|---|
| `test_ad12_editor.py` | 30 | Two installation boots first. Per display size, the nine draft boots on that size's own copies of the installed disk, and the recover, find, Save As, editor and project boots on another copy. These five each read what the previous wrote. Before the change the second size started from the first size's disk; now each size starts from the freshly installed disk, as the first size did. |
| `test_ad12_terminal.py` | 10 | Per display size: its own installation (two boots, one installation at a time because `ad7.install` uses module globals), then the session, reboot and offline help boots on that drive. |
| `test_gui31_files.py` | 34 after installation | Per scale a chain on its own disk. The capacity, purge and collision boots fork a copy and run beside it. The trash and wide-move rollback halves each start from a copy of scale 2's final disk. |
| `test_ad12_shell.py` | 19 | One chain, not converted. The second display size checks that the first size's captures survived the reboot. The fault and replay boots continue on that disk. Only the nine SDK namespace boots are separable, and they share a writable scratch disk. |
| `test_ad20_release.py` | 27 after installation | The main chain stays one chain. The four branches (partial, retained, launch, restart) each start from a copy of the fresh or the created disk, and nothing later reads their disk. They keep the disk, the output directory and the slot helpers as module globals, so each runs as its own process of the script in `target/ad20release/STAGE/`, not as a thread of `verification.boots`, against the main process's model server. The X4 publication kernel is built once in `prepare()`, before any boot. |

Timings on 2026-12-18 at `0df6e93b`, WHPX, one test at a time with no other VM on the host (QEMU processes sampled every 10 s: never more than the test's workers). Wall seconds of the whole command, including builds and installation:

| Test | `TOS_KERNEL_JOBS=1` | `TOS_KERNEL_JOBS=2`, three runs | Ratio |
|---|---|---|---|
| `test_ad12_terminal.py` | 859 | 480, 481, 481 | 56% |
| `test_ad12_editor.py` | 1965 | 1057, 1053, 1056 (failed), then 1046, 1058, 1049 | 54% |
| `test_gui31_files.py` | 1509 | 861, 852, 866 | 57% |

Each run reports the same checks as the one-worker run. The editor's third two-worker run failed one check: `screen 1920x1080 hash 9c242fbf71b3c7ca, logged (1920, 1080) 6419aab11d0fe790`. Its fixture `tools/fixtures/ad12/edit_sup.rs` logs the screen hash repeatedly until the run ends. The test compares the dump taken at the timeout with the last hash logged. That run logged `9c242fbf…` 23 times, then one new frame in the two seconds between the dump and QEMU's exit. The race is in the oracle, not the pool. The next three two-worker runs passed.

### GT5: the flake rule and register

- Files: `docs/Gate-Flakes.md` (new, decision 6), `docs/Coordination-Policy.md` (one item), `.agents/skills/templeos-kernel-gates/SKILL.md`, `docs/README.md`.
- Rule: a failing gate is rerun once with no other VM running. If the rerun passes, the owner records both run directories and adds or updates the gate's row, with an issue. A gate with an open row still needs a recorded pass for each change; fixing the cause closes the row. Two failures alone are a real failure.
- Initial rows: `test_kernel_diff.py` under load (until GT2), `test_ad15_agent.py`, `test_ad8_install.py` and `test_ad11_windows.py` under load (new issues), `test_ad17_local.py` (#521).
- Acceptance: `check_docs.py` passes; the kernel-gates skill names the rule; the next owner report that uses a rerun links its row.
- Waits for: decision 6. Blocks: nothing.

### GT6: module-to-scenario selection

- Files: `tools/scripts/gate_overlap.py` and its self-test.
- Change: build the map from source, not by hand: for each scenario test, the apps and fixtures it builds (already known to `users()`), the `#[path]` modules those include, and, for tests that boot the kernel, the kernel modules on the path of the feature (for example `proc/window.rs` and `desktop::win` for `test_ad11_windows.py`). A change to a module then selects the tests that include or exercise it.
- Invariant: selection only grows. Every command `--gates` gives today, it still gives.
- Edge cases: a module that many apps include, such as `desktop/src/ui.rs`, selects all of their tests, and that is the expected cost; generated files keep their current rules; docs-only changes still select nothing.
- Acceptance: the self-test asserts that `desktop/src/win/panel.rs` selects `test_ad11_windows.py` and `test_ad12_shell.py`, that `desktop/src/edit.rs` selects `test_ad12_editor.py`, and that the HS3 change set selects at least what it ran.
- Waits for: nothing. It was meant to land after GT3 and GT4, which pay for the added tests; it landed first, so until #734 merges every `win/` change adds `test_ad12_editor.py` (about 35 minutes) to its gates.
- As built (`module_users()`): `--gates` only; `--focus` is unchanged and stays host-only. A changed `desktop/src`, `klib/src` or `kernel/src` file selects (1) the tests named after a plan ID in the `//!` header of the file or of its module root, `{module}.rs` or `{module}/mod.rs` (`test_gui56_*.py` for GUI56; `desktop/src/win.rs` gives AD11, AD12 and AD15 to every `win/` file); (2) the tests that name the module (`desktop::win`, `klib/src/sys`); and (3) the tests of the apps and fixtures that include the file or its module root by `#[path]`, with those tests' importers as for an app change. `tests.rs` and `*_tests.rs` select nothing. The plan asked for kernel feature modules such as `proc/window.rs`; feature paths could not be derived from source, so the kernel uses the same three routes, and 20 of the 55 kernel files now select scenario tests. A header that names an ID only to exclude it still selects it: `kernel/src/ad5.rs` ("not AD6's, not AD7's") selects AD6 and AD7 tests, which is accepted. Measured `--gates` commands for one changed file: `win/panel.rs` 16 (was 8), `edit.rs` 17, `ui.rs` 31, `look.rs` 33, `keys.rs` 9, `klib/src/shell/expand.rs` 21, `proc/files.rs` 10 (was 6), `kernel/src/pci.rs` and `klib/src/date.rs` unchanged. Selection only grows: the self-test compares a fixed path list with and without GT6 in both modes, pins one test reachable by each route alone, and nine mutants of the routes and rules each fail it. The HS3 check, "selects at least what it ran", follows from that; the self-test does not replay git history.

### GT7: preparation and a lane runner

- Files: `tools/scripts/gate_overlap.py` (a `--prepare` mode), new `tools/scripts/gate_run.py`, `docs/Commands.md`.
- `--prepare` creates or checks, for the commands `--gates` selects: the SDK image, `vm/ref-base.img` (copied from the main checkout when absent), the AD26 download cache (reused by hash from any checkout that has it, else fetched with the user's network permission) and the release medium. It prints what it did.
- `gate_run.py` runs `--gates` on the lanes the owner holds: one worktree per lane at the same head, preparation once per worktree, one summary of every command with its time, and the GT5 rerun rule. It replaces the hand-made runner used for HS3 and AE.
- As built: preparation is done once per worktree by `--prepare` with the exact command list before any command runs, so no command carries its own preparation; workers take commands from one shared queue, longest first by `target/gate_run/times.json` of earlier runs, which balances the lanes without a fixed split. Commands are trusted input run through the shell; each must be `py -I tools/scripts/<name>.py [args]` or `cargo [args]`. A command is stopped with its process tree after a wall-clock limit (`--timeout`, default 7200 s). The rerun follows [the flake register](Gate-Flakes.md): only a gate with a row is rerun, once, in the worktree it failed in, after the queue is empty and while no QEMU runs; the QEMU list at rerun start and both runs' directories go into `summary.json`, and a rerun pass makes the exit status 2 ("needs review") rather than 0, because the reviewer still matches the failed log against the row. A failure of a gate without a row is final. The runner sets `TOS_TREE` to the main checkout's extracted tree and `CARGO_BUILD_JOBS` to 4 when unset, and refuses a set `CARGO_TARGET_DIR`; it does not otherwise stop six cold builds from starting at once.
- Acceptance, 2026-12-18 at `d22506b4`: the AE gate set (67 commands, a fixed file run with `--commands`) on six fresh lane worktrees passed 67 of 67 with no flaky or failed command, in 82 minutes of wall time including `--prepare` of every worktree. The same set run by hand for AE took about 2.5 hours with stragglers and reruns. The longest commands were `test_ad12_editor.py` (35 min) and `test_gui31_files.py` (28 min), which #734 addresses.
- Edge cases: every command runs with stdin closed, so a child that reads stdin (WSL does) cannot consume the runner's input; a command that cannot start, is stopped by an interrupt, or never leaves the queue is reported as a failure ("did not run" for the last), never dropped or passed; on interrupt no new command starts, the queue is emptied and each running command's process tree is stopped; a dirty or different head on a lane worktree refuses to start. QEMU processes left by earlier, unrelated runs are not looked for: the rerun check refuses to rerun while any QEMU runs, and the owner stops strays by hand.
- The acceptance run below used the runner at `d22506b4`. The review repairs of #747 (missing-command accounting, timeout, interrupt, register-based reruns, command allowlist) changed `gate_run.py` after it; their paths are covered by `gate_run.py --test` with fake commands, including a real timeout and interrupt that leave no process behind, but not by a second VM run.
- Acceptance: the AE gate set runs from one command on six lanes with every command accounted for, and its total wall time is recorded in this plan.
- Waits for: nothing. Blocks: nothing; GT2 to GT4 use it for their measurements once it exists.

### GT8: every free lane, a run that outlives its caller, and a machine-wide VM limit

- Evidence, from the T3 threads of 2026-12-19: the owner of #371 ran 55 commands with `gate_run.py` on one lane from 09:19 to 14:25 UTC, and the owner of #643 ran 38 on one lane in about three hours, while lanes 4 to 6 stood free all day. Both met the two-hour limit on an agent's background command: the first run was ended after 19 of 55 commands and continued as three hand-made `--commands` chunks. A fresh worktree had no `times.json`, so "longest first" had nothing to sort by. The step-by-step checklist before a final run existed only as prose.
- Decided by the user on 2026-12-19: (7) at final validation the coordinator grants an owner every free lane; (8) GitHub Actions no longer run on pull requests.
- Files: `tools/scripts/gate_run.py`, `tools/scripts/run_kernel.py`, `tools/scripts/test_run_kernel.py`, `docs/Coordination-Policy.md`, `docs/Commands.md`, the kernel-gates and ship skills, `.github/workflows/`.
- As built, `gate_run.py`: `--detach` starts the run as its own process (outside the caller's job object where Windows allows) and `--status` reads its progress; every finished command is appended to `results.jsonl`, and `--resume` skips the commands that passed at the same head in an earlier run; the quick checks (cargo lines, `arch_check.py`, `check_docs.py`, `test_kernel_diff.py`) run first and alone, and a failure there ends the run; `times.json` lives in the main checkout. The flake register pattern now also matches a row whose command carries arguments (`test_kernel.py --smoke`), which was never rerun before.
- As built, `run_kernel.py`: each boot holds one of `TOS_VM_SLOTS` lock files (default 8) in the main checkout's `.git/vm-slots/` from just before QEMU starts until it ends, and waits for one before its timeout starts. The operating system frees the lock when the process ends.
- Invariant: a boot runs the same QEMU with the same arguments and timeout; only its start may be later. A run that needs no waiting records `waited` 0.
- Not covered: QEMU started outside `run_kernel.run` takes no slot. A checkout older than this change takes none either.
- `test_ad20_release.py`, measured 2026-12-19 at `e24e08b1` in one warm worktree, WHPX, with another session's gate run on the host: 1385 s with `TOS_KERNEL_JOBS=1` and 786 s with 2 (57%), the same 27 boots and checks. With two jobs one branch boots beside the main chain, and a second one once the chain has ended.
- Still open: `test_eve_preview.py` (20 minutes) is not split. It is one hash chain by design (#641): `advance()` checks before every stage that the disk still has the hash the previous stage recorded, and `--check` verifies the whole chain. Running its stages side by side means changing that evidence format to a tree, which is a decision about #641, not a runner change. It now sets the length of a run that selects it.
- Acceptance: the self-tests of `gate_run.py` and `test_run_kernel.py`, and this change's own gate list run with `--detach` on several lanes, with its wall time recorded in the pull request.

## Gates

- GT1: none; measurements only.
- GT2, GT3, GT4: the changed test itself, alone and under load as in each step's acceptance, plus `py -I tools/scripts/gate_overlap.py --test` when GT6 changes selection. These are host scripts; no kernel change, so the three kernel checks are not required unless `--gates` lists them.
- GT5: `py -I tools/scripts/check_docs.py`.
- GT6: `py -I tools/scripts/gate_overlap.py --test`; then the newly selected tests on one desktop change, to show they pass on `main`.
- GT7: `gate_run.py --test` (a self-test with fake commands, no VM) and one real run of the AE gate set.
- GT8: `gate_run.py --test`, `test_run_kernel.py`, and every QEMU test, which a change to `run_kernel.py` selects.
- Telling an old failure from a new one: run the failing test on `main` with the same lanes and load; GT5's register records the result.
- Security review: not due. No unsafe code, parser or JIT change. GT7 copies files between checkouts and may fetch from the network; it fetches only the four pinned URLs with their pinned SHA-256 already in `test_ad26_wasi.py`.

## Parallel work

- GT1 and GT7 can start at once; they touch different files.
- GT2 waits for GT1. GT3 then GT4 are one owner's work on the scenario scripts.
- GT5 is docs and policy only, any time.
- GT6 edits `gate_overlap.py`, as GT7 does; one owner does both, or GT7 lands first.
- Every step changes host scripts or docs only, so none needs a quiet window on kernel or desktop code. Each needs VM lanes for its measurements: GT2 and GT3 to GT4 hold two lanes each while measuring, GT7 all lanes for its acceptance run.

## Documentation

- GT2, GT3, GT7: `docs/Commands.md` (the split, `TOS_KERNEL_JOBS` for scenario tests, `--prepare`, `gate_run.py`), `tools/scripts/AGENTS.md` for the pool helper's rule (each boot owns its disk and output paths).
- GT5: `docs/Gate-Flakes.md` (new, with its `docs/README.md` line), one item in `docs/Coordination-Policy.md`, the kernel-gates skill.
- GT6: `docs/Commands.md` "Focused checks" notes that selection includes the scenario tests of a changed module.
- Decisions 1 to 6 go into section 10 of `docs/RustPort-Plan.md` as D38 with the first GT pull request.

## Issues

Filed on 2026-12-18: #733 (GT1 and GT2), #734 (GT3 and GT4), #735 (GT5), #736 (GT6), #737 (GT7), and the load failures #738 (`test_ad15_agent.py`), #739 (`test_ad8_install.py`) and #740 (`test_ad11_windows.py`) under GT5.

## Risks

- Parallel boots overload the host and create new load flakes. Check: GT3 and GT4 acceptance runs under five other VMs, not only alone.
- Splitting `test_kernel_diff.py` hides a boot-time regression that GT1 should have found. Check: GT1's note is a prerequisite, and its result stays in this plan.
- Wider selection (GT6) raises gate time before GT3 and GT4 recover it. Check: record the selected minutes for three typical desktop changes before and after GT6.
- The rerun rule becomes a habit that hides real failures. Check: the register's "last seen" dates; a gate with three recorded reruns in a week gets priority for a fix.
- `gate_run.py` duplicates the coordinator's lane admission. Check: it only runs on lanes the owner already holds and never grants lanes itself.

## Next actions for the user

- The user said "go" on 2026-12-18, to start after the AE pull request merges: file the issues, then GT1 and GT7. The coordinator can dispatch the rest once it resumes.

Not checked: the cause of `manifest error -8` under load. The independence of the slow tests' boots is in the [GT3 and GT4 result](#gt3-and-gt4-result).
