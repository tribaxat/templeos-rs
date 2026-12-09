# P6 multicore acceptance

This is the acceptance record of phase 6 ([#21](https://github.com/AMisljenovic/templeos-rs/issues/21)). The phase's done-when, "`Demo/MultiCore/*` run", is met. The eight programs of `Demo/MultiCore` and `CPURep(TRUE)` run on the Rust kernel at 2 and 4 cores, and the three that do not need two cores (`Primes`, `MPAdd`, `Palindrome`) also run at 1 core, where `Lock` throws `MultCore` as on the original. Their output matches the original's at each count once timing-dependent values are removed. The suite runs every entry at each count, except BattleLines' body, which is skipped by user decision (#177).

## What runs and how it is compared

[test_multicore.py](../tools/scripts/test_multicore.py) runs [test_multicore.HC](../tools/scripts/test_multicore.HC) on the reference machine and on the kernel's desktop, both with `-accel whpx -smp <n>`. The driver runs each demo in a terminal of its own, as `Misc/OSTestSuite.HC` does, and prints the terminal's document between `mc: begin` and `mc: end` markers. The script then compares the two machines' documents.

| Program | Runs at | Compared |
|---|---|---|
| `Lock` | 2, 4 (run directly at 1 core, it throws `MultCore` from `JobQue` on both machines, `JobQue(&MPUnlockedInc,NULL,1,0)` at `Demo/MultiCore/Lock.HC:26`) | The locked count equals `CNT*2`; the unlocked count is left out |
| `Primes` | 1, 2, 4 | Prime counts and the listed primes for ranges 100 and 1,000,000, with one worker and with `mp_cnt` workers |
| `MPAdd` | 1, 2, 4 | Captured at its first `PressAKey`, before `DocClear`. All ten sums (N = 10^3 to 10^7, one worker and all workers) must equal N*(N+1)/2 |
| `Palindrome` | 1, 2, 4 | The report lines, sorted, because several cores print at once |
| `MPRadix` | 2, 4 | Its stage lines; the random dumps are left out |
| `MPPrint` | 2, 4 | Which application processors printed; how many jobs ran before it ends depends on timing |
| `Interrupts` | 2, 4 | It returns. The script also requires no fault, panic, MP crash or uncaught exception in the log |
| `LoadTest` | 2, 4 | Its prompt and its return after the key; it runs `Cmp("Compiler")` on core 1 for 10 seconds |
| `CPURep(TRUE)` | 2, 4 | The number of cores; rates and cycle counts are left out |

Times and MPAdd's percentages are left out everywhere. The kernel's log must hold no fault, panic, `MP Crash`, `Except:` or unbound call after the driver starts.

## Results

All runs are on WHPX, under lane 1 with the cargo lease, on 2026-12-09. Each kernel run's `source.dirty` is false. The heads cited are those `run.json` records; they are pre-rebase commits of this branch, whose commits change only test scripts and docs. [evidence/p6-accept/](evidence/p6-accept/) keeps the text evidence: the table of runs with head, `-smp` and result, the suite's result table at each count, and the BattleLines stalls. The reference runs use `vm/ref-base.img`.

**Demos.** `test_multicore.py 1 2 4` at head `2bd5be9`: `same` at every count. The runs are `20261209-234929-23968-0` (1 core), `20261209-235318-23968-0` (2) and `20261209-235529-23968-0` (4). At 1 core, `Primes`, `MPAdd` and `Palindrome` ran, and `Lock` threw `MultCore` on both machines. At 2 and 4 cores, all nine programs ran.

**Suite.** `test_kernel_suite.py` ran with `TOS_QEMU_ARGS="-accel whpx -m 1024 -smp <n>"` at each count. The marker of each test logs `mp_cnt`. A test that needs two cores counts as "skipped on one core" only when `mp_cnt` is 1, so at 2 and 4 cores those tests are shown as "ran" when their bodies ran.

| Cores | Chunks 1 to 5, head `c06f960` | Chunk 0, head `c2c26ca` |
|---|---|---|
| 1 | 144 of 144 ran or were skipped on one core ([table](evidence/p6-accept/suite-smp1.md)): `20261209-211341-11692-0`, `-211522-11692-0`, `-211730-11692-0`, `-211924-11692-0`, `-212113-11692-0` | 26 of 26: `20261209-233719-22896-0` |
| 2 | 144 of 144 ran, the six two-core tests among them ([table](evidence/p6-accept/suite-smp2.md)): `20261209-214644-26500-1`, `-214836-26500-0`, `-215043-26500-0`, `-215236-26500-0`, `-215425-26500-0` | 26 of 26: `20261209-234014-4796-0` |
| 4 | 144 of 144 ran, the six two-core tests among them ([table](evidence/p6-accept/suite-smp4.md)): `20261209-221947-5124-1`, `-222138-5124-0`, `-222345-5124-0`, `-222541-5124-0`, `-222731-5124-0` | 26 of 26: `20261209-234306-9284-0` |

Titanium (chunk 6) was not run; decision I31 exempts it. At 2 and 4 cores, the regression entries that use every core all ran: PredatorPrey, PoleZeros, Magicpairs, Prof, MemRep, ProfRep, CPURep and TaskRep. The throws logged are the known ones: ToTheFront's `PhaseOvr` and `ExitGame`, Strut's unnamed throw, MorseCode, Hanoi and WebLog's unnamed throws, Exceptions' `Point1` and `Point3`, and GlblVars' `Compiler` throw (see [G8-Integrated-Results.md](G8-Integrated-Results.md)). No test faulted, panicked or stalled.

**Reference.** On the original, suite chunks 1 and 5 ran to their end at `-smp 2` and `-smp 4` with the same chunk text (`tos_ref.py run`); their screens were saved but not compared. Those chunks hold the six tests that need two cores. The original's chunks 0, 2, 3 and 4 were not run at 2 or 4 cores.

**BattleLines (#177).** In the first suite runs, chunk 0 stalled in BattleLines with `throw Compiler` at every count (`20261209-211341-11692-1`, `20261209-214644-26500-0`, `20261209-221947-5124-0`, and `20261209-232212-23640-0`, which was stopped). This is #177's signature. By the user's decision of 2026-12-09, BattleLines no longer gates the suite. Both runners keep its marker and skip its body, and `test_kernel_suite.py` reports it as `skipped: #177`. Chunk 0 was then rerun at each count, which covered `MPAdd` and the fifteen other entries after BattleLines. The stall rates are recorded on #177 and in [stall-177.md](evidence/p6-accept/stall-177.md). Whether PR191 made the stall more frequent is not settled. The skip is decision I53.

**Kernel gates.** #21 lists `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py`. This branch changes no kernel, crate or `patches/` file, so `gate_overlap.py --gates` lists only `py -I tools/scripts/test_kernel_suite.py` and `py -I tools/scripts/test_multicore.py`, both run above; the long kernel gates were not run (policy of 2026-12-09). The branch was rebased onto main `cf42f29` after the runs, which changed the kernel; `gate_overlap.py --gated c2c26ca` then asked for the short check, which passed at `57b8ca2`: `cargo fmt --check`, the kernel build, both clippy lines and `test_kernel_diff.py` (run `20261209-235906-25088-0`). The kernel at that main was not itself run through the multicore set or the suite.

## Not shown

- Equality of the random or timing-dependent output (MPRadix's dumps, rates, the order of MPPrint's tokens) is not checked by design. MPRadix's full sort order and Palindrome's global best are not checked against an independent oracle.
- `Interrupts` shows that the demo returns and that the cores keep running afterwards. No counter shows that each vector was delivered.
- Suite screens were saved for comparison by eye (`target/p6accept/suite<n>/shots/`, `ref<n>/shots/`), but no complete review of every screen was done.
- The P1 to P8 probes of [P6-Jobs-Design.md](P6-Jobs-Design.md) remain as designed; `test_mp.HC` and `test_jobs.HC` cover jobs, `Spawn`, `Kill`, ticks and `lock{}` on every core.

## Commands

```powershell
py -I tools/scripts/test_multicore.py 1 2 4
$env:TOS_QEMU_ARGS = '-accel whpx -m 1024 -smp 4'; $env:TOS_SUITE_JOBS = '2'
py -I tools/scripts/test_kernel_suite.py 0 1 2 3 4 5
```

## Original source manifest

SHA-256 of raw files, including control bytes. Prefix paths with the read-only original root `C:/Projects/TempleOS/extracted/TempleOS`; these assets are not tracked in this worktree. Recompute before execution and reconcile any source change before using the line citations or expected inventory.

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
