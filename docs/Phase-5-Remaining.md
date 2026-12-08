# Phase 5: what remains

Phase 5 is not finished. Steps G1 to G7 of [Track-G-Tools.md](Track-G-Tools.md) are done (2026-12-07): the suite runs on the Rust kernel, the names it needed exist, the unassembler, line tables, the debugger with breakpoints and single step, and `Cmp` as a compile check work. The profiler call of G8 is in. This document lists what is left, in the order to do it.

## 1. Rerun the suite (G8)

The last full run of `py -I tools/scripts/test_kernel_suite.py` (2026-12-07, before the fixes below) reported 110 of 171 tests as run or skipped on one core. Fixes made after that run and not yet seen in a suite run:

- StkGrow ended in `Panic: Bad Free`: the new stack of `CallStkGrow` overflowed, because `1+Recurse(n-1)` pushed the constant around the call and made each frame 48 bytes instead of the original's 32. The back end now loads a constant left operand after the right one (`Gen::binary`); frames are 40 bytes and `Demo/StkGrow.HC` prints the reference's three lines.
- LastClass and every `ClassRep` threw `UndefDef` for `ST_RAW_TYPES`: the lists of `CmpLoadDefines` (`Compiler/CInit.HC:204`) were not loaded. They are now (`klib::hash::CMP_DEFINES`).
- AsmHelloWorld, AsmAndC2, AsmAndC3 and BuzzFizz needed the kernel's `PUT_HEX_*`, `PUT_CHARS` and `PUT_STR` labels; AsmHelloWorld and AsmAndC2 now run on the desktop.
- MiniGrLib panicked in Rust code on a copy to `text.vga_alias`, which was NULL; it is 0xA0000 now, and `MemCpy` and `MemSet` accept address 0.

Then work through what the new run still reports, until every test runs or is skipped on one core, Titanium aside (decision I31), and look through its screens beside a `tos_suite.py` run.

## 2. Open problems and recent fixes

- **Stalls after a test's text compiled.** The stall in a new terminal at its prompt (ZoneOut, Primes) was `GetKey` sleeping without `TASKf_IDLE`, which `TaskWait` never saw; it is repaired, see [G8-Terminal-Stall.md](G8-Terminal-Stall.md). Still open: BattleLines stops after a `throw Compiler` when the test sends `<SHIFT-ESC>`, and LightTable and RevFile stalled after their text compiled on 2026-12-07 and were not rerun.
- **TCG boot regression fixed (#15).** Compiler allocation changes in 9dfc812 placed JIT code on a window-manager stack's boundary pages. The heap uses 512-byte blocks; stacks now reserve whole, aligned 4 KiB pages. The unchanged q35 150-second gate passes, including terminal input and reboot, with debugger, profiler and line tables retained. See [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md) for historical/main timings, isolation experiments, memory cost and validation limits.
- **`-m 256` investigation accepted (#16).** Retained 40e5748 records stall under TCG at both 256 and 2048 MiB, while a WHPX control passes, supporting the TCG regression fixed by #15 rather than a separate memory defect. On the integrated runtime source, the unchanged 256 MiB gate passes three plain TCG runs and two WHPX runs; the controls, trace runs, full 15-case kernel gate, 52-fact reference comparison and 45-program WHPX differential gate also pass. Fresh independent review verified the retained artifacts and assertions. See [G8-Lowmem.md](G8-Lowmem.md). No memory fix or relaxed bound was needed. The reported WHPX failure of 2026-12-07 left no record and remains unexplained; this result does not complete the suite or phase 5.
- **PCIRep timeout fixed.** The kernel never initialised `dev.pci_head`, which the original does in `SysGlblsInit` (`Kernel/KMain.HC:58`). With the head zeroed, `PCILookUpDevs` skipped the scan (`Adam/DevInfo.HC:126`), and `PCIRep` walked the list from NULL, printing zero-valued rows until the suite's 1374-second budget ran out. `desk_init` now initialises the head. Under QEMU `-M pc`, the port lists the same six devices as 5.03, with the same classes and names. Only the `PCI Busses:` line differs: the reference reports 1, and the port reports 256 because it has no BIOS to give the count. The suite entries from PCIRep to TaskRep all run in one boot.
- **ATARep no longer traps (#18).** The kernel exports `ATARep` (decision I42). It keeps the original's prompt, so the suite's `p` is read as the answer and the `Sleep(750)` after it runs. It then reports that ATA and ATAPI probing is not supported and that no ports were probed, and it gives the count of registered ATA and ATAPI block devices, which is 0. It returns 0 probe hits and clears the caller's list head. The screen therefore differs from the reference, which probes and lists the IDE devices of its machine: on 5.03 under QEMU `-M pc`, `ATARep(FALSE)` finds an ATA hard drive and an ATAPI CD and returns 2. On 2026-12-08 under WHPX, the three cases (no prompt, `s`, `p`) each returned 0 with the head cleared, and the suite entries PCIRep to TaskRep ran in one boot with ATARep among them. `test_kernel.py` passed all 15 cases, `test_kernel_ref.py` matched 52 facts and `test_kernel_diff.py` passed 45 programs. The full suite has not been rerun with this change.
- **`<CTRL-ALT-d>` input fix awaits the full gate and review (#17).** The canonical WHPX trial showed no leading `d` on 5.03 and a leading `d` on the port. Before the `Dbg2` scan-code reset (`Kernel/KDbg.HC:551`), the port now finishes decoding buffered raw keys with their existing modifiers. The fixed port trial has no leading `d`, and the host, 52-fact reference and 45-program differential gates pass. The full `test_kernel.py` gate, independent review and merge remain pending. [Evidence and limits](G8-Debugkey.md).

## 3. Close the phase (G9)

`code-review` ran over the phase and its findings were fixed: `Ui`, `U`, `Un` and `Da` throw `'BadAddr'` for an unmapped address instead of faulting in Rust code; `Panic` before tasks exist halts with its message; `INT I_DBG` that cannot enter the debugger dumps and halts; the fault dump does not decode again inside a nested dump; `IntEntrySet` keeps the stack index of the old gate and ignores vectors above 255; unpublished line tables are dropped; the suite's timeout allows for its screenshot pauses. `security-review` reported nothing. Still to run: `simplify` and `ponytail-audit`. Then tick 5.8 and phase 5 in [Implementation-Plan.md](Implementation-Plan.md) and [RustPort-Plan.md](RustPort-Plan.md), and turn this document into the list of weak points phase 6 inherits.

## 4. Known weak points kept on purpose

- The line tables have one entry per statement, coarser than the original's (decision I33).
- An exception thrown in Rust code that nobody catches still panics and halts; `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored (decision I34).
- `PassTrace` keeps its value and shows nothing; `ScrnCast` keeps no sound log.
- 16- and 32-bit unassembly is ported but unchecked.
