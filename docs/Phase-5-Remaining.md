# Phase 5: what remains

Phase 5 is not finished. Steps G1 to G7 of [Track-G-Tools.md](Track-G-Tools.md) are done (2026-12-07): the suite runs on the Rust kernel, the names it needed exist, the unassembler, line tables, the debugger with breakpoints and single step, and `Cmp` as a compile check work. The profiler call of G8 is in. This document lists what is left, in the order to do it.

## 1. Rerun the suite (G8)

The last full run of `py -I tools/scripts/test_kernel_suite.py` used `c951df2`, main `288036a` with PR #166, from 00:28 to 00:40 UTC on 2026-12-09. It ran under WHPX with 1024 MiB, one core and `KERNEL_TRACE`, in one pass of all seven chunks.

- All 171 entries ran or were skipped on one core: 165 ran, BattleLines and Titanium among them, and 6 were skipped (MPRadix, LoadTest, MPPrint, Lock, Interrupts, CPURep).
- Eight entries logged throws. Seven are the programs' own and are caught, or are the same on 5.03:
  - GlblVars: `Compiler`, the same rejection as 5.03.
  - Exceptions: `Point1` and `Point3`, which the test catches.
  - ToTheFront: `PhaseOvr` and `ExitGame`, which `PhaseDo` catches (`Apps/ToTheFront/ToTheFront.HC:56-66,112-124`).
  - Unnamed throws, the same counts as on 5.03, where a probe running the suite's own drivers read them from Adam's `Except:` lines:
    - Strut, twice: `<ESC>` throws inside its `try`, and the catch throws again (`Apps/Strut/Strut.HC:385-409`).
    - Hanoi: the suite's key makes `MySleep` throw, and Hanoi's `try` catches it (`Demo/Graphics/Hanoi.HC:77-80,142-148`).
    - WebLog: a bare `throw` in `Demo/WebLogDemo/WebLogRep.HC`, caught inside the program.
    - MorseCode: its exit on `<SHIFT-ESC>` (`Demo/Snd/MorseCode.HC`, `MorseWaitKey`).
- StkGrow threw `OutMem`. This is not met yet:
  - The demo alone passes.
  - With the suite's larger RAM disk image, the largest free run of the code pool is 596 MiB, and StkGrow needed about 576 MB of 64, 128 and 256 MiB blocks.
  - An earlier run on `f0ad025`, before main took PR #165, passed StkGrow.
  - The repair is the original's `argpop` convention (decision I35), which brings StkGrow's first recursion from 88 to 32 bytes per level and its total to about 448 MB.
- AsmAndC2's `LIST` prints the listing that 5.03 prints (section 2).
- Details are in [G8-Integrated-Results.md](G8-Integrated-Results.md).

The screens of the earlier `f0ad025` run were compared with the retained reference shots. Every difference is timing, the home drive's letter, the runner's own raw text, or Titanium, which has no reference shots. Pixel identity is not required (decision I31).

Step 5.8 is accepted on #13 once StkGrow passes inside the full suite again.

## 2. Open problems and recent fixes

- **Stalls after a test's text compiled.** The stall in a new terminal at its prompt (ZoneOut, Primes) was `GetKey` sleeping without `TASKf_IDLE`, which `TaskWait` never saw; it is repaired, see [G8-Terminal-Stall.md](G8-Terminal-Stall.md). Still open: BattleLines stops after a `throw Compiler` when the test sends `<SHIFT-ESC>`, and LightTable and RevFile stalled after their text compiled on 2026-12-07 and were not rerun.
- **TCG boot regression fixed (#15).** Compiler allocation changes in 9dfc812 placed JIT code on a window-manager stack's boundary pages. The heap uses 512-byte blocks; stacks now reserve whole, aligned 4 KiB pages. The unchanged q35 150-second gate passes, including terminal input and reboot, with debugger, profiler and line tables retained. See [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md) for historical/main timings, isolation experiments, memory cost and validation limits.
- **`-m 256` investigation accepted (#16).** Retained 40e5748 records stall under TCG at both 256 and 2048 MiB, while a WHPX control passes, supporting the TCG regression fixed by #15 rather than a separate memory defect. On the integrated runtime source, the unchanged 256 MiB gate passes three plain TCG runs and two WHPX runs; the controls, trace runs, full 15-case kernel gate, 52-fact reference comparison and 45-program WHPX differential gate also pass. Fresh independent review verified the retained artifacts and assertions. See [G8-Lowmem.md](G8-Lowmem.md). No memory fix or relaxed bound was needed. The reported WHPX failure of 2026-12-07 left no record and remains unexplained; this result does not complete the suite or phase 5.
- **PCIRep timeout fixed.** The kernel never initialised `dev.pci_head`, which the original does in `SysGlblsInit` (`Kernel/KMain.HC:58`). With the head zeroed, `PCILookUpDevs` skipped the scan (`Adam/DevInfo.HC:126`), and `PCIRep` walked the list from NULL, printing zero-valued rows until the suite's 1374-second budget ran out. `desk_init` now initialises the head. Under QEMU `-M pc`, the port lists the same six devices as 5.03, with the same classes and names. Only the `PCI Busses:` line differs: the reference reports 1, and the port reports 256 because it has no BIOS to give the count. The suite entries from PCIRep to TaskRep all run in one boot.
- **ATARep no longer traps (#18).** The kernel exports `ATARep` (decision I42). It keeps the original's prompt, so the suite's `p` is read as the answer and the `Sleep(750)` after it runs. It then reports that ATA and ATAPI probing is not supported and that no ports were probed, and it gives the count of registered ATA and ATAPI block devices, which is 0. It returns 0 probe hits and clears the caller's list head. The screen therefore differs from the reference, which probes and lists the IDE devices of its machine: on 5.03 under QEMU `-M pc`, `ATARep(FALSE)` finds an ATA hard drive and an ATAPI CD and returns 2. On 2026-12-08 under WHPX, the three cases (no prompt, `s`, `p`) each returned 0 with the head cleared, and the suite entries PCIRep to TaskRep ran in one boot with ATARep among them. `test_kernel.py` passed all 15 cases, `test_kernel_ref.py` matched 52 facts and `test_kernel_diff.py` passed 45 programs. The full suite has not been rerun with this change.
- **`<CTRL-ALT-d>` input fixed (#17).** The canonical WHPX trial showed no leading `d` on 5.03 and a leading `d` on the port. Before the `Dbg2` scan-code reset (`Kernel/KDbg.HC:551`), the port now finishes decoding buffered raw keys with their existing modifiers. The fixed port trial has no leading `d`. The fix was merged as PR #160 (main `7867e7e`) after the stock 15-case `test_kernel.py` gate passed and an independent recheck. Finding L17-1 is deferred as #161. [Evidence and limits](G8-Debugkey.md).
- **AsmAndC2's `LIST` (#13).** The port's assembler ignored `LIST`. It now lists bytes, block offsets and source lines as 5.03 does (`Compiler/AsmLib.HC:1-175`, [04-Compiler.md](reverse-engineering/04-Compiler.md)). A block with `LIST` and `NOLIST` gives the same text on both machines, and `holyc/tests/asm.rs` checks it.
- **StkGrow's `OutMem` (#13).** Two port differences caused it.
  - The port's `CallStkGrow` called the function from Rust frames, about 750 bytes per recursion level, where the original jumps to it (`Kernel/KTask.HC:117-127`, 32 bytes for the demo's `Recurse`). A HolyC-convention entry in `kernel/src/task.rs` now removes its own arguments and jumps to it, as the original does, at 32 bytes per level (decision I35).
  - Grown stacks were half the original's size, because the original's `stk_size` is the whole power-of-two block (`KTask.HC:104`). They now reach at least the original's span (decision I37).
  - With 1024 MiB under WHPX, `Demo/StkGrow.HC` prints the same three result lines as 5.03 (`200000:200000` twice, then `200000:3E8`) and throws nothing. `test_jobs.HC` checks the calling convention (`stkabi`, `stkspan`) against values printed on the reference machine.
- **Prof's `OutMem` and HeapLog's empty report (#13).** HeapLog makes its own heap with `HeapCtrlInit(,,sys_data_bp)` (`Adam/Opt/Utils/HeapLog.HC:90`). With 1024 MiB there is no data pool, so the pool is NULL, which the original's `MemPagAlloc` and `MemPagFree` take to mean `sys_code_bp` (`Kernel/Mem/MemPag.HC:20,87`). The port dereferenced the NULL and threw `OutMem`; `klib::mem` now falls back to the code pool. The port's `MAlloc` and `Free` also never called HeapLog's hooks (`Kernel/Mem/MAllocFree.HC:193-204,230-246`); `kernel/src/mem.rs` now calls them. With `-m 1024` under WHPX, `HeapLog(ON);U8 *p=MAlloc(100);HeapLogSizeRep;Free(p);HeapLog(OFF);` gives no `OutMem` and lists the `00000068*00000001` row and a total, in the same form as 5.03. The suite has not been rerun with these fixes.

## 3. Close the phase (G9)

`code-review` ran over the phase and its findings were fixed: `Ui`, `U`, `Un` and `Da` throw `'BadAddr'` for an unmapped address instead of faulting in Rust code; `Panic` before tasks exist halts with its message; `INT I_DBG` that cannot enter the debugger dumps and halts; the fault dump does not decode again inside a nested dump; `IntEntrySet` keeps the stack index of the old gate and ignores vectors above 255; unpublished line tables are dropped; the suite's timeout allows for its screenshot pauses. `security-review` reported nothing. Still to run: `simplify` and `ponytail-audit`. Then tick 5.8 and phase 5 in [Implementation-Plan.md](Implementation-Plan.md) and [RustPort-Plan.md](RustPort-Plan.md), and turn this document into the list of weak points phase 6 inherits.

## 4. Known weak points kept on purpose

- The line tables have one entry per statement, coarser than the original's (decision I33).
- An exception thrown in Rust code that nobody catches still panics and halts; `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored (decision I34).
- `PassTrace` keeps its value and shows nothing; `ScrnCast` keeps no sound log.
- 16- and 32-bit unassembly is ported but unchecked.
- HeapLog's caller columns name kernel code, such as `&throw+0x0D22`, instead of the HolyC caller, because the hooks run beneath Rust frames and `Caller(i+2)` counts them. Sizes, counts and totals are correct (#13, I13-HL3).
- The Rust allocator's own blocks skip the HeapLog hooks, so HeapLog does not list them.
- HeapLog does not list blocks allocated inside `klib` (hash tables, FIFOs, compression and disk functions); see #163.
- Ten kernel functions keep an owned `Vec` alive across an allocation through `api/strs.rs` `new`. An `OutMem` thrown there leaks that `Vec` instead of running its destructor (#13, I13-BND1).
