# P6 multicore acceptance

This is the inventory and oracle contract for [#21](https://github.com/AMisljenovic/templeos-rs/issues/21). Multicore acceptance runs, measured values and screen comparisons remain pending.

## Current state

Gate: #19 is merged with VM validation pending; [#20](https://github.com/AMisljenovic/templeos-rs/issues/20) is open.

The [AP startup contract](P6-AP-Startup.md), [I40](RustPort-Plan.md#10-decisions) and [decision 14](../CLAUDE.md#decisions-already-made) distinguish checked-in hardware from usable HolyC CPUs. APs stay parked; `mp_cnt` stays 1 and `RLf_MP` is clear. Every `mp_cnt>1` guard therefore skips even at `-smp 2/4` until #20 supplies Seth/idle tasks, jobs and interrupts. The checked-in count appears only in serial `MP: running=N` and `hwmp.*` evidence. MADT enumeration alone proves neither check-in nor scheduling.

[test_kernel_ref.py](../tools/scripts/test_kernel_ref.py) requires the same `-smp` on original and port. Its current `mp.count=1` exception permits the parked boundary, while `hwmp.*` must still match. #20 must reconcile that exception when publishing usable cores. A successful startup comparison alone cannot pass multicore acceptance.

Original citations refer to the read-only tree `C:/Projects/TempleOS/extracted/TempleOS`, with LF-delimited line numbers including control bytes. The source manifest below pins those files. Phase 6 completion follows the [Implementation Plan](Implementation-Plan.md) and [jobs design](P6-Jobs-Design.md).

## Verified candidate inventory

All eight files in `Demo/MultiCore` have suite entries. The six `mp_cnt>1` guards are IDs 29–33 and 162: five demos and `CPURep(TRUE)`. Their union is nine candidates. Reuse [#13's 171-entry inventory](G8-Baseline-Preparation.md) and [suite baseline](OSTestSuite-Reference.md). `RadixDort` (ID 25, `Demo/RadixSort`) is a different program.

Each fixture needs original/port records at 1/2/4 CPUs: 54 individual records or 27 paired comparisons. Six one-CPU pairs should be guarded skips, leaving 21 potentially exercised pairs. Missing Bible input or an unwritable drive is a coverage gap. All these multicore acceptance records remain unrun. The regression entries below are additional coverage, outside this nine-candidate arithmetic.

| Fixture ID | Suite ID; chunk; suite source | Original source | Exact suite input and guards | CPU use at 2/4 configured CPUs |
|---|---|---|---|---|
| P6A-ADD | 26; 0; `Misc/OSTestSuite.HC:748-756`, `:1555` | `Demo/MultiCore/MPAdd.HC:1-85` | `DoMPAdd` loads `::/Demo/MultiCore/MPAdd` in a user task, waits 750 ms, sends Space, waits 750 ms, sends Space, then closes with `DeathWait`. No CPU guard. | Compares one worker with `mp_cnt` workers for each of five N values. Also runs on one CPU. |
| P6A-PRIMES | 27; 1; `Misc/OSTestSuite.HC:1556` | `Demo/MultiCore/Primes.HC:1-75` | `TSFile("::/Demo/MultiCore/Primes")`; no input, no CPU guard. Calls `Primes(100,1)`, `(100,mp_cnt)`, `(1000000,1)`, `(1000000,mp_cnt)`. | One-worker and all-worker sieve; also runs on one CPU. |
| P6A-PALINDROME | 28; 1; `Misc/OSTestSuite.HC:1557-1558` | `Demo/MultiCore/Palindrome.HC:1-96` | `TSFile("::/Demo/MultiCore/Palindrome")` only if `FileFind(BIBLE_FILENAME)`. Calls `Palindrome(BIBLE_FILENAME)`; the macro is `::/Misc/Bible.TXT.Z` (`Adam/DolDoc/MakeDoc.HC:35`). No CPU guard. Pin file bytes and decompressed input before comparison. | Queues one job per running CPU; also runs on one CPU when the file exists. |
| P6A-RADIX | 29; 1; `Misc/OSTestSuite.HC:1559` | `Demo/MultiCore/MPRadix.HC:1-133` | `TSFile("::/Demo/MultiCore/MPRadix")` only if `mp_cnt>1`; no key. Generates 1,000,000 `RandI32` values. | `my_mp_cnt=1<<Bsr(mp_cnt)`, therefore 2/4 for these scenarios. One CPU: suite skip, not direct invocation. |
| P6A-LOAD | 30; 1; `Misc/OSTestSuite.HC:1560-1561` | `Demo/MultiCore/LoadTest.HC:1-48` | `TSFileChar("::/Demo/MultiCore/LoadTest")` only if `mp_cnt>1 && DrvIsWritable(':')`; waits 750 ms then sends Space. | All three spawned workers target core 1, including in the four-CPU scenario. One CPU: suite skip. |
| P6A-PRINT | 31; 1; `Misc/OSTestSuite.HC:1562` | `Demo/MultiCore/MPPrint.HC:1-17` | `TSFile("::/Demo/MultiCore/MPPrint")` only if `mp_cnt>1`; no key; demo sleeps 500 ms. | Queues 500 jobs round-robin over `mp_cnt`, two CPU tokens per job. One CPU: suite skip. |
| P6A-LOCK | 32; 1; `Misc/OSTestSuite.HC:1563` | `Demo/MultiCore/Lock.HC:10-52` | `TSFile("::/Demo/MultiCore/Lock")` only if `mp_cnt>1`; no key. Runs unlocked then locked increments, `CNT=0x1000000`. | Exactly cores 0 and 1, even with four CPUs. One CPU: suite skip. |
| P6A-INT | 33; 1; `Misc/OSTestSuite.HC:1564` | `Demo/MultiCore/Interrupts.HC:1-23` | `TSFile("::/Demo/MultiCore/Interrupts")` only if `mp_cnt>1`; no key. Installs `I_USER`/`I_USER+1`, sends on to core 1, sleeps 1000 ms, sends off. | Core 1 only; four CPUs do not broaden target coverage. One CPU: suite skip. |
| P6A-CPUREP | 162; 5; `Misc/OSTestSuite.HC:1688-1698` | `Adam/CPURep.HC:1-72` | In the shared `Prof`…`TaskRep` task, only if `mp_cnt>1`: `XTalkWait(task,"CPURep(TRUE);Sleep(750);")`. No key at this entry. Preserve the shared-task tail. | Spawns one sampler per CPU; samples across `Sleep(2000)` and waits for all completion bits. One CPU: suite skip. |

`TSFile` creates `User("#include ...;Sleep(750);")` and closes it with `DeathWait`; `TSFileChar` creates `User`, sends the include with `XTalkWait`, sleeps, sends the default `CH_SPACE` and closes (`Misc/OSTestSuite.HC:21-38`). These are guest action delays, not host watchdog bounds. An include/prompt/next-suite marker or a forced window close does not prove a worker completed. For LoadTest in particular, capture its cooperative shutdown acknowledgements before code can be unloaded (:41-45).

## MP-dependent, unguarded regression entries

These entries must also complete without faults, unexpected diagnostics or stalls at 2/4 usable CPUs. Preserve their existing suite inputs and compare screens with the original; rates, random graphics and profiler addresses are not equality oracles.

| Entry | Suite ID; chunk | Original dependency |
|---|---|---|
| PredatorPrey | 79; 3 | `Demo/Graphics/PredatorPrey.HC:68-70` queues trajectory jobs per CPU; suite wrapper `Misc/OSTestSuite.HC:692` and entry `:1610`. |
| PoleZeros | 80; 3 | `Demo/Graphics/PoleZeros.HC:50-76` partitions drawing, queues and joins jobs per CPU; suite wrapper `Misc/OSTestSuite.HC:1016` and entry `:1611`. |
| Magicpairs | 113; 4 | `Demo/MagicPairs.HC:343-367` partitions ranges and queues/joins jobs across `mp_cnt`; `Misc/OSTestSuite.HC:1644`. |
| Prof | 154; 5 | `Adam/Opt/Utils/Profiler.HC:27-48` validates a selected CPU against `mp_cnt` and installs its profiler hook; suite default is CPU 0 (`Misc/OSTestSuite.HC:1689`). |
| MemRep | 158; 5 | `Adam/Opt/Utils/MemRep.HC:143`, `:219` walk per-core state up to `mp_cnt`; `Misc/OSTestSuite.HC:1693`. |
| ProfRep | 160; 5 | `Adam/Opt/Utils/Profiler.HC:57-100` reads samples and updates the selected CPU's hook; `Misc/OSTestSuite.HC:1695`. |
| TaskRep | 170; 5 | `Adam/TaskRep.HC:24` loops to `mp_cnt`; `Misc/OSTestSuite.HC:1716`. |

Keep Prof through TaskRep together in the shared task. Prof/ProfRep use a selected CPU rather than an all-core loop; MemRep and TaskRep walk the advertised cores. Validate AP heap-report pointers before exposing them, as required by the startup contract.

Shared multicore paths also affect desktop regressions: `Adam/WinMgr.HC:201-206`, `Adam/Gr/GrScrn.HC:76`, `Adam/ASnd.HC:117`, `:312`, `Adam/Gr/SpriteMesh.HC:752-756`, and `Adam/AMathODE.HC:74`, `:349-375`. Include desktop refresh, sound and these graphics/ODE paths in the 2/4-CPU regression review; a no-fault first screen alone does not establish continued progress.

## Oracle contract

These are source-derived requirements, not observed results. Record deterministic verdicts separately from visual/audio review and timing diagnostics. For every exercised entry require bounded completion, correct CPU identity, continued scheduler/tick progress and no unexpected fault, panic, compile error, throw, unbound call or task/job/heap corruption. Preserve diagnostics even if the next suite marker appears.

### Arithmetic and data

- MPAdd (`Demo/MultiCore/MPAdd.HC:13-82`): for N = 1,000 through 10,000,000 in powers of ten, both one-worker and all-worker `Val` must equal `N*(N+1)/2`. Capture all ten value lines before `DocClear`, and the graph before the second Space. Compare graph structure by eye; times and percentages have no speedup or pixel-equality requirement.
- Primes (`Demo/MultiCore/Primes.HC:38-75`): compare counts and listed primes in `[max(range-100,0),range)` for ranges 100 and 1,000,000 across one/all workers and the original. Capture all four summaries, worker counts and lists. Full bitmap correctness requires an independent count/data check; the displayed suffix alone is insufficient. Timings remain diagnostic.
- Palindrome (`Demo/MultiCore/Palindrome.HC:7-94`): pin the Bible input and its decompressed bytes. Normalization retains ASCII letters, lowercases them and adds borders. Validate reported uppercase text as a palindrome from that input, with matching length and valid CPU label. Partitioning changes local-best sequences and interleaving across CPU counts. Capture intact report lines and completion Time; a full-search/global-best oracle still needs an independent fixture.
- MPRadix (`Demo/MultiCore/MPRadix.HC:76-130`): capture QSort, QSortU32 and MP Radix QSortU32 stages. Dumps at `arg2+NUM/4` are samples. Full correctness needs observation before freeing results, signed `I32` ordering and multiset preservation on the same random input. The observer and reproducible-input policy remain to be implemented. Do not compare random dumps across machines or adopt the commented eight-core benchmark. The suite avoids the direct one-CPU `MultCore` throw at line 104.
- Lock (`Demo/MultiCore/Lock.HC:14-52`): capture both result lines. Locked Actual Cnt must be `CNT*2 = 0x2000000` after both joins. The unlocked count is diagnostic and may equal the correct count. #20's fixtures must separately prove compiler LOCK emission and atomic queue/heap behavior.

### Lifecycle and observable effects

- LoadTest (`Demo/MultiCore/LoadTest.HC:4-45`): observe all three core-1 loops making progress, Space receipt and all three `app_done_ack` decrements to zero before return/code retirement. Save running/completed screens and bounded compiler/log errors. Use disposable writable guest storage. The port's `Cmp` is a compile check (I30); reconcile that compatibility difference through #20 rather than require an original AOT module.
- MPPrint (`Demo/MultiCore/MPPrint.HC:1-14`): review intact CPU tokens, labels/colors and document integrity without ordering equality. Its 500 jobs produce 1,000 tokens only after completion; the 500-ms sleep does not join jobs. A drain observer and complete bounded document capture are needed for count/completion claims; a closing screen may show only a suffix.
- Interrupts (`Demo/MultiCore/Interrupts.HC:1-23`): observe core-1 entry/return for both vectors, LAPIC EOI and continued tick/job progress. The demo has no success counter. Screens cannot prove delivery or sound; record sound-on/off separately where supported. Verify the legacy `dev.uncached_alias+LAPIC_EOI` mapping before loading it. The fixture must handle IDT restoration and safe handler/code retirement, which the demo does not implement.
- CPURep (`Adam/CPURep.HC:10-70`): capture the full table, one worker row per usable CPU, matching running count and internally consistent totals/averages. The row indexed `mp_cnt` is the total, not another worker. Observe all sampler completion bits and identities separately. Rates, frequencies and exact duration may differ.

## Reused probes and remaining harness work

Reuse the [P6 jobs probes, section 8](P6-Jobs-Design.md#8-probes-for-the-reference-machine-to-be-run-later). The design is merged; these executable probes and their results remain pending.

| Probe | Coverage required for acceptance |
|---|---|
| P1 MPState | Usable CPU identities, Seth/idle state, APIC mapping and per-core resources. |
| P2 JobRef | Targeted jobs/Spawn, results, exceptions and invalid-core behavior. |
| P3 KillRef | Cancellation, Seth protection and retirement. |
| P4 TickRef | AP Sleep and tick progress. |
| P5 SrvRef | Servant delivery/wake progress and lost-wakeup checks. |
| P6 MPIntRef | Interrupt targets, ranges and broadcast; extend observations to both demo vectors and EOI. |
| P7 ExeStreamRef | Shared compiler services, overlapping streams and options. |
| P8 FocusRef | Focus/master lifetime, cancellation, parent/pop-up teardown and immediate completion. |

The merged [test_jobs.HC](../tools/scripts/test_jobs.HC) remains regression coverage, but local/default-core operations do not prove cross-core safety. LoadTest, Lock and Interrupts only target cores 0/1 even in a four-CPU boot; per-core probes must cover the remaining CPUs.

#20 must settle task/result lifetime, queue wakeups, cancellation, atomic operations, compiler/service synchronization and AP interrupt policy before advertising usable cores. Its open design questions remain gates. The acceptance harness still needs executable observer fixtures, completion markers and finite per-fixture watchdog bounds for the oracles above.

The [suite classifier](../tools/scripts/test_kernel_suite.py) currently applies `ONE_CORE_SKIPS` by name without reading CPU count or guard execution. After #20, the harness must classify actual body execution rather than continue labeling successful multicore bodies skipped. A next-entry marker also does not erase earlier diagnostics, and compile errors may be screen-only. Keep raw runner outcomes and adjudicated outcomes separately.

## Commands: run after #20

All commands below are unrun acceptance steps. Run after #20 merges and VM lanes are granted. Recheck `tcg-timing.active` before CPU-heavy gates. Use isolated assets/output paths or serialize remaining shared paths; `tos_suite.py` launches all seven reference chunks, so its concurrency must fit the granted lane.

Use identical arguments for original and port. `test_kernel_ref.py` boots both machines with the same environment, including `-smp`:

```powershell
# Run after #20: one CPU
$env:TOS_QEMU_ARGS = '-accel whpx -m 1024 -smp 1'
py -I tools/scripts/tos_suite.py target/ref-smp1
py -I tools/scripts/test_kernel_suite.py 0 1 3 4 5
py -I tools/scripts/test_kernel_ref.py

# Run after #20: two CPUs
$env:TOS_QEMU_ARGS = '-accel whpx -m 1024 -smp 2'
py -I tools/scripts/tos_suite.py target/ref-smp2
py -I tools/scripts/test_kernel_suite.py 0 1 3 4 5
py -I tools/scripts/test_kernel_ref.py

# Run after #20: four CPUs
$env:TOS_QEMU_ARGS = '-accel whpx -m 1024 -smp 4'
py -I tools/scripts/tos_suite.py target/ref-smp4
py -I tools/scripts/test_kernel_suite.py 0 1 3 4 5
py -I tools/scripts/test_kernel_ref.py
```

Chunks 0, 1, 3, 4 and 5 cover the candidates and unguarded regression entries. They are a focused subset; closure also requires the full suite. Archive each kernel scenario before the next because `target/suite/` is shared and overwritten. Preserve/restore previous environment values and clear unintended `TOS_TEST_HC`, `TOS_IMAGE` and `KERNEL_TRACE` overrides.

The reference runner defaults to six groups plus Titanium and 2400 seconds per chunk; its optional arguments are group count and timeout, not selected chunks. Kernel budgets are `2 * REF_SECONDS[k] + 120 + 2 * screenshot_point_count`, with `REF_SECONDS=[833,275,554,380,412,529,300]`. These historical budget inputs and guest Sleep delays do not establish focused-fixture watchdog bounds. Define those bounds before execution; never extend a timeout merely to pass.

## Evidence and exit checklist

- [ ] Complete #19's pending VM validation and #20's executable integration/probes. Confirm usable CPU counts, per-core state, startup failure/fallback evidence and the final reference-comparator expectations. A fallback to one CPU fails a requested 2/4-CPU multicore scenario.
- [ ] Resolve missing observers, watchdogs, Bible input, writable disposable storage, LAPIC mapping and handler retirement before claiming the corresponding oracle passed.
- [ ] Record exact tested SHA/dirty diff, UTC times, tool versions, full QEMU arguments, configured/checked-in/usable CPU counts, and source/fixture/image/firmware hashes. Reuse [run records](AD3-Development-Recipe.md), [bounded events](AD2-Guest-Events.md) and [recovery artifacts](AD4-Recovery.md).
- [ ] Reconcile the 54 candidate records and 27 pairs, including six verified one-CPU skip pairs. Require actual 2/4-CPU body execution for all nine candidates and one-CPU bodies for the three applicable demos. Missing Bible, unwritable storage, not-reached and incomplete evidence remain separate coverage gaps.
- [ ] Exercise the seven additional unguarded entries and shared paths at 2/4 CPUs. Keep their regression results separate from the nine-candidate counts, with paired screens and progress evidence.
- [ ] Save raw/adjudicated outcomes, complete bounded output where needed, corresponding-stage screens, visual/audio verdicts and reviewer/date. Retain all faults, panics, compile errors, throws and unbound calls; source-defined control flow needs evidence before exemption.
- [ ] On timeout/failure retain the bound, termination reason, first diagnostic, last stage/completion marker, stdout/stderr/exit code and timeout screen. Preserve port `run.json`, `serial.log`, `kernel.map`, `source.diff` and event truncation counters; preserve reference output/debugcon/screens and launch provenance. Where safely supported, collect bounded per-vCPU/task/queue/lock snapshots; missing snapshots stay explicit.
- [ ] Reproduce failures on identical original input and clean main under WHPX before attribution. Preserve failed attempts and retries separately. Original races or unsafe behavior do not authorize corruption in the port; TCG investigation remains separate.
- [ ] Run the full suite, `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py`, plus applicable Rust test/build/lint and backend differential gates. Generic success alone does not prove multicore acceptance.
- [ ] Review the exact tested head and update phase/source documents with real results. Phase 6 and #21 cannot close until required runs, comparisons and integration review pass.

## Original source manifest

SHA-256 of raw files, including control bytes. Prefix paths with the read-only original root above; these assets are not tracked in this worktree. Recompute before execution and reconcile any source change before using the line citations or expected inventory.

| Original path | SHA-256 |
|---|---|
| `Misc/OSTestSuite.HC` | `7c781dd70b859572deb09764735dd4bf8a2acc5f95eb685e75cc16f61f6bf7e4` |
| `Demo/MultiCore/Interrupts.HC` | `f35436e0a7463e243c94cb115bda8a71fbe7a7985916d3b323f0bea47acbfd02` |
| `Demo/MultiCore/LoadTest.HC` | `09f23ac0a4cd204e95127274fb6902223ec96bef1dc951de440b661a92f01ca5` |
| `Demo/MultiCore/Lock.HC` | `43aaaaa414d586ad5312d8e74caf3c4e1f869efaa997e9e5f8b468d873937013` |
| `Demo/MultiCore/MPAdd.HC` | `80050544a6ff4ea56bb7f21c82a58695bf3e04c83ffcdef3227f3fad0b94cee3` |
| `Demo/MultiCore/MPPrint.HC` | `5ddd71782311c7351598621634c7369503c2d851abd996db7064e7d5b007407c` |
| `Demo/MultiCore/MPRadix.HC` | `dd5e343ae7526321fe116f29a7812f3a448770c2a9696d9d69cf17e0f50b8ee8` |
| `Demo/MultiCore/Palindrome.HC` | `44b56d5067b4990c31b42b97092fbc5ee835564a926a3be9be4a7cc6e157b2e2` |
| `Demo/MultiCore/Primes.HC` | `948136b2ce5b638f2d920603ed7800253ca103d0e6019df14d888d8f6252239e` |
| `Adam/CPURep.HC` | `8182f3008eea310ac5bd9de3a9bdb68cf33dc4f6e97edb38ad301365f34433bc` |
