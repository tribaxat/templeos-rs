# AD3 development recipe (preparation)

This document is the AD3 recipe of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md): change in a branch, inspect the diff, build, run host tests, boot a disposable VM, check acceptance, collect evidence, then keep or revert. Every command below already exists in this repository. No step adds an orchestration framework, a new entry point or a new script.

Status: this is a preparation slice of issue #34. The recipe has not been run end to end. AD2 (issue #33) is unfinished, and its structured guest events are not used here. Integrated acceptance of AD3 waits for AD2 to merge into `main`. The commands and paths below were checked against the sources of `tools/scripts/` at `origin/main` b409aaf and against `py -I tools/scripts/run_kernel.py --help`; no VM was booted and no build was run for this document.

## What is runnable now and what waits for AD2

| Part | State | Source |
|---|---|---|
| Per-run directories, `run.json` manifest, replay, retention | Runnable (AD1, merged) | `tools/scripts/run_kernel.py:1` |
| Acceptance by ordered substrings in the serial log | Runnable | `check` in `tools/scripts/test_kernel.py:62`, the `=== Name` split in `tools/scripts/test_kernel_diff.py:33` |
| Comparison with the original on the reference machine | Runnable from a checkout that holds `vm/ref-base.img` | `tools/scripts/tos_ref.py:124`, `tools/scripts/test_kernel_ref.py:33`, `tools/scripts/diff_ref.py:1` |
| A pass/fail verdict inside `run.json` | Not present. `result` holds `qemu_exit`, `timed_out`, `keys_typed`, `seconds`, `serial_bytes` and `serial_sha256`, or `failed_stage` and `error`; it never says whether acceptance passed | `tools/scripts/run_kernel.py:339` and `:346` |
| Structured guest events (readiness, test outcome) | Not available. Planned by AD2 (#33). Open pull requests for AD2 are unpublished contracts and are not used here | `docs/Agent-Desktop-Plan.md`, AD2 |

Until AD2 lands, acceptance means "the acceptance script exited 0 and printed its success line". The success lines are `kernel boot ok` (`test_kernel.py`), `kernel differential run ok: <n> programs` (`test_kernel_diff.py`) and `kernel matches the original: <n> facts` (`test_kernel_ref.py`). Each of these scripts raises `SystemExit` with a message starting `FAILED` or naming the differing programs, which exits with status 1.

`run_kernel.py` alone is not an acceptance check. It exits 0 after a kernel fault, after a panic and after a timeout: it prints `no exit after <n> s; QEMU stopped` and records `"timed_out": true`, but it does not fail. It exits non-zero only when a stage of the run itself fails (see "Failure checkpoints"). `result.qemu_exit` does not separate success from failure either: the kernel halts through `isa-debug-exit` both after a fault and after a `TOS_TEST_HC` program finishes, and the default run ends by a reset that `-no-reboot` turns into an exit. `--help` prints the usage and exits with status 1.

## Locations

| What | Where | Notes |
|---|---|---|
| Run record | `target/runs/<id>/` of the checkout, `<id>` = `YYYYMMDD-HHMMSS-<pid>-<n>` | Created by `new_run_dir`, `tools/scripts/run_kernel.py:168` |
| Manifest | `target/runs/<id>/run.json` | Written before the build, again before launch, and at the end, success or failure |
| Serial log | `target/runs/<id>/serial.log` | The text every acceptance script reads |
| Uncommitted changes at run time | `target/runs/<id>/source.diff` (`git diff HEAD --binary`) | Untracked files appear only in `run.json` `source.status` |
| Boot files of the run | `target/runs/<id>/esp/EFI/BOOT/BOOTX64.EFI`, `esp/TempleOS.IMG`, `esp/Test.HC`, `ovmf-vars.fd` | Private copies; a later build cannot replace them |
| Linker map | `target/runs/<id>/kernel.map` | Names the Rust function a fault dump's `rip` lies in |
| Shared build output | `target/x86_64-unknown-uefi/debug/kernel.efi`, `target/kernel.map` | Shared by every run of the checkout |
| Shared image cache | `target/esp/TempleOS.IMG` | Replaced whole, never edited in place; `TOS_IMAGE=new` rebuilds it |
| Suite output | `target/suite/` (logs, `result.md`, `shots/chunk<k>/`) | Shared: one suite per checkout at a time |
| Differential bundle | `target/TestDiff-<pid>.HC` | Removed after the run |
| Reference machine | `vm/ref-base.img`, per-run copies `vm/run-<pid>.{img,iso,con}` | Relative to the checkout; no override exists |

The process line on standard error names the run directory: `run recorded in target/runs/<id>` on success, `run failed at <stage>; recorded in target/runs/<id>` on failure.

## Preconditions

1. Work in a task worktree, not in the main checkout. User changes in the main checkout are never touched.
2. `cargo` is on `PATH` (the Bash tool's project hook adds `%USERPROFILE%/.cargo/bin`; other shells may not).
3. QEMU is in `C:/Program Files/qemu`. `run_kernel.py` takes OVMF from its `share/` directory.
4. A worktree has no `extracted/`, no `vm/` and no ISO (all ignored by `.gitignore`). Choose one of:
   - Set `TOS_TREE` to a read-only extracted tree, for example `TOS_TREE=C:/Projects/TempleOS/extracted/TempleOS`. This serves `run_kernel.py` and `test_kernel_suite.py` only.
   - Or extract into the worktree: `py -I tools/scripts/redsea_extract.py C:/Projects/TempleOS/TempleOS_v5-03.ISO extracted/TempleOS`. This also serves `cargo test`, whose corpus, `asm`, `diff`, `uasm` and `dsk` tests otherwise print `skipped: ... is missing` and pass without testing anything.
5. Reference-machine steps (`tos_ref.py run`, `diff_ref.py`, `test_kernel_ref.py`) read `vm/ref-base.img` relative to the checkout that runs them. Without it they stop with `vm/ref-base.img is missing; run: py -I tools/scripts/tos_ref.py make-base`. Building a base in the worktree takes about 4 minutes; do not write into the main checkout's `vm/` from a task.
6. Only one session builds per worktree with a given `KERNEL_FAULT`/`KERNEL_TRACE` setting; different settings rebuild the shared `target/x86_64-unknown-uefi`.

## Steps

### 1. Branch

```sh
git fetch origin
git switch -c <branch> origin/main
git status --porcelain            # must print nothing
git rev-parse HEAD                # record as BASE
```

Checkpoint: if `git status --porcelain` prints anything, stop. The recipe cannot tell its own edits from someone else's.

### 2. Change, and record ownership

Edit only the files the task owns. After the last edit, record the ownership list: every path the recipe created or changed, with the blob hash of its content.

```sh
git status --porcelain                        # every line must name an owned path
git ls-files --others --exclude-standard      # recipe-created files must be listed here
git hash-object -- <path> ...                 # record one hash per owned path
```

A path in `git status --porcelain` that is not in the ownership list means another writer is in the worktree. Stop and report it; do not include or revert it.

### 3. Inspect the diff

```sh
git diff --stat BASE
git diff BASE
git diff --check BASE                         # whitespace errors
```

The diff must contain only owned paths. LF line endings are required (`.gitattributes`).

### 4. Build and lint

```sh
cargo fmt
cargo clippy --all-targets
cargo build --target x86_64-unknown-uefi
cargo clippy -p kernel --target x86_64-unknown-uefi
```

`run_kernel.py` builds the kernel itself with `cargo build -p kernel --target x86_64-unknown-uefi` (debug profile) and records that command and the `KERNEL_FAULT`/`KERNEL_TRACE` values in `run.json` `build`.

### 5. Host tests

| Change touches | Command |
|---|---|
| Any Rust crate | `cargo test` (check its output for `skipped:` lines, see precondition 4) |
| HolyC back end | `cargo test -p holyc --test diff` (Windows x86-64 host only; `DIFF=Name` runs one program) |
| `run_kernel.py` or run records | `py -I tools/scripts/test_run_kernel.py` |
| RedSea, `mkimage.py`, `.Z` | `py -I tools/scripts/test_redsea.py` |
| Generated files | `sh tools/scripts/gen.sh`, then `git diff` must show only intended changes |

### 6. Disposable boot

```sh
py -I tools/scripts/run_kernel.py [timeout-seconds, default 60] [screenshot.ppm]
TOS_TEST_HC=Prog.HC py -I tools/scripts/run_kernel.py [timeout-seconds]
TOS_QEMU_ARGS="-accel whpx" py -I tools/scripts/run_kernel.py
```

Each boot is disposable: it gets a fresh firmware variable store and its own copies of the kernel, the RAM disk image and `Test.HC`. QEMU's `fat:rw:` drive writes only into the run's `esp/`. Nothing in the shared cache or in the source tree is written by the guest.

Do not set `TOS_IMAGE=new` while another run in the same checkout is starting: it replaces the shared cache `target/esp/TempleOS.IMG` for every later run (the replacement is atomic, and a run that already copied the cache is unaffected).

### 7. Acceptance

Compatibility behaviour (the original desktop, HolyC, kernel structures) is accepted against the original, never against a hand-written expectation:

```sh
py -I tools/scripts/test_kernel.py                 # about 6 minutes; 15 boots
py -I tools/scripts/test_kernel_diff.py [Name ...] # about 40 seconds; one boot
py -I tools/scripts/test_kernel_ref.py             # about 40 seconds; needs vm/ref-base.img
py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds] [shots-dir]
py -I tools/scripts/diff_ref.py [Name ...|--all]   # new .txt reference outputs
py -I tools/scripts/test_kernel_suite.py [chunk ...]   # up to about two hours
```

Modern-profile behaviour has no original to compare with. It is accepted against the explicit specification of its AD task and a test that checks it: until AD2 lands, a `TOS_TEST_HC` program or typed keys whose serial output an existing or task-owned script checks in order, in the style of `check` in `test_kernel.py`. Do not invent reference-machine expectations for features the original lacks.

A gate that fails is rerun on clean `main` (a separate worktree) and under `TOS_QEMU_ARGS="-accel whpx"` before the change is blamed. TCG runs (`test_kernel_diff.py` without WHPX, the `-cpu max` and `-m 256` set-ups of `test_kernel.py`) were seen failing on `main` on 2026-12-07. Never loosen a timing bound to make a gate pass.

### 8. Evidence

Retention removes the oldest finished runs beyond `TOS_RUNS_KEEP` (default 20) after every run. `test_kernel.py` alone makes 15 runs, so a session's first runs can be pruned before the evidence is collected. Either set `TOS_RUNS_KEEP` high enough for the session (for example `TOS_RUNS_KEEP=100`), or copy each needed `target/runs/<id>/` out of `target/runs/` right after its run.

The evidence bundle of one iteration is:

| Item | From |
|---|---|
| Base and head revisions | `git rev-parse BASE HEAD` |
| The change | `git diff BASE..HEAD` (and `git diff` if uncommitted) |
| The ownership list | Step 2 |
| Each run's identity | `run.json`: `id`, `source.head`, `source.dirty`, `source.diff_sha256`, `build.kernel_sha256`, `build.env`, `image.sha256`, `image.source`, `firmware.code_sha256`, `firmware.vars_sha256`, `qemu.args`, `keys`, `timeout` |
| Each run's outcome | `run.json` `result`, and `serial.log` (its hash is `result.serial_sha256`) |
| Acceptance | The exact command, its exit status and its last line (`kernel boot ok`, `FAILED [...]: ...`) |
| Screens | The `screenshot.ppm` path, or the `shots` directory |

A recorded run is reproduced with:

```sh
py -I tools/scripts/run_kernel.py --replay target/runs/<id>
```

Replay uses the recorded kernel, image, `Test.HC`, firmware, QEMU arguments, timeout and keys; it does not build. It refuses with `replay: <path> does not match the recording of <id>` when any of them has changed hash. A replay records its own new run directory with `replay_of` naming the original.

### 9. Keep or revert

Keep: stage owned paths only, by name, and commit.

```sh
git add -- <owned path> ...
git diff --cached --name-only                 # must equal the ownership list
git commit
```

Revert, before commit: touch only owned paths, and only those still in the state the recipe left them in.

1. For each owned path, compare `git hash-object -- <path>` with the hash recorded in step 2. A path whose hash changed was edited by someone else: leave it and report it.
2. A tracked path the recipe changed: `git restore --source=BASE --staged --worktree -- <path>`.
3. A path the recipe created: confirm it is in `git ls-files --others --exclude-standard`, then delete that one file. Never use `git clean`, `git reset --hard`, `git checkout .` or `git stash` for a recipe revert: they act on the whole tree, and the stash stack is shared with other worktrees.
4. `git status --porcelain` must then list no owned path.

Revert, after commit on the recipe's own branch: `git revert <commit>` for each recipe commit, newest first. The commits are recipe-owned only if `git diff --name-only BASE..HEAD` lists only owned paths. A branch that was never pushed may instead be left unmerged and deleted by the user.

Run records under `target/runs/` are not source and are not reverted; retention removes them.

## Failure checkpoints

`run.json` `result.failed_stage` names where a run stopped. Every failure is recorded before the error is raised, so the run directory always explains itself.

| `failed_stage` or symptom | Meaning | Evidence | Next action |
|---|---|---|---|
| `record` | Reading the source revision or toolchain failed | `run.json` `result.error` | Check `git` and `cargo` on `PATH` |
| `build` | `cargo build failed with <n>` | Compiler output on standard error; `run.json` `build` | Fix the change; the previous runs' kernels are untouched |
| `inputs` | Copying the kernel or building the image failed, for example `<tree> is missing` | `run.json` `result.error` | Set `TOS_TREE` (precondition 4) |
| `replay` | A recorded input changed hash, or the run directory is gone | `replay: ... recorded ..., found ...` | Replay a run that still exists and is unchanged |
| `launch` | QEMU did not start | `run.json` `qemu.args` | Check the QEMU path |
| `run` | Interrupted while running (also Ctrl-C); QEMU is killed | `run.json` `result` | Rerun |
| `result` | `QEMU wrote no serial log: it did not start` | `run.json` `qemu.args` | Check the firmware and image paths |
| `"timed_out": true`, exit 0 | The guest neither reset nor exited in time | `serial.log`; `no exit after <n> s; QEMU stopped` | Inspect the log's last lines; see the memory note on hung kernels |
| Fault dump in `serial.log`, exit 0 | The kernel faulted and halted; `halt` (`kernel/src/cpu.rs:363`) ends QEMU through `isa-debug-exit` (`kernel/src/serial.rs:64`) | `serial.log`, `kernel.map` | Look up the dump's `rip` in the run's `kernel.map` |
| `FAILED [<name>]: ...` | An acceptance step missing or out of order | The log printed above the message, and the run directory of that boot | Rerun on clean `main` and under WHPX before blaming the change |
| `pruning target/runs failed: ...` | Retention failed; the run's own outcome stands | Standard error | Remove nothing by hand while runs are active |

## Not covered by this preparation

- No step was executed end to end; AD3's first acceptance criterion is open.
- The recipe reads verdicts from script exit status and success lines. Replacing that with AD2's structured events is integration work after #33 merges.
- AD4 (deliberately failed change with recovery, sample run) builds on this recipe and is not part of it.
