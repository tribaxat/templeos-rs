# AD4 development-loop recovery

AD4 exercises the [AD3 recipe](AD3-Development-Recipe.md) through successful execution, a real build error, a controlled pre-instruction stall that reaches the boot timeout, failed acceptance and recovery. It uses the existing `run_kernel.py` recorder and replay path. The [acceptance report](evidence/AD4-2026-12-09.md) identifies the saved run bundle and gate results for [#35](https://github.com/AMisljenovic/templeos-rs/issues/35).

## Repeat the checks

The fast host tests boot nothing:

```powershell
py -I tools/scripts/test_dev_recovery.py
py -I tools/scripts/test_run_kernel.py
py -I tools/scripts/test_guest_events.py
```

The real acceptance needs an assigned WHPX VM lane, a cargo slot, the installed QEMU/OVMF and Rust toolchain, and an extracted source tree. From an exclusive task worktree, set `TOS_TREE` to a read-only extracted TempleOS directory. The output directory must not exist:

```powershell
$env:TOS_TREE = '<absolute path to extracted TempleOS>'
$env:CARGO_BUILD_JOBS = '4'
py -I tools/scripts/test_dev_recovery_vm.py target/evidence/ad4-recovery
```

The command runs the existing runner in separate processes, serially under `-accel whpx`, and saves complete copies of every run immediately. It creates its sample and sentinel only inside the new evidence directory. The successful sample prints `ad4 answer 42`; the failed change computes `6*7-1` instead of `6*7`. These are task-specific acceptance expectations, not a compatibility claim about original TempleOS. No production kernel source or image-generation algorithm is changed.

## Failure and recovery oracles

| Case | Actual action | Required evidence |
|---|---|---|
| Successful change | Build and boot the new HolyC sample | Clean AD2 `test Test pass` event, exact output line `ad4 answer 42`, no timeout or runner failure |
| Build error | Run cargo through the runner with invalid `RUSTFLAGS=--ad4-deliberate-invalid-option` | Nonzero runner exit, `failed_stage=build`, original cargo failure, compiler diagnostic naming the invalid option; previous shared kernel and cached image hashes unchanged |
| Boot timeout | Start WHPX QEMU with `-S`, deliberately holding the CPU before its first instruction, and a five-second run timeout | Empty serial log, `timed_out=true`, `qemu_exit=0`, and `no exit after 5 s; QEMU stopped`; the runner's monitor quit/wait path returns |
| Acceptance failure | Change the owned sample to print 41 and boot it | Guest still reports `test Test pass`; the host specification check rejects the wrong output and saves its diagnostic |
| Failed-candidate replay | Replay the unmodified failed record | Reproduces 41 and is rejected by the same check |
| Source recovery | Check candidate bytes, restore only the owned sample to its successful bytes, then build and boot that source afresh | Fresh run has no `replay_of`, reads the restored source, prints 42 and passes acceptance |
| Recorded-input recovery | Replay the saved successful run | Same recorded kernel, image, `Test.HC` and firmware hashes; new `replay_of.id`; the recovered guest meets the original specification |
| Changed-input refusal | Change `Test.HC` in a separate copy of the failed candidate, then request replay | Nonzero exit at `replay`, with the changed path and recorded/found hashes; original good and failed records remain available |

Both the original successful record under `target/runs/<id>` and its archived copy are hashed in full before failures and checked after each subsequent attempt and at the end. The shared `kernel.efi` and cached image are also rehashed at every checkpoint. The unrelated-work sentinel is checked after every attempt and after source restoration. The script restores only its own `Sample.HC`, after verifying it still holds the deliberately failed bytes; it never restores a directory, changes the Git index or deletes other work. A clean committed tree and a new evidence directory are required.

The host suite reuses `test_run_kernel.Fixture`, `put` and `FakeQemu`. It exercises the real runner and differential acceptance comparator with simulated external inputs, including a child that ignores quit and must be killed, and a changed-candidate replay refusal before launch. Fixture cleanup also runs if the baseline in `setUp` fails. The real sequence supplies the VM evidence; the host fixtures supply deterministic shutdown-failure coverage without waiting for a real unresponsive QEMU.

## Retained inputs and diagnostics

The output contains `successful/`, `build-error/`, `boot-timeout/`, `acceptance-failure/`, `failed-replay/`, `restored-source/`, `recovered/`, `mutated-candidate/` and `refused/`, each with the applicable original `run.json`, `source.diff`, boot files, map and serial log. Build and replay failures occur before all boot files exist; their manifests and stderr explain that stage.

The repository contains [good and bad Test.HC inputs and their SHA-256 inventory](evidence/ad4-replay/inventory.json). They are the exact bundled bytes copied into the recorded ESPs. Set `TOS_TEST_HC` to either file and use the existing runner to rebuild and boot it; apply this script's `--check` to the resulting run. Good must pass and bad must fail. The complete binary boot images remain in the off-repository archive. Published JSON paths are repo-relative or redacted; private raw records retain the original host paths needed for local replay.

`summary.json` records the source head, exact commands and controlled environment, exit statuses, elapsed times, run IDs, results and preservation hashes. The successful and failed HolyC files are saved separately. Each runner process has its own `.stdout` and `.stderr`, so cargo diagnostics survive independently of `run.json`. `acceptance.txt` explains the deliberately rejected output. `firmware/` holds copies of the exact code and variable template used.

Keep the complete directory, not only the summary. Before deleting the worktree, copy it to durable storage. The acceptance report names that location and the archive hash. Replay remains the existing command:

```powershell
py -I tools/scripts/run_kernel.py --replay <saved successful directory>
```

Replay validates all boot-file and firmware hashes and creates another private run directory. Firmware paths in the original manifest still identify their installed location. On another machine, provision identical firmware there or relocate the manifest's `firmware.code` and `firmware.vars_template` paths to the archived copies while leaving the recorded hashes unchanged; retain the original manifest alongside the relocated copy. Replay does not itself check acceptance: apply the same event/output/no-timeout oracle to the new run.

## Boundaries

- The real build error is a compiler-option failure, not a Rust source diagnostic. Its original compiler output and runner stage are retained. The successful/failed/recovered source change is the HolyC sample.
- `-S` is a controlled pre-instruction boot stall, not a claim to reproduce an arbitrary kernel deadlock. The runner's unchanged five-second test deadline and 30-second shutdown wait bound that experiment.
- A guest `test pass` only says compilation/execution completed. The host output specification decides acceptance. A runner timeout may exit zero and must be rejected through `result.timed_out`.
- Last-good protection comes from per-run copies and immediate archival. `TOS_RUNS_KEEP=100` covers this bounded sequence; the runner has no permanent last-good pin. Ordinary retention can prune records still left only under `target/runs`.
- Recovery restores the owned sample and replays a saved boot. It is not a transactional rollback of the whole repository, shared build cache, host system or guest persistent storage. AD3's ownership/index/path checks still apply to general Git reverts.
- The reference tree and main checkout remain read-only. No new dependency, system setting, physical disk access or runtime architecture decision is introduced.
