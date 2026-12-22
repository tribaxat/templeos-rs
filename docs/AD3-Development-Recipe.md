# AD3 development recipe

This document is the AD3 recipe of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md): change in a branch, inspect the diff, build, run host tests, boot a disposable VM, check acceptance, collect evidence, then keep or revert. Every command below already exists in this repository or in Git. No step adds an orchestration framework, a new entry point or a new script.

Status: this recipe was run end to end on 2026-12-09 at `origin/main` 421c0d7 (issue #34); the run IDs, hashes and outcomes are in [the evidence report](evidence/AD3-2026-12-09.md). One iteration changed the runner (I47), passed the host tests and the kernel, reference and differential gates under WHPX, and was kept. A second iteration made a deliberately wrong modern-behaviour sample plus an image-input change, failed its specification although the guest reported `test pass`, and was reverted with only its own paths touched while a file of another writer survived. A kept run was replayed from its recorded inputs. The Git mechanics of steps 2, 8 and 9 were also checked in a disposable Git repository, and the path check of step 9.3 on disposable junction fixtures (Python 3.14.6).

## What decides a result

| Part | Where | Source |
|---|---|---|
| Per-run directories, `run.json` manifest, replay, retention | AD1 | `tools/scripts/run_kernel.py:1` |
| Development guest events: `ready prompt`, `test <name> pass/fail`, diagnostics; recorded under `run.json` `guest_events` | AD2, [AD2-Guest-Events.md](AD2-Guest-Events.md) | `tools/scripts/guest_events.py:1`, `record_guest_events` in `tools/scripts/run_kernel.py` |
| Acceptance by ordered substrings in the serial log | Compatibility gates | `check` in `tools/scripts/test_kernel.py:66`, the `=== Name` split in `tools/scripts/test_kernel_diff.py:34` |
| Comparison with the original on the reference machine | Compatibility gates, from a checkout that holds `vm/ref-base.img` | `tools/scripts/tos_ref.py:124`, `tools/scripts/test_kernel_ref.py:37`, `tools/scripts/diff_ref.py:1` |
| A pass/fail verdict inside `run.json` | Not present. `result` holds `qemu_exit`, `timed_out`, `keys_typed`, `seconds`, `serial_bytes` and `serial_sha256`, or `failed_stage` and `error`; `guest_events` holds evidence, never an acceptance | `tools/scripts/run_kernel.py:415` and `:425` |

Compatibility acceptance means "the acceptance script exited 0 and printed its success line", except for the suite (step 7). The success lines are `kernel boot ok` (`test_kernel.py`), `kernel differential run ok: <n> programs` (`test_kernel_diff.py`) and `kernel matches the original: <n> facts` (`test_kernel_ref.py`). Each of these scripts raises `SystemExit` with a message starting `FAILED` or naming the differing programs, which exits with status 1. Modern acceptance is the specification check of step 7.

`run_kernel.py` alone is not an acceptance check. It exits 0 after a kernel fault, after a panic and after a timeout: it prints `no exit after <n> s; QEMU stopped` and records `"timed_out": true`, but it does not fail. It exits non-zero only when a stage of the run itself fails (see "Failure checkpoints"). `result.qemu_exit` does not separate success from failure either: the kernel halts through `isa-debug-exit` both after a fault and after a `TOS_TEST_HC` program finishes, and the default run ends by a reset that `-no-reboot` turns into an exit. `--help` prints the usage and exits with status 1.

## Locations

| What | Where | Notes |
|---|---|---|
| Run record | `target/runs/<id>/` of the checkout, `<id>` = `YYYYMMDD-HHMMSS-<pid>-<n>` | Created by `new_run_dir`, `tools/scripts/run_kernel.py:198` |
| Manifest | `target/runs/<id>/run.json` | Written before the build, again before launch, and at the end, success or failure |
| Serial log | `target/runs/<id>/serial.log` | The text every acceptance script reads |
| Uncommitted changes at run time | `target/runs/<id>/source.diff` (`git diff HEAD --binary`) | Tracked files only. Untracked files appear only by name in `run.json` `source.status`; their contents are not recorded (step 8) |
| Boot files of the run | `target/runs/<id>/esp/EFI/BOOT/BOOTX64.EFI`, `esp/TempleOS.IMG`, `esp/Test.HC`, `ovmf-vars.fd` | Private copies; a later build cannot replace them |
| Linker map | `target/runs/<id>/kernel.map` | Names the Rust function a fault dump's `rip` lies in |
| Shared build output | `target/x86_64-unknown-uefi/debug/kernel.efi`, `target/kernel.map` | Shared by every run of the checkout |
| Shared image cache | `target/esp/TempleOS.IMG` | Reused by every run of the checkout until `TOS_IMAGE=new` (step 6) |
| Suite output | `target/suite/` (logs, `result.md`, `shots/chunk<k>/`) | Shared: one suite per checkout at a time |
| Differential bundle | `target/TestDiff-<pid>.HC` | Removed after the run |
| Reference machine | `vm/ref-base.img`, per-run copies `vm/run-<pid>.{img,iso,con}`; `make-base` reads `TempleOS_v5-03.ISO` | All relative to the checkout that runs `tos_ref.py`; no override exists |
| Evidence of an iteration | `target/evidence/<iteration>/` of the task worktree | Ignored by Git, so no revert touches it; copy it somewhere durable before the worktree is removed |

The process line on standard error names the run directory: `run recorded in target/runs/<id>` on success, `run failed at <stage>; recorded in target/runs/<id>` on failure.

## Preconditions

1. Work in a task worktree, never in the main checkout. Record its root once and use it for every Git command:

   ```sh
   ROOT=$(git rev-parse --show-toplevel)       # in the task worktree
   git -C "$ROOT" rev-parse --abbrev-ref HEAD  # must be the task branch
   ```

   Every Git command below runs as `git -C "$ROOT" --literal-pathspecs ...`. Without `--literal-pathspecs`, a path is a pattern even after `--`: `docs/[a].md` also matches `docs/a.md`.
2. `cargo` is on `PATH` (the Bash tool's project hook adds `%USERPROFILE%/.cargo/bin`; other shells may not).
3. QEMU is in `C:/Program Files/qemu`. `run_kernel.py` takes OVMF from its `share/` directory.
4. A task worktree has no `TempleOS_v5-03.ISO`, `extracted/` or `vm/`; all three are ignored by `.gitignore`. Provision them task-locally, reading the main checkout's copies and never writing them:
   - The ISO: `cp C:/Projects/TempleOS/TempleOS_v5-03.ISO "$ROOT/"`, then `sha256sum` of both must match.
   - The tree: `py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS`, run in `$ROOT` on the local ISO.
   - The reference base, only when step 7 needs it: either `py -I tools/scripts/tos_ref.py make-base` in `$ROOT` (about 4 minutes; it writes only `$ROOT/vm/` and reads the local ISO), or a copy of `C:/Projects/TempleOS/vm/ref-base.img` to `$ROOT/vm/ref-base.img` while no `make-base` runs in the main checkout, with matching `sha256sum` of both. A reference run copies the base per run and never writes it.
   - Setting `TOS_TREE=C:/Projects/TempleOS/extracted/TempleOS` instead of extracting serves only `run_kernel.py` and `test_kernel_suite.py`, not `cargo test`.
5. Required fixtures for the Rust tests. A test whose fixture is missing returns early and passes; ordinary `cargo test` captures its `skipped:` message, and the `uasm` test prints nothing at all. So check the files before step 5, not the test output:

   | File | Without it, these tests pass without testing |
   |---|---|
   | `extracted/TempleOS/` | `holyc` `corpus`, `diff`; `klib` `dsk` `reads_the_whole_tree`; `hcbindgen` `reference` |
   | `extracted/TempleOS/Compiler/OpCodes.DD` | `holyc` `asm`, `uasm` |
   | `extracted/TempleOS/` and `TempleOS_v5-03.ISO` | `klib` `dsk` `original_iso` |

   ```sh
   test -f "$ROOT/extracted/TempleOS/Compiler/OpCodes.DD" && test -f "$ROOT/TempleOS_v5-03.ISO" && echo fixtures ok
   ```

   If a fixture stays absent, record each test it disables as "not covered" in the evidence. `holyc` `diff` also runs only on a Windows x86-64 host (`holyc/tests/diff.rs:5`).
6. Only one session uses a task worktree's `target/`. That makes the image cache, the build directory and `target/suite/` the task's own. Different `KERNEL_FAULT`/`KERNEL_TRACE` settings rebuild the shared `target/x86_64-unknown-uefi`.

## Steps

### 1. Branch

```sh
git fetch origin
git switch -c <branch> origin/main
git -C "$ROOT" status --porcelain=v1 --untracked-files=all   # must print nothing
git -C "$ROOT" rev-parse HEAD                                # record as BASE
```

Checkpoint: if `git status` prints anything, stop. The recipe cannot tell its own edits from someone else's.

### 2. Change, and record ownership

Edit only the files the task owns. Do not stage anything until step 9. A file the recipe creates must not be ignored by Git (it must appear in `git ls-files --others --exclude-standard`). Older checkouts share a `.git/info/exclude` that still lists `/docs/`, so a new file under `docs/` shows as ignored there: check `git check-ignore -v -- <path>`, and keep such a file in the ownership list by name; `git add -f -- <path>` stages it at step 9. After the last edit, record the ownership list, one entry per path the recipe created or changed:

```sh
git -C "$ROOT" --literal-pathspecs status --porcelain=v1 --untracked-files=all   # every entry an owned path
git -C "$ROOT" hash-object -- <path>                                # worktree content
git -C "$ROOT" --literal-pathspecs ls-files --stage -- <path>       # index entry; empty for a new file
git -C "$ROOT" --literal-pathspecs ls-files --others --exclude-standard -- <path>   # names a new file
```

An entry holds the path, whether the recipe created it, the worktree hash and the index entry. Each path is recorded in Git's form only: relative to `$ROOT`, separated by `/`, exactly as `git status --porcelain` and `git ls-files` print it, never with a backslash, a drive letter or a leading `/`. Every owned path must pass the path check of step 9.3 when it is recorded: a regular file with no link or reparse point between `$ROOT` and it. For a changed tracked file the index entry must still equal `BASE`'s (`git -C "$ROOT" --literal-pathspecs ls-tree BASE -- <path>` gives the same blob). A path in `git status` that is not in the list means another writer is in the worktree. Stop and report it; do not include or revert it.

### 3. Inspect the diff

```sh
git -C "$ROOT" diff --stat BASE
git -C "$ROOT" diff BASE
git -C "$ROOT" diff --check BASE                         # whitespace errors
```

`git diff` shows tracked files only. A created file is read directly, or as the patch of step 8. The diff must contain only owned paths. LF line endings are required (`.gitattributes`).

### 4. Build and lint

Start with [focused checks](Commands.md#focused-checks) for the files under edit. Use the selected final commands once the inputs are stable. The commands below are examples for Rust changes. A disposable boot already builds its kernel.

```sh
cargo fmt
cargo clippy --all-targets
cargo build -p kernel --target x86_64-unknown-uefi
cargo clippy -p kernel --target x86_64-unknown-uefi
```

`run_kernel.py` builds the kernel itself with `cargo build -p kernel --target x86_64-unknown-uefi --features dev-guest-events` (debug profile, `tools/scripts/run_kernel.py:331`; `TOS_DEBUGKEY_TRACE=1` adds `dev-debugkey-trace`) and records that command and the `KERNEL_FAULT`, `KERNEL_TRACE`, `KERNEL_NVME` and `TOS_DEBUGKEY_TRACE` values in `run.json` `build`. Use `CARGO_BUILD_JOBS=4` where the host's cargo slots are shared.

### 5. Host tests

Check the fixtures of precondition 5 first.

| Change touches | Command |
|---|---|
| Any Rust crate | `cargo test` |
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

Typed keys wait for readiness: the first key waits for `ready` (by default two terminal prompts) and for the kernel's `Adam serves` line, which ends `StartOS.HC` and its focus changes (#184), and after byte 0x14 (`<CTRL-ALT-T>`) the remaining keys wait until the terminal it opened prompts: the task named by the `ctrlaltt.task` event after the key must also appear in a `prompt.task` event (I47, #184). When that prompt does not come before QEMU ends or the deadline, or when the deadline passes before a later key, the run fails at stage `keys` and `run()` raises. `result.keys_typed` stays `false` only when the first readiness never came, which leaves the run otherwise normal.

The RAM disk image comes from the cache `target/esp/TempleOS.IMG` whenever the cache exists (`image_into`, `tools/scripts/run_kernel.py:132`). The image holds its build time, so two builds of the same inputs never have the same `image.sha256`: compare image contents, or replay the recorded image, never the hashes of two builds. The cache does not notice a change to `patches/` or to `TOS_TREE`; a run after such a change would boot the old files. When the change touches either, set `TOS_IMAGE=new` for every boot and acceptance command of the iteration, so each run builds its image from the current inputs (the variable is inherited by `test_kernel.py`, `test_kernel_diff.py` and `test_kernel_ref.py`). Each such run's `run.json` must show `image.source` `"built"` with the expected `tree` and `overlay`; a run that shows `"cache"` is not evidence for the change. The rebuild also replaces the cache, which is safe only because the task worktree's `target/` belongs to this session alone (precondition 6). `test_kernel_suite.py` builds its own image from the tree and `patches/` each time and is not affected.

### 7. Acceptance

Compatibility behaviour (the original desktop, HolyC, kernel structures) is accepted against the original, never against a hand-written expectation:

```sh
py -I tools/scripts/test_kernel.py                 # allow 10 minutes for 15 boots
py -I tools/scripts/test_kernel_diff.py [Name ...] # about 60 seconds; one WHPX boot
py -I tools/scripts/test_kernel_ref.py             # about 110 seconds under TCG, 75 under WHPX; needs vm/ref-base.img
py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds] [shots-dir]
py -I tools/scripts/diff_ref.py [Name ...|--all]   # new .txt reference outputs
py -I tools/scripts/test_kernel_suite.py [chunk ...]   # up to about two hours
```

`test_kernel_suite.py` is diagnostic, not a pass/fail gate. It exits 0 whatever happened, and its closing line `<n> ran, <k> skipped of <m> tests; <j> did not run to their end` treats a test as "ran" when the next one started. Each chunk line has the same counts, skipped rows are always listed, and a warning is printed when the cores a chunk logged differ from its `-smp`. Each test's outcome in `target/suite/result.md` is one of `ran`, `skipped on one core` (the six tests that need two cores, when `mp_cnt` is 1), `skipped: #177` (BattleLines, whose body the runners drop), `fault`, `panic`, `stalled` or `not reached`, with the throws and unbound functions logged during it. Acceptance with the suite means comparing every row of `result.md` with the task's stated expectation: a row that is `fault`, `panic`, `stalled` or `not reached`, or a new throw or unbound name, fails the iteration unless the task lists it as known and the same row shows it on clean `main`. Record that assessment, with `result.md`, in the evidence.

Modern-profile behaviour has no original to compare with. It is accepted against the explicit specification of its AD task, written down before the boot, and a check of that specification. A guest `test <name> pass` event (AD2) means only that the program ran without a compilation error or an uncaught throw; it is necessary, never sufficient. The check below needs both that event, from clean event evidence, and the specified output line; it exits 1 otherwise:

```sh
py -I -c 'import json, sys
d, name, line = sys.argv[1:4]
with open(d + "/run.json") as f:
    ev = json.load(f)["guest_events"]
with open(d + "/serial.log", "rb") as f:
    log = f.read().decode("latin-1").splitlines()
clean = ev["error"] is None and ev["limit"] is None and ev["counters"]["malformed_lines"] == 0
event = clean and {"version": 1, "kind": "test", "name": name, "outcome": "pass"} in ev["events"]
output = line in log
print(f"test event pass: {event}; output line: {output}")
sys.exit(0 if event and output else 1)' target/runs/<id> <program name> "<specified output line>"
```

The program name is `Test` for a `TOS_TEST_HC` file that does not start with byte 1, or the name after byte 1 in a bundle. A specification that needs more than one line, an order or a screen gets a task-owned check in the style of `check` in `test_kernel.py`. Do not invent reference-machine expectations for features the original lacks.

A gate that fails is rerun on clean `main` (a separate worktree) and under `TOS_QEMU_ARGS="-accel whpx"` before the change is blamed. TCG runs (`test_kernel_diff.py` without WHPX, the `-cpu max` and `-m 256` set-ups of `test_kernel.py`) were seen failing on `main` on 2026-12-07. Never loosen a timing bound to make a gate pass.

### 8. Evidence

Retention removes the oldest finished runs beyond `TOS_RUNS_KEEP` (default 20) after every run. `test_kernel.py` alone makes 15 runs, so a session's first runs can be pruned before the evidence is collected. Either set `TOS_RUNS_KEEP` high enough for the session (for example `TOS_RUNS_KEEP=100`), or copy each needed `target/runs/<id>/` into `target/evidence/<iteration>/` right after its run.

Neither `git diff` nor a run's `source.diff` holds the contents of a file the recipe created. Archive each created file as a patch before any revert, so the evidence keeps the whole change:

```sh
git -C "$ROOT" diff --no-index --binary -- /dev/null <path> >> "$ROOT/target/evidence/<iteration>/untracked.patch"
```

The command exits with status 1 because the file differs from `/dev/null`; that is its normal result. `git apply` of the patch recreates the files.

The evidence bundle of one iteration is:

| Item | From |
|---|---|
| Base and head revisions | `git rev-parse BASE HEAD` |
| The change | `git diff --binary BASE` (tracked files, committed or not) and `untracked.patch` (created files) |
| The ownership list | Step 2 |
| Coverage left out | Each test of precondition 5 whose fixture was absent |
| Each run's identity | `run.json`: `id`, `source.head`, `source.dirty`, `source.diff_sha256`, `build.kernel_sha256`, `build.env`, `image.sha256`, `image.source`, `firmware.code_sha256`, `firmware.vars_sha256`, `qemu.args`, `keys`, `timeout` |
| Each run's outcome | `run.json` `result`, and `serial.log` (its hash is `result.serial_sha256`) |
| Acceptance | The exact command, its exit status and its last line (`kernel boot ok`, `FAILED [...]: ...`); for the suite, `result.md` and its assessment |
| Screens | The `screenshot.ppm` path, or the `shots` directory |

A recorded run is reproduced with:

```sh
py -I tools/scripts/run_kernel.py --replay target/runs/<id>
```

Replay uses the recorded kernel, image, `Test.HC`, firmware, QEMU arguments, timeout and keys; it does not build. It refuses with `replay: <path> does not match the recording of <id>` when any of them has changed hash. A replay records its own new run directory with `replay_of` naming the original. Replay reproduces the boot, not the source: a created file is reproduced only from `untracked.patch`.

### 9. Keep or revert

Keep: stage owned paths only, by name, and commit.

```sh
git -C "$ROOT" --literal-pathspecs add -- <owned path> ...   # -f only for an owned docs/ file of the note in step 2
git -C "$ROOT" diff --cached --name-only                 # must equal the ownership list
git -C "$ROOT" commit
```

Revert, before commit, in this order. It touches only owned paths, and only those still in the state the recipe left them in.

1. `git -C "$ROOT" rev-parse --show-toplevel` must still print `$ROOT`, on the task branch.
2. Archive created files (step 8) if not done yet.
3. For each owned path, check the path itself before any hash, because `git hash-object` follows a link and would hash the link's target. Run the path check below from `$ROOT` with the path as written in the ownership list. It first refuses a path that is not in Git's form: one holding a backslash (`chr(92)`) or a `:`, or starting with `/`. On Windows either would let `os.lstat` follow a parent junction inside one component, or let `os.path.join` drop `$ROOT`. It then walks every component from `$ROOT` down to the file without following any of them. It fails on an empty, `.` or `..` component, on a symbolic link or Windows reparse point (junctions included) at any level, and on a final component that is not a regular file:

   ```sh
   py -I -c 'import os, stat, sys
   root, rel = sys.argv[1], sys.argv[2]
   if chr(92) in rel or ":" in rel or rel.startswith("/"):
       sys.exit("not a git relative path: " + rel)
   p = root
   for part in rel.split("/"):
       if part in ("", ".", ".."):
           sys.exit("bad path component: " + rel)
       p = os.path.join(p, part)
       s = os.lstat(p)
       if stat.S_ISLNK(s.st_mode) or getattr(s, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
           sys.exit("link or reparse point: " + p)
   if not stat.S_ISREG(s.st_mode):
       sys.exit("not a regular file: " + p)
   print("ok " + p)' "$ROOT" "<path>"
   ```

   Then recompute both `git -C "$ROOT" hash-object -- <path>` and `git -C "$ROOT" --literal-pathspecs ls-files --stage -- <path>`. Both must equal the recorded values. A failed path check, or a change in either value, including an index-only change that leaves the work file as it was, means someone else touched the path: stop, revert nothing, and report it. A file the recipe deliberately made a link is outside this recipe; it cannot be reverted by it.
4. A tracked path the recipe changed: `git -C "$ROOT" --literal-pathspecs restore --source=BASE --staged --worktree -- <path>`.
5. A path the recipe created: confirm `git -C "$ROOT" --literal-pathspecs ls-files --others --exclude-standard -- <path>` names it (for an owned `docs/` file of the note in step 2, `git -C "$ROOT" check-ignore -v -- <path>` names the `/docs/` line of `.git/info/exclude` instead) and its index entry is empty. Then delete the checked pathname itself, `rm -- "$ROOT/<path>"`, right after its path check passes. Never resolve the path first and never delete a resolved target: a link at the path or in a parent directory would point the deletion at a file the recipe does not own.
6. `git -C "$ROOT" status --porcelain=v1 --untracked-files=all` must then list no owned path. Any other path it lists belongs to another writer: report it and leave it.

Never use `git clean`, `git reset --hard`, `git checkout .` or `git stash` for a recipe revert: they act on the whole tree, and the stash stack is shared with other worktrees.

Revert, after commit on the recipe's own branch: `git -C "$ROOT" revert <commit>` for each recipe commit, newest first, with a clean `git status`. The commits are recipe-owned only if `git diff --name-only BASE..HEAD` lists only owned paths. A branch that was never pushed may instead be left unmerged and deleted by the user.

Run records under `target/runs/` and evidence under `target/evidence/` are not source and are not reverted. The image cache is not source either, but after a reverted change to `patches/` or `TOS_TREE` it still holds the reverted files: the next boot of the checkout sets `TOS_IMAGE=new` again, and its `image.source` must be `"built"`.

## Failure checkpoints

`run.json` `result.failed_stage` names where a run stopped. Every failure is recorded before the error is raised, so the run directory always explains itself.

| `failed_stage` or symptom | Meaning | Evidence | Next action |
|---|---|---|---|
| Unexpected path in `git status` | Another writer in the worktree | Step 1 or 2 output | Stop; report it |
| Hash or index entry changed before revert | An owned path was touched by someone else | Step 9.3 values | Stop; revert nothing |
| `not a git relative path: ...` | The path holds a backslash or `:`, or starts with `/`: it is not as Git prints it | Step 2 or 9.3 path check output | Record the path as `git status --porcelain` prints it; revert and delete nothing until it passes |
| `link or reparse point: ...`, `not a regular file: ...` or `bad path component: ...` | An owned path, or a directory above it, is no longer what the recipe left there | Step 9.3 path check output | Stop; revert and delete nothing |
| A required fixture is missing | Tests would pass without testing | Precondition 5 check | Provision it, or record the coverage as absent |
| `record` | Reading the source revision or toolchain failed | `run.json` `result.error` | Check `git` and `cargo` on `PATH` |
| `build` | `cargo build failed with <n>` | Compiler output on standard error; `run.json` `build` | Fix the change; the previous runs' kernels are untouched |
| `inputs` | Copying the kernel or building the image failed, for example `<tree> is missing` | `run.json` `result.error` | Provision the tree (precondition 4) |
| `image.source` is `"cache"` after an image-input change | The run booted the old image | `run.json` `image` | Rerun with `TOS_IMAGE=new` |
| `replay` | A recorded input changed hash, or the run directory is gone | `replay: ... recorded ..., found ...` | Replay a run that still exists and is unchanged |
| `launch` | QEMU did not start | `run.json` `qemu.args` | Check the QEMU path |
| `run` | Interrupted while running (also Ctrl-C); QEMU is killed | `run.json` `result` | Rerun |
| `result` | `QEMU wrote no serial log: it did not start` | `run.json` `qemu.args` | Check the firmware and image paths |
| `"timed_out": true`, exit 0 | The guest neither reset nor exited in time | `serial.log`; `no exit after <n> s; QEMU stopped` | Inspect the log's last lines; see the memory note on hung kernels |
| `"keys_typed": false` with keys given | The first readiness never came | `serial.log`, `guest_events.events` (`ready` count) | Inspect why the terminals did not prompt; do not add fixed waits |
| `keys` | The terminal `<CTRL-ALT-T>` opened never prompted, or QEMU ended or the deadline passed before a key was typed | `run.json` `result.error`, `guest_events.events` (`ctrlaltt.task` and `prompt.task` numbers) | Inspect the new terminal; do not add fixed waits |
| Guest `test <name> pass` but the modern check exits 1 | The program ran without error but did not meet its specification | The check's output line, `serial.log` | Fix the change, or revert it (step 9) |
| Fault dump in `serial.log`, exit 0 | The kernel faulted and halted; `halt` (`kernel/src/cpu.rs:366`) ends QEMU through `isa-debug-exit` (`kernel/src/serial.rs:79`) | `serial.log`, `kernel.map` | Look up the dump's `rip` in the run's `kernel.map` |
| `FAILED [<name>]: ...` | An acceptance step missing or out of order | The log printed above the message, and the run directory of that boot | Rerun on clean `main` and under WHPX before blaming the change |
| Suite row `fault`, `panic`, `stalled` or `not reached` | The suite exited 0 regardless | `target/suite/result.md`, `chunk<k>.log`, shots | Compare with clean `main`; record the assessment (step 7) |
| `vm/ref-base.img is missing; ...` | No reference base in this checkout | Standard error | Provision it task-locally (precondition 4) |
| `pruning target/runs failed: ...` | Retention failed; the run's own outcome stands | Standard error | Remove nothing by hand while runs are active |

## Limits

- The recipe's Git checks assume one session per task worktree (precondition 6). A writer that swaps a path between the path check and `rm` is not detected.
- The file symbolic-link branch of the path check was not exercised: Windows refused to create a file symbolic link without administrator rights (error 1314). Junctions were exercised.
- AD4 (build errors, boot hangs and failed checks with recovery of the last working image) builds on this recipe and is not part of it.
