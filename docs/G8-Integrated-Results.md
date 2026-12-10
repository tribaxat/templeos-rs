# G8 integrated observations and GlblVars repair

Evidence for [issue #13](https://github.com/AMisljenovic/templeos-rs/issues/13), dated 2026-12-08. **G8 and phase 5 remain incomplete.** This is a set of bounded observations on integrated base `29c02c20a211404b742e4d254b8d86fa938096eb`, followed by a compiler repair. It is not a fresh complete 171-entry suite run. Earlier [baseline](G8-Baseline-Results.md) and [follow-up](G8-Baseline-Followup.md) counts remain unchanged.

## Integrated observations before the repair

These three runs used clean base `29c02c2`, including the merged #14 terminal, Bool and Mem32DevInit repairs. Their run manifests establish that the compiler draft was edited afterward.

| Trial | Run ID | Observation |
|---|---|---|
| Entries 156–170, after PCIRep | `20261208-134602-3232-0` | All 15 reached: 13 diagnostic-free advances, one observed CPURep one-core skip, and ATARep diagnostic failure. Raw runner: 14 ran, one skipped. |
| FileRead alone | `20261208-134658-35144-0` | Stock DoFileRead input completed without entry-segment diagnostics. Document output and closing screen were reviewed. |
| Entries 155–170, starting at PCIRep | `20261208-134740-31536-0` | PCIRep measured timeout at the unchanged 1374-second budget; the other 15 entries were not reached. The final screen still shows entry 155 and repeated zero-valued PCI rows. |

The tail15 trial ran from 12:46:02 to 12:46:51 UTC; isolated FileRead from 12:46:58 to 12:47:31 UTC; tail16 from 12:47:40 to 13:10:38 UTC. All used WHPX, 1024 MiB, one core, debug instrumentation and KERNEL_TRACE. FileRead retained its 1138-second containing-chunk budget. PCIRep's QEMU exit zero came from the runner's timeout quit and is not a pass.

The selected original commands, guards and shared-task grouping were preserved, but preceding Prof and HeapLog setup was omitted. ProfRep displays "Profiler Not Active" and HeapLogSizeRep "HeapLog Not Active"; this is not equivalence to a profiled full suite. MemBIOSRep now advances and its report appears in the following capture, but zero-valued map placeholders remain. Conditional bodies and full screen equivalence are not asserted.

ATARep remains missing. The `p` in `Misc/OSTestSuite.HC:1711` answers the original ATA probe prompt (`Kernel/BlkDev/DskATAId.HC:122-140`), leaving `Sleep(750)` to execute. It is not a misspelled export. Retained original screens show the ATA device listing and subsequent completion. The port's missing ATARep leaves the `p` unconsumed and produces a secondary `pSleep` compiler error. No original source, fake export or ATA implementation was added; its phase-closure disposition belongs to the coordinator.

## Compiler repair and reference behavior

An unspecified first array dimension becomes zero. Previously the back end reserved its minimum eight physical bytes for a zero-sized global/static, then emitted stores for every initializer element. This directly permits underallocation; the earlier faults in allocator, window-manager and debugger code are downstream observations, not a trace of each corrupting store.

Fresh 5.03 probes used the unchanged reference harness and private image. Results:

| Form | 5.03 result | Port result |
|---|---|---|
| Nonempty class/scalar `[]` list, global/static | One "Missing ';'" diagnostic | One declaration diagnostic before guest allocation or emission |
| Initialized local `[]`, class/scalar list or byte string | "Missing expression" and "Compiler Parse Error" | One declaration diagnostic before guest allocation or emission |
| Global/static byte-string `[]` | Accepted, sizeof zero, uninitialized bytes when printed as a string | Accepted, sizeof zero, no initializer stores |
| Global/static empty class/scalar list `[] = {}` | Accepted, sizeof zero | Accepted, sizeof zero, no initializer stores |
| Sized class control `[2]` | Value 20, size 24 | Existing sized differential controls remain unchanged |

The exact unmodified `Demo/GlblVars.HC` reproduction produced one original "Missing ';'" diagnostic. `PrsArrayDims` (`Compiler/PrsVar.HC:247-282`) writes zero for `[]`; the apparent inference paths in `PrsVarInit2` (`:123-204`) require a negative count and do not apply. No dimension inference was implemented.

The port keeps its existing eight-byte minimum physical allocation for logical size zero. The host regression fills that storage with `0xA5` and verifies that all six accepted global/static empty-string/list objects remain untouched. Long strings exceed the physical minimum, so the test also exercises the previous overrun hazard. Uninitialized text is deliberately not compared byte for byte: neither implementation initializes it, and the reference printed arbitrary bytes. The test compares size and absence of stores instead.

Rejected declarations trip panic callbacks if they reach host allocation or execution; the regression also checks that no backend global, static or function is published. Sized global/static controls still execute correctly. The corpus reports disjoint categories, and asserts **506 parsed and one rejected** with the diagnostic and no filename exemption. A rejection is not a parsed success or an I31 suite pass.

## Repair cycle 1: zero counts and byte strings

The review of `373e423` found that the same overflow remained for an explicit `[0]` and for a size that evaluates to zero: `I64 g[0]={1,...,10};` took the old "count the elements" branch and stored ten elements into the eight-byte minimum allocation. `PrsArrayDims` gives `[]`, `[0]` and a zero-valued expression the same count of 0 (`Compiler/PrsVar.HC:247-282`), and `PrsVarInit2` reads no element for it (`:191-197`). The repair removes that branch from `holyc/src/stmt.rs`, so a zero count reads only `{}` and anything else fails with "Missing ';'", as on 5.03. A byte string into a byte array now writes at most the array's count of bytes, as `MemCpy(*_dst,st,tmpad1->cnt)` does (`:148`). Before, a string longer than a sized array, such as `U8 s[2]="abcdef"`, was written in full past the array. When a later dimension is zero, as in `U8 z[100][0]="long"`, the object has size zero, but `:148` copies the first count, 100 bytes, into it; this is read from the source and was not run on 5.03. The port writes nothing there.

A bounded probe on 5.03 settled 33 cases ([ZeroInit.HC](evidence/g8-integrated/repair1/ZeroInit.HC) and its [output](evidence/g8-integrated/repair1/ZeroInit.out), 2026-12-08, `tos_ref.py run` under WHPX, 13 seconds). They are listed in [04-Compiler.md](reverse-engineering/04-Compiler.md) under "Results that the optimiser changes". The host regression in `holyc/tests/unsized_init.rs` adds the rejected global, nested, computed-zero, static and local forms. It also adds the accepted `{}`, `{{},{}}`, computed-zero `{}`, byte-string, `U8 z5[100][0]` byte-string and static forms, each with `0xA5` sentinels that prove no store. A sized `U8 cut[2]` with a twelve-byte string keeps six sentinel bytes intact. A mutation that wrote 64 string bytes made the regression fail.

### Low findings F4a to F4c

F4a to F4c were deferred here and are resolved by #175. A probe on 5.03 on 2026-12-10 ([Init175.HC](evidence/issue175/Init175.HC) and its [output](evidence/issue175/Init175.out)) settled them, and `holyc/tests/unsized_init.rs` asserts each result.

| ID | Finding | Resolution |
|---|---|---|
| F4a | The port reported "Unspecified array size in initializer" for a `[]` whose initialiser list has elements. | `[]` is now a count of 0, as in `PrsArrayDims` (`PrsVar.HC:258-259`). A global, static or class member reports "Missing ';'", and an argument reports "No arrays in fun args" (`:256-257`), as on 5.03. |
| F4b | A local `I64 b[]={}` reported the port's own text instead of "Missing expression". | A local's initialiser is the expression `name[dims]=...` (`:607-612`), so `b[]=` reports "Missing expression", as on 5.03. |
| F4c | Whether a local `U8 l[0]="abc"` writes the stack on 5.03 was unmeasured. | It does: the expression `l[0]="abc"` stores one byte past the zero-sized array. The probe guarded the store with an `I64 noreg` local declared first. The port now compiles the same assignment, which also changes sized local arrays: `U8 l[4]=0x33` stores `l[4]`. No program in the tree initialises a local array. |

## Validation and retention

The gates below ran on 2026-12-08 against `cd480b6` (the branch with accepted main `916e65b` merged in) plus the repair cycle 1 code, which the repair commit holds unchanged. The diff of `holyc/` under test has SHA-256 `b6bf7a029b94ac4e6febc04bd408851dfdd88d4245dd40790655675b550a3f73`. Every later change is documentation or evidence. They supersede an earlier pass over this cycle's first draft (diff `387f52a8…`, before the `[n][0]` fix and the pinned corpus key) and the gates of `373e423`. The logs of that earlier pass stay unchanged in [repair1/](evidence/g8-integrated/repair1/) (runs `20261208-153907-28940-0`, `20261208-153931-37592-0`, `20261208-154036-26164-0` and `20261208-154548-29284-0` to `20261208-155120-29284-0`), beside the 5.03 probe. The gates of `373e423` stay in the archive.

| Gate on the repaired source | Result | Log in [repair1-b6bf7a02/](evidence/g8-integrated/repair1-b6bf7a02/) |
|---|---|---|
| `cargo test` | 310 passed, 0 failed; the corpus asserts 506 parsed and 1 rejected, `/Demo/GlblVars.HC`; the host differential passes | `cargo-test.log` |
| `cargo fmt --check` | Passed | `fmt-check.log` |
| `cargo clippy --all-targets` | Passed, no warnings | `clippy-host.log` |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | Passed, no warnings | `clippy-kernel.log` |
| `cargo build --target x86_64-unknown-uefi` | Passed | `build-uefi.log` |
| Stock `test_kernel_ref.py`, WHPX | 52 facts match; run `20261208-162530-35736-0` | `kernel-ref.log` |
| Stock `test_kernel_diff.py`, WHPX | 45 programs; run `20261208-162548-4764-0` | `kernel-diff.log` |
| Stock `test_kernel.py`, TCG included | All 15 cases passed, 15:29:41–15:36:16 UTC, once, no retries; runs `20261208-162941-41120-0` to `20261208-163512-41120-0` | `test-kernel.log` |

The host gates ran from 15:24:27 to 15:24:50 UTC. `test_kernel.py` ran unmodified, with no `TOS_QEMU_ARGS` override, while the task held all four VM lanes. The `-m 256` and `-cpu max` cases passed on the first run.

The paired trial `20261208-162622-31496-0` ran GlblVars and then FileRead from 15:26:22 to 15:26:58 UTC with the unchanged 1138-second budget, under WHPX with 1024 MiB, one core and `KERNEL_TRACE`. [paired.py](evidence/g8-integrated/repair1-b6bf7a02/paired.py) builds the program as the earlier task-local `run.py` did: the same suite selection, guards, timeout formula and QEMU arguments, without that run's lease helpers. It differs from the earlier pass's copy only in its output directory. GlblVars stopped with one compiler rejection at `/Demo/GlblVars.HC.Z:11`, and FileRead completed. The serial log has only the three boot self-test lines that the earlier run also had: the breakpoint and divide tests, and the address of `Panic`. [002-GlblVars](evidence/g8-integrated/repair1-b6bf7a02/002-GlblVars.png) shows the diagnostic and `Except:Compiler`, [003-FileRead](evidence/g8-integrated/repair1-b6bf7a02/003-FileRead.png) the document output, and [004-FileRead](evidence/g8-integrated/repair1-b6bf7a02/004-FileRead.png) the closing screen. The raw result calls both entries "ran". GlblVars remains a rejection and is therefore not an I31 pass.

Every run used `CARGO_BUILD_JOBS=4` and `TOS_RUNS_KEEP=1000000`, one VM or heavy command at a time, with process audits before and after. `test_kernel.py` ran under the CPU slot 1 lease file. The host and WHPX gates before it ran under the coordinator's lane-1 grant without taking that file, which is recorded as a protocol deviation, not a test failure. No QEMU, cargo or rustc process of the task remained after 15:36:16 UTC. Stock kernel scripts are unchanged, and no timing bound or test oracle was loosened. No production unsafe code and no allocator change is introduced. Independent exact-head review belongs to the coordinator; a phase-end audit is not claimed.

The [summary](evidence/g8-integrated/summary.json) and [raw archive](evidence/g8-integrated/raw-evidence.zip) retain commands, source snapshots, run IDs, serial logs, maps, reference output, screenshots, task-local scripts and process audits. [SHA256SUMS](evidence/g8-integrated/SHA256SUMS) covers published files; the archive contains an artifact hash manifest. VM images and firmware stay local. Earlier evidence bundles are untouched.

## Full suite on main 7867e7e

All 171 entries ran on main `7867e7e` on 2026-12-08, under WHPX with 1024 MiB, one core, `KERNEL_TRACE` and the stock budgets. Chunks 0 to 2 ran from 19:29:50 to 20:06:22 UTC, and chunks 3 to 6 from 20:06:40 to 20:12:29 UTC.

| Outcome | Entries |
|---|---|
| Ran | 148, Titanium among them |
| Skipped on one core | 6: MPRadix, LoadTest, MPPrint, Lock, Interrupts, CPURep |
| Stalled | 1: BattleLines, after `throw Compiler` on `Exit;`. This was later traced to a port-side bug, fixed by I44 (#177) |
| Not reached | 16, BigGuns to MPAdd |

Four entries that ran logged throws. GlblVars threw `Compiler`, the same rejection as 5.03 (its disposition is in "Residual results of the acceptance run" below). StkGrow and Prof threw `OutMem`. Exceptions threw `Point1` and `Point3`, which the test catches and continues after. ATARep printed the I42 text and returned 0, ProfRep printed data, and HeapLogSizeRep printed "HeapLog Not Active".

A supplemental run (`20261208-211404-38308-0`) ran the 16 unreached entries on a fresh desktop; all 16 ran. ToTheFront and MorseCode are classified in the f0ad025 section below, and AsmAndC2's `LIST` output now matches 5.03.

The screens were reviewed by eye for chunks 0 to 2, two sheets of chunk 3, the key screens of chunk 5 and two sheets of the supplemental run. The rest of chunks 3 to 6 and of the supplemental run have not been viewed. The port runs about 4.5 times faster than the reference, so many of its screens fall after the program has ended.

Prof's `OutMem` and HeapLog's empty report have since been fixed on the branch for #13: a NULL heap pool now means the code pool, and `MAlloc` and `Free` call HeapLog's hooks ([Phase-5-Remaining.md](Phase-5-Remaining.md)). The suite has not been rerun with that change. The logs, tables and screens of this run are kept locally, outside git.

PCIRep, ATARep, strict-I31 diagnostics including Titanium Graphics and StkGrow OutMem, complete visual/conditional-body coverage, AsmAndC2 LIST output and the original GlblVars compile-error disposition remain phase-closure matters. Announcing all 171 IDs across different dated runs is not integrated full-suite acceptance.

## Full suite on f0ad025

All 171 entries ran in one pass on `f0ad025`, the head of PR #164 that main `288036a` merged. The run used WHPX with 1024 MiB, one core, `KERNEL_TRACE` and the stock budgets, from 23:34:11 to 23:46:12 UTC on 2026-12-08. Every chunk ran all of its entries: chunks 0 to 4 had 26 each, chunk 5 had 40, and chunk 6 had Titanium.

| Outcome | Entries |
|---|---|
| Ran | 165, BattleLines and Titanium among them |
| Skipped on one core | 6: MPRadix, LoadTest, MPPrint, Lock, Interrupts, CPURep |

Five entries logged throws, all of them classified against the source:

| Entry | Throw | Classification |
|---|---|---|
| GlblVars | `Compiler` | 5.03 rejects the file the same way; see the disposition in "Residual results of the acceptance run" |
| Exceptions | `Point1`, `Point3` | The test catches them |
| ToTheFront | `PhaseOvr`, `ExitGame` | The game throws them from `CharDo` and its AIs, and `PhaseDo` catches them (`Apps/ToTheFront/ToTheFront.HC:56-66,112-124`) |
| MorseCode | an unnamed `throw;` | The program's exit on `<SHIFT-ESC>` (`Demo/Snd/MorseCode.HC`, `MorseWaitKey`); 5.03 shows the same as `Except:` |

StkGrow and Prof threw nothing. HeapLogSizeRep listed rows. The logs, result table and screens are kept locally in `target/issue13-full-f0ad025/`, outside git.

The screens of this run were compared by eye beside the retained reference shots, 238 pairs on side-by-side sheets. The chunk-0 entries from BigGuns on and chunks 3 to 6 were reviewed in full; chunks 0 to 2 had been reviewed on 7867e7e. Every difference falls into one of four classes, and none points to a failure:

- **Timing.** The port reaches each closing point sooner, so a shot often shows the next test's banner or the terminal after the program ended. Where both shots catch the program, they show the same output, for example ToTheFront's map, XCaliber, CtrlR1's sprite, MiniCompiler, the listing reports, WordSearch and BuzzFizz.
- **Home drive.** The port's home drive is `B:/Home`, the RAM disk; the reference's is `C:/Home`.
- **Harness text.** A few port shots (TreeCheckers, DivByHand, HeapLogSizeRep, CPURep) catch the frame buffer showing the runner's own `suite` and `shot` lines in raw text, before the window manager redraws. On 5.03 those lines go to the debug port, not the screen.
- **Titanium.** The reference keeps no Titanium shots; decision I31 lets it stall.

## Full suite on c951df2

On `c951df2`, main `288036a` with PR #166, all 171 entries ran in one pass from 00:28:17 to 00:40:13 UTC on 2026-12-09 (runs `20261209-012817-25912-0` to `20261209-013941-25912-0`). The run used WHPX with 1024 MiB, one core, `KERNEL_TRACE` and the stock budgets. 165 ran and 6 were skipped on one core, as on `f0ad025`.

The runner then counted unnamed throws, which it had dropped before. Eight entries logged throws:

| Entry | Throw | Classification |
|---|---|---|
| ToTheFront | `PhaseOvr`, `ExitGame` | Caught in `PhaseDo` |
| Strut | unnamed, twice | `<ESC>` throws inside its `try`, and its catch throws again (`Apps/Strut/Strut.HC:385-409`); 5.03 the same |
| MorseCode | unnamed | Its exit on `<SHIFT-ESC>`; 5.03 shows `Except:` |
| Exceptions | `Point1`, `Point3` | The test catches them |
| Hanoi | unnamed | The suite's key makes `MySleep` throw, and Hanoi catches it (`Demo/Graphics/Hanoi.HC:77-80,142-148`); 5.03 the same |
| WebLog | unnamed | A bare `throw` in `WebLogRep.HC`, caught inside the program; 5.03 the same |
| GlblVars | `Compiler` | 5.03 rejects the file the same way |
| StkGrow | `OutMem` | Not met; see below |

The 5.03 counts come from a probe that ran the suite's own `DoStrut`, Hanoi `TSFileChar` and `DoWebLog` and read the `Except:` lines that 5.03's `throw` writes to Adam's document (`Kernel/KExcept.HC:95`).

StkGrow passed on `f0ad025` but throws `OutMem` on merged main, in chunk 5 alone too, while the demo alone passes.

- With the suite's RAM disk image, the largest free run of the code pool is 610,376 KB.
- StkGrow's grows needed about 576 MB:
  - three 64 MiB blocks for the first recursion, at 88 bytes per level;
  - a 128 MiB block and a 256 MiB block for the exact grows, each one bucket larger than on 5.03 because the 4 KiB alignment of decision I37 costs more than the demo's 872 bytes of slack.
- The repair restores the original's `argpop` convention (decision I35): 32 bytes per level and about 448 MB in all.

## Full suite with the argpop change

Decision I35 now matches the original: an `argpop` function removes its own arguments, and `CallStkGrow` jumps to its function. On main `e2fd707` with PR #168 at head `d8ed2c5`, the chunks ran in one pass from 03:27:29 to 03:54:20 UTC on 2026-12-09 (runs `20261209-042731-16412-0` to `20261209-043905-16412-0`). The run used WHPX with 1024 MiB, one core, `KERNEL_TRACE` and the stock budgets.

- 164 entries ran, BattleLines among them, and 6 were skipped on one core. Titanium stalled, which decision I31 allows.
- StkGrow and Prof threw nothing.
- The throws are the seven classified for `c951df2` above (ToTheFront, Strut, MorseCode, Exceptions, Hanoi, WebLog, GlblVars), each the same as on 5.03.
- With the suite's RAM disk image, the largest free run of the code pool is 610,476 KB; StkGrow then needed about 448 MB of it.
- Since #173, a grown stack keeps the original's layout (I37) and takes 5.03's heap block: 32 MiB + 1 KiB for each of `Recurse`'s grows, 64 MiB + 1 KiB and 128 MiB + 1 KiB for the exact grows, whose `stk_size` matches 5.03's byte for byte (`tools/scripts/probes/StkSpanRef.HC`). From those blocks, three for the first recursion, StkGrow needs about 288 MiB (302 MB), computed rather than measured in the pool. Chunk 5 ran StkGrow without a throw at 1024 MiB under WHPX on 2026-12-10.
- Two earlier runs of the change gave the same result: on main `989781c` (01:37 to 02:04 UTC, Titanium stalled) and on `e2fd707` before the slow-path fix (02:16 to 02:28 UTC, Titanium ran).

## Screens of the acceptance run

The screens of the `d8ed2c5` run (`target/issue13-pr168-f1/final/suite/shots`) were compared by eye with the retained reference shots, on side-by-side sheets of chunks 3 and 5. The reference shots are `target/reference-suite/shots/chunk5` (run `reference-chunk5-20261208T103534Z`) and `target/issue13-refchunks/reference-suite/shots/chunk3` (run `reference-chunk3-20261208T172715Z`). The review covered every `Demo/Asm` entry, and every entry whose output PR #166 (the assembler's `LIST`) or PR #168 (`argpop`, `CallStkGrow`) could change. Every pair has both shots. The categories are those of the `f0ad025` review: timing (the port reaches a closing point sooner, so its shot shows a later moment), the home drive (`B:` on the port, `C:` on 5.03), runner text (the runner's own `suite` and `shot` lines on the raw-text frame buffer before the window manager redraws), or a real difference.

| Entry | Shots | Result |
|---|---|---|
| AsmHelloWorld | c5 032-033 | Same "Hello World" lines; timing and home drive |
| AsmAndC1 | c5 034-035 | Timing: the shots prove it ran, but show no output. The output was compared as text instead (`target/issue13-pr169/AsmAndC1Text.HC`, a stand-in `GetI64` that answers 2 as the suite does, port run `20261209-051452-11972-0` on main `db8137d`): `Num of beeps 1-5 (3):2` and `Beeps:2`, the same as 5.03 |
| AsmAndC2 | c5 036-037 | The same `LIST` listing as 5.03: bytes, offsets and source lines, ending `E2 E1`, then `Num of beeps 1-5 (3):2`. A deferred compatibility difference: the port keeps the `$LK` markup of the `Snd` comment and shows a link, where 5.03 prints the tag text through `DocPutLine` ([#171](https://github.com/AMisljenovic/templeos-rs/issues/171)) |
| AsmAndC3 | c5 038-039 | Timing |
| MulByHand | c5 040-041 | Runner text: both port shots caught the raw frame buffer. The program's output was compared as text instead (`target/issue13-pr168-f1/mul-ref.txt` and `mul-port.txt`, port run `20261209-050632-13356-0`): `2*7=0xE`, `100*10=0x3E8` and the 128-bit product match 5.03 exactly |
| DivByHand | c5 042-043 | Same output; timing |
| BuzzFizz | c5 044-045 | Timing: the shots prove it ran, but show no output. The output was compared as text instead (`target/issue13-pr169/BuzzFizzText.HC`, port run `20261209-051507-11972-0` on main `db8137d`): all 100 lines are the same as 5.03 |
| PutDec | c5 046-047 | Timing |
| StkGrow | c5 026-027 | Timing. Its output was checked as text: `200000:200000`, `200000:200000`, `200000:3E8`, as on 5.03, with no throw in the suite log |
| MiniCompiler | c3 038-039 | The same generated-code listing as 5.03 |
| TimeIns | c3 042-043 | A known compatibility difference: 5.03's shots show the compiler's pass listings, which `PassTrace` turns on (`Compiler/CMisc.HC:50`), and the port's show only the cycle counts, because its `PassTrace` prints nothing (`kernel/src/api/cmp.rs`; [#170](https://github.com/AMisljenovic/templeos-rs/issues/170)). The program runs to its end |

Two real differences were found, both display-only and deferred to their own issues: TimeIns's pass listings (#170) and the `$LK` markup in AsmAndC2's `LIST` output (#171). Both programs run to their end with no fault or throw, so they pass under decision I31. Everything else differs only in timing, the home drive or runner text.

### Residual results of the acceptance run

| Entry | Result | Classification |
|---|---|---|
| Titanium | Stalled | Decision I31 allows it. It ran in the `e2fd707` run before the slow-path fix |
| GlblVars | `throw Compiler` | A compile rejection identical to 5.03's (`Compiler/PrsVar.HC:247`). The coordinator's disposition on 2026-12-09 counts it as a pass under I31's "as on the reference machine". The user can still review that decision |
| ToTheFront | `PhaseOvr`, `ExitGame` | Thrown and caught by the game in `PhaseDo` |
| Strut | unnamed, twice | `<ESC>` throws inside its `try`, and its catch throws again; 5.03 the same |
| MorseCode | unnamed | Its exit on `<SHIFT-ESC>`; 5.03 shows `Except:` |
| Exceptions | `Point1`, `Point3` | The test catches them |
| Hanoi | unnamed | The suite's key makes `MySleep` throw, and Hanoi catches it; 5.03 the same |
| WebLog | unnamed | A bare `throw` caught inside `WebLogRep.HC`; 5.03 the same |
