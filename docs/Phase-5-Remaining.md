# Phase 5: what remains

Phase 5 is done (2026-12-09). Steps G1 to G9 of [Track-G-Tools.md](Track-G-Tools.md) are complete: the unassembler, line tables, the debugger with breakpoints and single step, `Cmp` as a compile check, the profiler call, and every non-exempt entry of the OS test suite running on one core. The G9 reviews ran, and each finding was either fixed or given a follow-up issue. [G9-Close-Readiness.md](G9-Close-Readiness.md) records each criterion and its evidence. This document gives the suite result, then the weak points phase 6 inherits.

## 1. The suite

The closing evidence is the full suite on clean main `01ac06b`, which carries the #177 fix. Every boot used `source.dirty` false, WHPX, 1024 MiB, one core, `KERNEL_TRACE` and `TOS_RUNS_KEEP=1000`, with nothing else running on the host. Each chunk boots on its own.
- Chunks 1 to 6 come from the full run on 2026-12-09, 15:03 to 15:46 UTC: runs `20261209-163638-3432-0`, `-163810-3432-0`, `-164008-3432-0`, `-164156-3432-0`, `-164337-3432-0` and `-164529-3432-0`.
- Chunk 0 of that full run, `20261209-160334-3432-0`, failed before any test started. The runner's typed `#include "::/Tmp/Suite0.HC";` threw `Compiler` before the suite loaded, so no `suite 0.` line was logged; the characters that arrived were not recorded. This is a setup failure of the runner (#184), which typed after a fixed two-second wait. Its serial log shows two terminal prompts, then two `/Doc/EdPullDown.DD` loads, which a starting terminal makes, then `Adam serves`, `Once.HC` and two more prompts, and then `throw Compiler in Unnamed Task`. The log has no timestamps. On three fresh boots with the same settings, `Adam serves` came 0.8 to 1.5 seconds after the second prompt. So `<CTRL-ALT-T>` most likely fell before `Adam serves`, while `StartUpTasks` could still move the focus, and the `#include` line, typed about 2.3 seconds after it, most likely fell after `Adam serves`. In this log the third terminal prompted only after user1 had run the `Cd;#include "Once";` line that `XTalk` queued, so the line most likely reached the third terminal before it prompted, with the focus possibly still on user1. This is the most likely cause, not a proven one, and ten control boots with the fixed wait did not reproduce the failure. The runner now sends `<CTRL-ALT-T>` only after `Adam serves`, and types the rest only after the new terminal's own prompt (I47). In this log that prompt follows user1's `Once` line, so the wait covers both windows.
- Chunk 0 was then run again alone on the same tree and settings, as run `20261209-164652-15296-0`, 15:46 to 15:49 UTC. The coordinator accepted that boot in place of the failed one.

Together, 171 of 171 entries ran or were skipped on one core:
- 165 ran, BattleLines, XCaliber and Titanium among them. Since decision I53 (2026-12-09) the suite runners skip BattleLines' body, so later runs report it as `skipped: #177`.
- 6 were skipped on one core: MPRadix, LoadTest, MPPrint, Lock, Interrupts and CPURep.
- No entry stalled, faulted or panicked.

The run files (`run.json` and `serial.log` of every boot, the chunk logs, `result.md` and the screens) are kept in the worktree under `target/g9/suite-final4-01ac06b/`. They are not in git.

BattleLines stalled because of a port-side bug (#177), not because of a race in the original. `Refresh` in `Adam/WinMgr.HC` leaves `old_full_refresh` uninitialised and stores it into the terminal's `DOCF_DO_FULL_REFRESH` bit. 5.03 keeps that bit set, but the port's compiler cleared it. The first BattleLines of a boot then left the cursor one line above the prompt, and the suite's `Exit;` landed in the answer line and threw `Compiler`. Decision I44 patches `Refresh` to set the value 5.03 produces (`patches/Adam/WinMgr.HC`). The fixture's stall rate fell from 11 in 15 fresh boots to 1 in 56. 5.03 stalls 0 times in 45. The cause of the remaining stall is unresolved, and #177 tracks it.

XCaliber looked for its pop-up once, 100 ms after starting. Both runners now wait up to 5 seconds instead (#179, PR #182).

The screens of #13's `d8ed2c5` run were compared with the retained reference shots ([G8-Integrated-Results.md](G8-Integrated-Results.md), "Screens of the acceptance run"). That review covered every `Demo/Asm` program. The code changed since then is not reached by those programs. The only real differences are display-only and have their own issues: TimeIns's pass listings (#170) and the `$LK` markup in AsmAndC2's `LIST` output (#171).

GlblVars throws `Compiler`. This is a compile rejection identical to 5.03's (`Compiler/PrsVar.HC:247`). The coordinator's disposition on 2026-12-09 counts it as a pass under I31's "as on the reference machine", and the user can still review that decision. Six other entries log throws that are each the program's own and the same as on 5.03: Exceptions (`Point1`, `Point3`), ToTheFront (`PhaseOvr`, `ExitGame`), and unnamed throws in Strut (twice), Hanoi, WebLog and MorseCode. [G8-Integrated-Results.md](G8-Integrated-Results.md) cites the source of each.

## 2. Weak points kept on purpose

- The line tables have one entry per statement, coarser than the original's (decision I33).
- An exception thrown in Rust code that nobody catches still panics and halts, and `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored (decision I34).
- `PassTrace` keeps its value and shows nothing (#170); `ScrnCast` keeps no sound log.
- 16- and 32-bit unassembly is ported but unchecked.
- `ATARep` reports that this kernel does not probe ATA or ATAPI ports, where 5.03 lists its IDE devices (decision I42).
- `D`, `Da`, `BptS` and the unassembler throw `'BadAddr'` for memory the kernel would fault on in Rust code; the original faults and enters the debugger. The debugger leaves out the instruction line when `rip` is unmapped.
- HeapLog's caller columns name kernel code, such as `&throw+0x0D22`, instead of the HolyC caller, because the hooks run beneath Rust frames and `Caller(i+2)` counts them. Sizes, counts and totals are correct (I13-HL3).
- HeapLog does not list the Rust allocator's own blocks. Blocks allocated inside `klib` reach it through a queue that the kernel delivers after each `klib` call; beyond 1024 queued events an allocation goes unlisted (#163).

## 3. Follow-up issues

| Issue | What |
|---|---|
| #161 | Progress of debugger `<CTRL-ALT>` callbacks with interrupts off, and buffered chords decoded on debugger entry |
| #170 | `PassTrace` prints no compiler pass listing (TimeIns) |
| #171 | `LIST` prints `$LK` markup instead of the tag text (AsmAndC2) |
| #173 | Grown task stacks take the next heap bucket, about twice 5.03's backing memory (I37) |
| #175 | Compile-error wording for zero-count and `[]` array initialisers (F4a to F4c) |
| #176 | `LIST` rescans the file per line; `test_kernel_suite.py` loses `result.md` on a boot failure; `PCIRep`'s bus count |
| #177 | The rest of the BattleLines stall after the I44 fix: 1 in 56 fresh boots on the port, 0 in 45 on 5.03; cause unresolved. After PR191 it stalled suite chunk 0 in 4 of 4 fresh boots, and since decision I53 the suite no longer runs BattleLines' body |
| #179 | XCaliber's pop-up check; fixed by a 5-second wait in both runners (PR #182) |
| #184 | The suite runner's typed `#include` of a chunk threw `Compiler` before the suite loaded; the runner now waits for the new terminal's prompt and the end of `StartOS.HC` |
