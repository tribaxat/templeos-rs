# AD4 host recovery fixtures

This is the independent host-only slice of [issue #35](https://github.com/AMisljenovic/templeos-rs/issues/35), following AD4 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) and the merged [AD3 development recipe](AD3-Development-Recipe.md). It does not complete AD4. Integrated AD3 acceptance (#34), merged guest emission/acceptance (#33), and a saved real-VM successful change followed by a failed change and recovery remain pending.

## Source boundary

The plan and recipe were read from current `origin/main` at `14d1ea5018385c1c1397cd5c5d45005ce154b624`. The desktop plan was originally published at `40e5748`. This slice uses merged AD1 run recording/replay/retention (PR #69), the merged AD2 host decoder, and the AD3 preparation recipe (PR #83). It uses no interface or unpublished change from guest-emission PR #95.

The production paths under test are:

- `tools/scripts/run_kernel.py`: `run`, `source`, `image_into` with an existing cache, run-file copying, manifest writing, bounded shutdown, `replay_inputs` and normal retention.
- `tools/scripts/test_kernel_diff.py`: `main`, including differential bundle creation/removal, actual output comparison, diagnostics and `SystemExit` on mismatch.
- `tools/scripts/test_run_kernel.py`: the existing `Fixture`, `put` and `FakeQemu` are reused. Its `SerialEvidence` fixture supplies the precedent for a zero-second simulated timeout.

Only `tools/scripts/test_dev_recovery.py` and this document are owned by this slice. Shared command catalogs and plan checkboxes are left to the coordinator's integrated update; AD4 remains unchecked.

## Run the host proof

From this worktree in PowerShell:

```powershell
py -I tools/scripts/test_dev_recovery.py
$env:TOS_TREE = 'C:/Projects/TempleOS/extracted/TempleOS'
py -I tools/scripts/test_run_kernel.py
py -I tools/scripts/test_guest_events.py
py -I tools/scripts/test_redsea.py
py -I -m py_compile tools/scripts/test_dev_recovery.py
git diff --check
```

The focused command executes four tests, with no skips. Every test first runs the production differential acceptance script successfully and gets an actual runner-created baseline record. The baseline kernel, image, firmware and HolyC bytes are dummy host fixtures. Source Git command output, build subprocesses and the QEMU child are simulated; the fixture's toolchain query is disabled. No cargo executable, QEMU executable, reference VM or network service is started by the focused command. `TOS_TREE` is only needed for the existing runner suite's read-only tree test, not for recovery fixtures.

Each case uses `Fixture`'s temporary root. The normal build path copies dummy shared kernel output and the dummy cached image into the run, and the real differential script compares the simulated serial output against a temporary expected-output file. The acceptance oracle is the existing comparator, not a second implementation. Successful fixture output is `42`; failed fixture output is `41`. Neither value is a claim about real guest execution or reference-machine behavior.

The process fixture raises if the runner tries to sleep. A boot-hang fixture uses `timeout=0` to reach the existing shutdown branch immediately. The stubborn child raises `TimeoutExpired` on its first `wait(30)` and completes after `kill` on the second `wait(30)`. This proves finite control flow and cleanup calls without wall-clock waits or changes to production timing bounds.

Host validation on 2026-12-08: the focused command passed all 4 cases; `test_run_kernel.py` passed 26 with the read-only `TOS_TREE` above; `test_guest_events.py` passed 23; `test_redsea.py` passed 3 and skipped `test_wrapper_matches_original` because this worktree has no original ISO. The runner suite emitted an existing `ResourceWarning` for an unclosed read of `Misc/OSTestSuite.HC` in `tos_suite.py:22`; that shared-file warning is deferred. Python compilation, LF verification and `git diff --check` passed. Self-review and simplification were performed; independent Opus review remains a coordinator gate. Rust formatting/lints, kernel gates and security review were not run for these Python-test/document-only changes; no parser, firmware or production code changed.

## Cases and evidence oracles

| Case after successful recorded baseline | Actionable evidence asserted | Recovery and preservation asserted |
|---|---|---|
| Simulated build exits 101 | `result.failed_stage = "build"`; `result.error = "SystemExit: cargo build failed with 101"`; recorded build command; dirty source and `source.diff`; compiler diagnostic naming `owned.HC:1`; stderr names the failed stage and run directory | No child launched; shared previous kernel and cache unchanged; baseline replay succeeds with build subprocess forbidden |
| Simulated boot hangs | `result.timed_out = true`; partial serial bytes and hash; stderr `no exit after 0 s; QEMU stopped` | Monitor receives `quit`; one `wait(30)`; child has exited; baseline replay succeeds |
| Simulated child ignores quit | `result.failed_stage = "run"`; original `TimeoutExpired` with 30-second bound; failed-stage/run-directory stderr; partial serial retained | Monitor receives `quit`; `kill` followed by a second `wait(30)`; no live child; baseline replay succeeds |
| Simulated differential acceptance fails | Actual comparator prints `FAIL Recovery: got '41', want '42'` and raises `SystemExit("1 of 1 programs differ")`; runner result still records exit 0 without timeout | Bad candidate has a distinct recorded kernel hash; its own replay inputs remain usable; baseline replay restores the earlier input bytes without replacing the bad shared build output |

Every case snapshots every file of the successful baseline, including `run.json`, and checks byte identity before and after recovery. It checks the cached image and an unrelated binary sentinel, and verifies failed-run files remain unchanged after replay. Baseline replay must create a new record naming the original through `replay_of.id`, preserve the recorded `build`, `image`, `test` and `firmware` provenance, and copy the original kernel, image, `Test.HC` and map bytes. Its fresh variable store must equal the firmware template. Differential temporary bundles must be removed. All simulated children must have exited.

## Evidence schema and retention

The fixtures exercise the existing schema; no AD4 manifest or acceptance field is introduced:

| Evidence | Existing location and interpretation |
|---|---|
| Inputs/provenance | `target/runs/<id>/run.json`: `source`, `toolchain`, `build.command`, `build.env`, `build.kernel_sha256`, `image.source`, `image.sha256`, `test.sha256`, `firmware`, `qemu`, `timeout`, `keys`, `ready` |
| Successful runner completion or timeout | `result.qemu_exit`, `result.timed_out`, `result.serial_bytes`, `result.serial_sha256`, `result.ended`, `result.seconds` |
| Runner-stage error | `result.failed_stage`, `result.error`, `result.ended`, `result.seconds` |
| Original inputs | `esp/EFI/BOOT/BOOTX64.EFI`, `esp/TempleOS.IMG`, `esp/Test.HC`, `kernel.map`, `source.diff`; firmware paths/hashes in the manifest |
| Serial evidence | `serial.log`; the merged runner also records `guest_events`, which this slice neither interprets nor uses as acceptance |
| Replay link | New run's `replay_of.id`, `replay_of.source` and `replay_of.toolchain` |
| Acceptance and compiler diagnostics | Script output, exception/exit status and runner stderr; these must be captured separately for a durable real evidence bundle |

The runner does not mark a last-good record or pin one against pruning. These bounded sequences set `TOS_RUNS_KEEP=100` and prove preservation within that budget. They do not promise indefinite retention. Build/compiler output is not saved in `run.json`; capture stderr. Acceptance runs after the runner writes its result, so an acceptance failure does not set `failed_stage` or change `qemu_exit`. Timeout likewise returns serial text normally, with `timed_out=true`. Treating either as acceptance would contradict the merged recipe.

The tests retain and inspect records throughout each sequence, then remove their temporary roots on teardown. The committed, repeatable artifact is the fixture and its assertions, not a saved VM run. The baseline and candidate source diffs are simulated, not actual Git edits/reverts. The sentinel proves these runner paths leave unrelated bytes alone; it does not prove the recipe's complete Git keep/revert procedure. Replay uses external firmware paths and checks their hashes; preserving a directory alone is insufficient if that firmware later changes.

## Next real-VM checkpoint

Stop here while #14 owns the VM lease. No VM, kernel build, kernel gate, reference comparison, extracted-source mutation or system/toolchain installation is part of this slice.

After #33's required contracts merge, #34's integrated recipe is available, and the coordinator grants the VM lease, resume this same worktree with the coordinator's shared-file reservation if integration needs one:

1. Follow AD3's preconditions and record a clean base, owned paths and their hashes/index entries. Set a sufficient `TOS_RUNS_KEEP` or archive each run immediately under `target/evidence/<iteration>/`.
2. Make and retain a successful task-owned change through the exact relevant AD3 build/host/VM acceptance commands. Capture command lines, exit codes, stdout/stderr, source diff including created-file contents, run directories, manifest/input hashes, logs, maps, screens and acceptance verdicts.
3. Introduce a deliberate owned build error, then a nonbooting candidate and an acceptance mismatch in disposable inputs. Capture each actual failure and bounded cleanup using the merged contracts. Do not infer acceptance from runner exit status. Reproduce unexpected VM failures on clean main and WHPX under the recipe without weakening timing bounds.
4. Keep the successful record and failed candidate evidence; restore only owned source paths through AD3's hash/index/path checks. Replay the successful record with `py -I tools/scripts/run_kernel.py --replay <recorded-run-directory>`, verify its input hashes, and run the required acceptance check against its output. Replay alone does not perform that check.
5. Prove unrelated work remains unchanged, copy the complete successful/failed/recovered bundle to durable storage before worktree removal, and publish its exact location and head SHA in #35. Only the coordinator can assess full AD4 completion and merge/closure.

No existing production bug was exposed by these host fixtures. Any future failure that requires changing a reserved shared file must be reported with its reproduction and smallest proposed patch before expanding this slice.
