# Phase 5: what remains

Phase 5 is not finished. Steps G1 to G7 of [Track-G-Tools.md](Track-G-Tools.md) are done (2026-12-07): the suite runs on the Rust kernel, the names it needed exist, the unassembler, line tables, the debugger with breakpoints and single step, and `Cmp` as a compile check work. The profiler call of G8 is in. This document lists what is left, in the order to do it.

## 1. Rerun the suite (G8)

The last full run of `py -I tools/scripts/test_kernel_suite.py` (2026-12-07, before the fixes below) reported 110 of 171 tests as run or skipped on one core. Fixes made after that run and not yet seen in a suite run:

- StkGrow ended in `Panic: Bad Free`: the new stack of `CallStkGrow` overflowed, because `1+Recurse(n-1)` pushed the constant around the call and made each frame 48 bytes instead of the original's 32. The back end now loads a constant left operand after the right one (`Gen::binary`); frames are 40 bytes and `Demo/StkGrow.HC` prints the reference's three lines.
- LastClass and every `ClassRep` threw `UndefDef` for `ST_RAW_TYPES`: the lists of `CmpLoadDefines` (`Compiler/CInit.HC:204`) were not loaded. They are now (`klib::hash::CMP_DEFINES`).
- AsmHelloWorld, AsmAndC2, AsmAndC3 and BuzzFizz needed the kernel's `PUT_HEX_*`, `PUT_CHARS` and `PUT_STR` labels; AsmHelloWorld and AsmAndC2 now run on the desktop.
- MiniGrLib panicked in Rust code on a copy to `text.vga_alias`, which was NULL; it is 0xA0000 now, and `MemCpy` and `MemSet` accept address 0.

Then work through what the new run still reports, until every test runs or is skipped on one core, Titanium aside (decision I31), and look through its screens beside a `tos_suite.py` run.

## 2. Open problems

- **Stall in a new terminal.** Several tests stall in the same way: the terminal that `User("#include ...")` starts prints its prompt, and the text sent to it never compiles (ZoneOut, LightTable, RevFile on 2026-12-07; Lines, LightTable and CommonAncestor in the 5.1 run; once at Primes). It is intermittent: a chunk that stalls once runs to its end another time, and 60 calls of `User` with text in a row, each followed by `DeathWait`, all ran. The cause is not known. Start from `job::task_text` and the input filter task, and compare with `XTalk` (`Kernel/Job.HC`), which the original `User` uses.
- **Slow boot under plain TCG.** With `-machine q35` and no accelerator, the working tree of 2026-12-07 did not reach a terminal prompt within 150 seconds, while the same boot of `main` (commit 4267ed2) did; it does reach the prompt within 400 seconds. Under `-accel whpx` the boot is as fast as before. The `-machine q35` set-up of `test_kernel.py` therefore fails. Moving `MemCpy` and `MemSet` back to Rust's copy for non-null addresses did not help. Suspects not yet measured: the line tables (a marker and label per statement, a table per function), the breakpoint loops in the context switch, the profiler test in the timer interrupt. Measure with `target/_time.py`-style milestones (time to `compiler ready`, to the first `file /Adam/`, to `prompt`) on `main` and on each change.
- **`-m 256`.** The `-m 256` set-up of `test_kernel.py` also fails on `main`; not investigated.
- **`<CTRL-ALT-d>` leaves its `d`.** In the debugger entered with `<CTRL-ALT-d>` the letter reaches the command line. `Dbg2` clears `kbd.scan_code` (`KDbg.HC:551`); check on the reference machine whether the original shows the same.

## 3. Close the phase (G9)

`code-review` ran over the phase and its findings were fixed: `Ui`, `U`, `Un` and `Da` throw `'BadAddr'` for an unmapped address instead of faulting in Rust code; `Panic` before tasks exist halts with its message; `INT I_DBG` that cannot enter the debugger dumps and halts; the fault dump does not decode again inside a nested dump; `IntEntrySet` keeps the stack index of the old gate and ignores vectors above 255; unpublished line tables are dropped; the suite's timeout allows for its screenshot pauses. `security-review` reported nothing. Still to run: `simplify` and `ponytail-audit`. Then tick 5.8 and phase 5 in [Implementation-Plan.md](Implementation-Plan.md) and [RustPort-Plan.md](RustPort-Plan.md), and turn this document into the list of weak points phase 6 inherits.

## 4. Known weak points kept on purpose

- The line tables have one entry per statement, coarser than the original's (decision I33).
- An exception thrown in Rust code that nobody catches still panics and halts; `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored (decision I34).
- `PassTrace` keeps its value and shows nothing; `ScrnCast` keeps no sound log.
- 16- and 32-bit unassembly is ported but unchecked.
