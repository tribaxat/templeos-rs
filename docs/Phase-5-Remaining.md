# Phase 5: what remains

Phase 5 is not finished. Steps G1 to G8 of [Track-G-Tools.md](Track-G-Tools.md) are done. The unassembler, line tables, debugger, breakpoints, single step, `Cmp` as a compile check and the profiler call all work. The reviews of G9 have run, and their findings are fixed or have follow-up issues.

**The closure blocker is #177.** BattleLines stalls the suite on the current code, and decision I31 exempts only Titanium.

The record of the criteria and their evidence is [G9-Close-Readiness.md](G9-Close-Readiness.md). This document lists the suite's state, then the weak points phase 6 will inherit once the phase closes.

## 1. The suite

#13's acceptance run was on `d8ed2c5`, from 03:27 to 03:54 UTC on 2026-12-09 (runs `20261209-042731-16412-0` to `20261209-043905-16412-0`). It ran all seven chunks in one pass under WHPX, with 1024 MiB, one core and `KERNEL_TRACE`. 164 entries ran, BattleLines among them, and 6 were skipped on one core: MPRadix, LoadTest, MPPrint, Lock, Interrupts and CPURep. Titanium stalled, which decision I31 allows. Main `a3e9cd1` differs from `d8ed2c5` only in documentation.

A fresh run on `914439c` (2026-12-09, same settings) gave the same result, apart from BattleLines:
- Chunks 1 to 5 ran all 144 of their entries, the six skips included.
- In chunk 0, the 9 entries before BattleLines ran.
- BattleLines stalled after `throw Compiler` on the `Exit;` the suite sends.
- The 16 entries after BattleLines ran in a separate boot that started after it.
- Titanium stalled.

BattleLines stalled again on a rerun, and on clean main `a3e9cd1`: three stalls in three runs.

5.03 shows the same broad signature, `Exit;` throwing `Compiler`, but in only one of five reference runs ([G8-Terminal-Stall.md](G8-Terminal-Stall.md), "The BattleLines fixture and its result"). The port's rate is higher, and whether the cause is the same is not known. #177 owns this, and it blocks closing the phase.

The screens of the `d8ed2c5` run were compared with the retained reference shots ([G8-Integrated-Results.md](G8-Integrated-Results.md), "Screens of the acceptance run"). That review covered every `Demo/Asm` program. The only real differences are display-only and have their own issues: TimeIns's pass listings (#170) and the `$LK` markup in AsmAndC2's `LIST` output (#171).

GlblVars throws `Compiler`. This is a compile rejection identical to 5.03's (`Compiler/PrsVar.HC:247`). The coordinator's disposition on 2026-12-09 counts it as a pass under I31's "as on the reference machine", and the user can still review that decision. Six other entries log throws that are each the program's own and the same as on 5.03: Exceptions (`Point1`, `Point3`), ToTheFront (`PhaseOvr`, `ExitGame`), and unnamed throws in Strut (twice), Hanoi, WebLog and MorseCode. [G8-Integrated-Results.md](G8-Integrated-Results.md) cites the source of each.

## 2. Weak points kept on purpose

- The line tables have one entry per statement, coarser than the original's (decision I33).
- An exception thrown in Rust code that nobody catches still panics and halts, and `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored (decision I34).
- `PassTrace` keeps its value and shows nothing (#170); `ScrnCast` keeps no sound log.
- 16- and 32-bit unassembly is ported but unchecked.
- `ATARep` reports that this kernel does not probe ATA or ATAPI ports, where 5.03 lists its IDE devices (decision I42).
- `D`, `Da`, `BptS` and the unassembler throw `'BadAddr'` for memory the kernel would fault on in Rust code; the original faults and enters the debugger. The debugger leaves out the instruction line when `rip` is unmapped.
- HeapLog's caller columns name kernel code, such as `&throw+0x0D22`, instead of the HolyC caller, because the hooks run beneath Rust frames and `Caller(i+2)` counts them. Sizes, counts and totals are correct (I13-HL3).
- HeapLog does not list the Rust allocator's own blocks, nor blocks allocated inside `klib` (#163).

## 3. Follow-up issues

| Issue | What |
|---|---|
| #161 | Progress of debugger `<CTRL-ALT>` callbacks with interrupts off, and buffered chords decoded on debugger entry |
| #163 | HeapLog misses `klib`-internal allocations |
| #170 | `PassTrace` prints no compiler pass listing (TimeIns) |
| #171 | `LIST` prints `$LK` markup instead of the tag text (AsmAndC2) |
| #172 | `ExePutS`, `ExePrint` and `ExeFile` throw `'Compiler'` where 5.03 catches it and returns 0 (`Compiler/CMain.HC:589-601`) |
| #173 | Grown task stacks take the next heap bucket, about twice 5.03's backing memory (I37) |
| #174 | Owned Rust values held across HolyC calls that can throw leak on a throw (I13-BND1, `ExePrint2`, `In`, `puts`, the parser map) |
| #175 | Compile-error wording for zero-count and `[]` array initialisers (F4a to F4c) |
| #176 | `LIST` rescans the file per line; `test_kernel_suite.py` loses `result.md` on a boot failure; `PCIRep`'s bus count |
| #177 | **Closure blocker.** BattleLines stalls chunk 0 after `throw Compiler` on `Exit;`: 3 of 3 runs on the port, 1 of 5 on 5.03 |
