# Track G: tools (phase 5)

Work plan for phase 5 of [Implementation-Plan.md](Implementation-Plan.md). It starts from the kernel that phase 4 left, described in [Track-F-TempleOS-On-UEFI.md](Track-F-TempleOS-On-UEFI.md) and [Phase-4-Remaining.md](Phase-4-Remaining.md). Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). State on 2026-12-09: G1 to G8 are done and the reviews of G9 have run. Phase 5 is not closed: BattleLines stalls the suite on the current code (#177). See [Phase-5-Remaining.md](Phase-5-Remaining.md) and [G9-Close-Readiness.md](G9-Close-Readiness.md).

## 1. Goal

Phase 5 is done when `Misc/OSTestSuite.HC` runs to its end on the Rust kernel with one core, as it does on the reference machine ([OSTestSuite-Reference.md](OSTestSuite-Reference.md)), and the eight programs of `Demo/Asm/` run. "Runs to its end" is the measure the reference baseline uses: the suite has no assertions, so a test passes when it finishes without stalling, faulting or throwing. The unassembler and the debugger are the tools the phase is named after; they also make the failures of the suite readable.

## 2. Starting point

| Part | State |
|---|---|
| Compiler | Compiles all of Adam at boot, `asm{}` blocks included. The assembler is table-driven: `Syms::load_opcodes` reads `Compiler/OpCodes.DD` at boot (`kernel/src/hc.rs:160`), so open question 2 of Track F is settled as option (a). Phase 4 wrote no line tables (`CHashFun.dbg_info` was NULL) and refused `interrupt` functions; G4 and G2 added both. |
| Faults | In phase 4 a fault in HolyC code dumped the registers to the screen and the serial log and halted (`kernel/src/cpu.rs`), and `Dbg` and `Panic` did the same. A divide fault becomes `throw('DivZero')`. G5 replaced the halt with the debugger. |
| Debug functions | `ChkPtr`, `ChkOnStk`, `Caller`, `TaskCaller`, `D`, `Dm`, `Da`, `RawPrint`, `RawD`, `Dr` exist. `StkRep`, `CallerRep`, breakpoints, single step, `DbgMode` and `SingleUser` do not. |
| Tools | `U`, `Un` and `Ui` work (G3). `Cmp`, `Load` and the breakpoint functions are bound to the trap (the `LATER` list of `tools/scripts/gap.py`). |
| Profiler | In phase 4 the timer interrupt did not call `CCPU.profiler_timer_irq` (`Kernel/KInts.HC:37-41`), so `Prof` (`Adam/Opt/Utils/Profiler.HC`) collected nothing. G8 added the call. |
| Tests | `test_kernel.py` boots 14 machine set-ups. `test_kernel_suite.py` runs `OSTestSuite.HC` in the chunks of `tos_suite.py` (G1). |

## 3. What the suite needs, measured

`gap.py` lists `Demo/` and `Misc/OSTestSuite.HC` with the applications. Besides the phase 5 names that were bound to the trap on purpose (`U`, `Un`, `Cmp`, `B`, `G`, `S`), these 11 names that the suite's programs use were missing; G2 ported them:

| Defined in | Names |
|---|---|
| `Kernel/KDbg.HC` | `CallerRep`, `StkRep` |
| `Kernel/KTask.HC` | `CallStkGrow` (`Demo/StkGrow.HC`) |
| `Kernel/KMisc.HC` | `IsSilent`, `ScrnCast` |
| `Kernel/KInts.HC` | `IntEntrySet` |
| `Kernel/KernelB.HH` | `MemSetI64`, `sys_cache_line_width`, `sys_heap_init_flag` (the suite reads it before Span, `OSTestSuite.HC:1545`) |
| `Compiler/` | `PassTrace` (`CMisc.HC`), `LexExpression2Bin` (`PrsExp.HC`) |

The static list does not show what fails at run time. Other facts that shape the phase:

- The suite runs 171 tests. With `mp_cnt` equal to 1 it skips MPRadix, LoadTest, MPPrint, Lock, Interrupts and CPURep (`OSTestSuite.HC:1559-1564`, `:1697`). Primes, Palindrome, MPAdd and RadixDort still run on one core.
- The RAM disk is writable, so `DrvIsWritable(':')` and `DrvIsWritable('~')` are true and the disk tests DskChk, DrvView, DskView, FPrintF, WebLog, RevFile, SortFile, ToHtmlToTXT, RegistryDemo, NumBible and ScrnCapture all run. ATARep runs too and must not trap. Its prompt takes one key as in the original, and it then reports that this kernel does not probe ATA or ATAPI ports and how many ATA and ATAPI block devices are registered, which is none (decision I42). It does not claim that the machine has no ATA hardware, because it probes nothing.
- `Cmp` and `Load` with `.BIN` files have two callers in the whole tree: the compile check of the editor for a project with `#include`-less AOT files (`Adam/DolDoc/DocCodeTools.HC:461-468`), and the boot installers of `Adam/Opt/Boot/`, which compile the original `Kernel.BIN` and `Compiler.BIN` that this port replaces. No test of the suite and no demo calls them.
- The debugger of the original (`Kernel/KDbg.HC:533-652`) is a nested command line. `Fault2` switches to raw mode, prints the task, the fault and `CallerRep`, and `Dbg2` runs `UserTaskCont` in the faulting task with `fp_getstr2` set to `SysGetStr2`, which reads the keyboard by polling. `G` returns from the fault with the saved registers; `Exit` ends the task.
- `UAsm.HC` is 682 lines and `KDbg.HC` 652; about half of `KDbg.HC` is already ported in `kernel/src/api/dbg.rs`.

## 4. Design

### 4.1 Where code goes

| Crate | New content | Tested by |
|---|---|---|
| `holyc` | `uasm`: the unassembler (`Ui`, `U`, `Un`, `Uf`) on the opcode tables the assembler already loads; line tables (`CDbgInfo`) written for each function | Host tests that compare its text with lines printed on the reference machine |
| `kernel` | The debugger in `api/dbg.rs` and `cpu.rs`: fault entry, `DbgMode`, `SingleUser`, breakpoints, single step; the profiler call in the timer interrupt; the 11 missing names | `test_kernel.py` with new fault runs; the suite run |
| `tools/scripts` | `test_kernel_suite.py`, which runs `OSTestSuite.HC` on the Rust kernel in chunks, as `tos_suite.py` does on the reference machine | Its own result table against [OSTestSuite-Reference.md](OSTestSuite-Reference.md) |

### 4.2 The unassembler

`Ui` (`Compiler/UAsm.HC:245`) decodes one instruction from the same `CInst` records that `OpCodes.DD` defines, and prints it in the original's text format; `U` and `Un` (`:653`, `:668`) repeat it over a range. The decoder goes into the `holyc` crate, which already holds the tables, so the host tests run it without the kernel. The kernel exports `Ui`, `U` and `Un` as thin wrappers. `Uf` (`Adam/ADbg.HC:254`) is HolyC compiled at boot and works once `Un` and the line tables exist. A fault dump then shows the instruction at `rip`, which phase 4 lacks.

### 4.3 Line tables

`CDbgInfo` (`Kernel/KernelA.HH`) maps each source line of a function to the first code byte of that line. The original builds it in `COCCompile` (`Compiler/OptPass789A.HC:18-35`, `:1075-1079`, `:1145-1149`) from the line numbers that the intermediate code carries. The port's parser puts a `Stmt::Line` marker before each statement of a block and at its closing brace, and after a local declaration, whose statement loop goes on to the next statement (`PrsStmt.HC:1163`); the back end places a label at each marker and `Gen::dbg_info` writes the table when the function is placed: the first line is the header's, the last the closing brace's, entry 0 is the function's start and the entry after the last line its end. `Svc::publish` stores it in `CHashFun.dbg_info`, with `CHashFun.size`, the locals' area. The table has one entry per statement, so it is coarser than the original's, whose entries follow the lines the intermediate code was made on, look-ahead included: for the same function the reference machine gives entries to lines 1, 2, 4 to 8, 10, 12, 13 and 15, the port to lines 1, 3, 5, 8, 9, 11, 13 and 14. `Uf` uses the first and last entries to find a function's code; `SrcLineNum`, `SrcEdLink` and the unassembler's links (`FunSeg.HC:206-315`) use the rest.

### 4.4 The debugger

- **Entry.** A fault whose `rip` lies in the code heap is a fault in HolyC code. The interrupt stub saves the registers into the task, as the context switch does, and calls the port of `Fault2` on the task's own stack. A fault whose `rip` lies in the kernel image, a double fault and a fault during a dump keep today's dump and halt: the kernel cannot trust its own state there.
- **The nested command line.** `Fault3` and `Dbg2` are ported as they are: raw mode, the dump, `CallerRep`, then `UserTaskCont` with `SysGetStr2`. The command line is the compiler loop of `hc::cmd_line`, so any HolyC statement can be typed, as on the original.
- **Leaving.** `G` and `G2` set the saved `rip` and return through the interrupt frame. `Exit` sets `TASKf_KILL_AFTER_DBG`.
- **`Dbg` and `Panic`.** They raise `INT I_DBG` as the original does, so they reach the same entry.
- **Breakpoints and single step.** `BptS` writes `0xCC` and keeps the old byte in the task's breakpoint list; the `#BP` entry steps `rip` back by one. `S` sets `RFLAGS.TF` and the `#DB` entry stops after one instruction. Breakpoints work on code that HolyC code generated; on Rust code they are refused.
- **`SingleUser` and `DbgMode`.** These are flags that the scheduler and the window manager read (`Kernel/KTask.HC`, `Adam/WinMgr.HC`). While the debugger runs, the window manager does not draw and no other user task takes the keyboard.

This answers open question 3 of Track F: a fault in a HolyC task enters the debugger in that task, as on the original.

As built: `cpu::interrupt` sends `INT I_DBG`, a breakpoint, a single step and any other exception whose `rip` lies outside the kernel image to `cpu::debug`, once tasks run; a double fault, a divide fault (which throws) and a fault in Rust code keep the dump and the halt. `debug` copies the registers into the task's `CTask`, runs `fault2` (the port of `Fault2`, `Fault3` and `Dbg2` in `api/dbg.rs`) on the task's own stack, and copies them back into the interrupt frame, so `_RIP=` and `G(ip)` take effect at the `IRETQ`. The command line is `hc::cmd_line_until`, which ends when `G` or `S` sets a flag; `GetStr` reads a raw line while `fp_getstr2` is NULL, which is `SysGetStr2`; `GetKey` polls the keyboard in debug mode. The breakpoint bytes leave the code while the debugger runs and go back when the task resumes, as `TASK_CONTEXT_SAVE` and `_TASK_CONTEXT_RESTORE` do, and the scheduler now does the same at each switch. `<CTRL-ALT-d>` sets a breakpoint where the keyboard interrupt stopped the task (`cpu::irq_rip`). Two parts are not ported: an exception thrown in Rust code that nobody catches still panics and halts, and `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored; nothing in the tree sets it.

### 4.5 The profiler

The timer interrupt calls `CCPU.profiler_timer_irq` with the interrupted task when it is not NULL, through the routine that calls HolyC from Rust, before the scheduler runs. `ProfTimerInt` (`Adam/Opt/Utils/Profiler.HC`) is HolyC and records the interrupted `rip`; `ProfRep` names it through the symbol table and the line tables.

### 4.6 `Cmp` and `Load`

Decision I30 of the plan. `Cmp` (`api/cmp.rs`) is a compile check: it compiles the file through `hc::cmp` with `Prs::aot` set and nothing run, writes no file, and returns the error count. `Load` with `LDF_JUST_LOAD` returns NULL; without it, it traps. The editor's compile check, the only caller on the desktop, then works. `tools/scripts/test_jobs.HC` checks the counts against the reference machine (`cmp:0 1`).

### 4.7 What stays out

| Item | Until |
|---|---|
| Seth tasks, `MPInt`, the six multicore tests the suite skips with one core | Phase 6 |
| ATA, `Mount`, `Fmt`, `DVDImageWrite`; files that survive power-off | Phase 7 |
| `.BIN` modules: `Cmp` output and `Load` of a module (I30) | No phase: the back end has no relocatable output |
| A debugger for faults in Rust code | Not planned: the dump and `target/kernel.map` cover it |
| Titanium's stall | Not a regression while it also stalls on the reference machine |

## 5. Decisions

The three open questions of the phase were answered on 2026-12-07 and are recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md): `Cmp` is a compile check without `.BIN` files (I30), a test passes when it runs to its end and the suite saves screens for review by eye (I31), and files written at run time are lost until phase 7 (I32).

## 6. Steps

A step is done when its check passes, `cargo test`, `cargo fmt`, `cargo clippy --all-targets` and `cargo clippy -p kernel --target x86_64-unknown-uefi` are clean, the differential set passes, and `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` pass. Changes to `unsafe` code and to the JIT get the `security-review` skill. Each step that ports a function starts by reading its original.

### G1. The suite on the Rust kernel

Write `tools/scripts/test_kernel_suite.py`: it boots the kernel to the desktop, types `#include "::/Misc/OSTestSuite";` into a terminal with the suite cut into the chunks of `tos_suite.py` (reuse its chunking), and reads each test's name from the serial log as the test starts. A chunk that stops logging for longer than its reference time names the test it stalled in. Record the result per test in [OSTestSuite-Reference.md](OSTestSuite-Reference.md) beside the reference result. **Check:** a table of all 171 tests with "ran", "skipped on one core", or the first error or the stall. This table orders G2 and G8.

### G2. The missing names

Port the 11 names of section 3 and any other name that G1 finds missing. `CallerRep` and `StkRep` print through `%P`, which needs the symbol table only; with line tables they name the line too. **Check:** a probe on the reference machine for `MemSetI64` and `CallStkGrow`; the suite tests that use the names (StkGrow, Span) run.

Done. `MemSetI64`, `sys_heap_init_flag` (0: the heap is never filled) and `sys_cache_line_width` (from CPUID, `KMain.HC:7`); `IsSilent`; `ScrnCast` without the sound log; `IntEntrySet` (`cpu::int_entry_set`, with the gate type and privilege of the original) and `interrupt` functions in the back end, which save every general register and end with `IRETQ` (`OptPass789A.HC:389-408`); `CallStkGrow`, which runs the call on a new stack through `hc_call_on`; `PassTrace`, which keeps its value but shows nothing, as the back end has no optimizer passes; `LexExpression2Bin`, which compiles an expression into a block of the task's code heap (`Gen::bin`); `CallerRep` and `StkRep`, which print through `%p` and `%P`. `klib::str_print_join_fun_seg` takes the text of those two codes from a callback, `api::fun_seg` (`StrPrintFunSeg`); `%P` links to the address unless the output is raw. A variadic `argpop` function, of which `CallStkGrow` is the only one, has its arguments removed by the caller, because the kernel's thunk removes a fixed count. The AsmHelloWorld, AsmAndC2, AsmAndC3 and BuzzFizz demos also needed the kernel's assembler routines `PUT_HEX_U8` to `PUT_HEX_U64`, `PUT_CHARS` and `PUT_STR` (`StrA.HC:20-62`), now labels in `api/desk.rs`. **Check:** `test_jobs.HC` prints `memset`, `grow`, `grow3`, `silent`, `bin`, `binf` and `int` lines that the reference machine printed too; a host test covers `%p` and `%P` in `klib`. `gap.py` lists no missing name for the applications, the demos and the suite.

### G3. Unassembler

Port `Compiler/UAsm.HC` into `holyc` as `uasm`, on the tables of `Syms::load_opcodes`. Export `Ui`, `U` and `Un`. Show the instruction at `rip` in the fault dump. **Check:** a probe on the reference machine runs `Ui` over a list of byte strings that covers every entry of `OpCodes.DD` and prints the text; a host test decodes the same bytes and compares the lines exactly. `Demo/Lectures/64BitAsmQuiz.DD` and `U(&Fun)` on the desktop show readable code.

Done. `holyc::uasm` holds the decoder; the kernel builds its tables after loading `OpCodes.DD` (`hc::uasm`), and `api/dbg.rs` holds `Ui`, `U`, `Un`, the `%p` text of an address (`StrPrintFunSeg` without the cache, which G2 can reuse for `%p` and `%P`) and the instruction line of the fault dump. `tools/scripts/probes/UAsmRef.HC` decodes 3,109 byte strings, those of `AsmRef.HC`, into 3,172 instructions on the reference machine (`holyc/tests/ref/UAsm.txt`), and `holyc/tests/uasm.rs` gives the same lines. Only 64-bit decoding is compared; 16- and 32-bit decoding is ported but unchecked. In the debugger a branch target is shown as `%p`, as in the original.

### G4. Line tables

Record the code offset of each statement and write `CDbgInfo` into `CHashFun.dbg_info`. Port `SrcLineNum`. **Check:** a probe prints `SrcLineNum` for the start of each line of a small function on the reference machine; the kernel gives the same line numbers. `Uf("Fun")` covers the whole function.

Done, as described in section 4.3. `SrcLineNum`, `SrcFileName` and `SrcEdLink` are ported from `FunSeg.HC:206-315`. **Check:** `test_jobs.HC` prints the lines of a function that have an entry and whose entry `SrcLineNum` gives back (`lines: 0 2 4 6 7 8 10 11`), and that entry 0 is the function's address; the reference machine's lines differ, as section 4.3 explains. `Uf("Sq")` on the desktop unassembles the whole function.

### G5. The debugger

Port the fault entry of 4.4, `Fault2`, `Fault3`, `Dbg2`, `SysGetStr2`, `G`, `G2`, `DbgMode`, `IsDbgMode`, `SingleUser`, and `Dbg` and `Panic` through `INT I_DBG`. **Check:** new runs of `test_kernel.py`: a spawned HolyC task that reads through NULL enters the debugger, the log shows the dump and the prompt, the test types `Exit;` and the desktop goes on; `Dbg;` typed in a terminal enters the debugger and `G;` returns. The six deliberate faults in Rust code still dump and halt.

Done, as described at the end of section 4.4: `Fault2`, `Fault3`, `Dbg2`, `G`, `G2`, `DbgMode`, `IsDbgMode`, `SingleUser`, `IsSingleUser`, `Help` with `DbgHelp`, `Dm`, `Da` and `Dr`, `Exit` in the debugger, and `Panic` and `Dbg` through `INT I_DBG`. **Check:** the last boot of `test_kernel.py` types `Dbg;` and `G;`, then a function that writes to a non-canonical address, whose general-protection fault enters the debugger, and `Exit;`, which ends the task.

### G6. Breakpoints and single step

Port `BptS`, `BptR`, `BptRAll`, `B`, `B2` and `S`, with the `#BP` and `#DB` entries. **Check:** `Demo/DbgDemo.HC` steps as on the reference machine; a test sets a breakpoint on a HolyC function, calls it, and types `G;`.

Done: `BptFind`, `BptS`, `BptR`, `B`, `B2` and `S`, the breakpoint bytes taken out and put back by the scheduler and the debugger, and `<CTRL-ALT-d>`. **Check:** the same boot sets a breakpoint on a function, calls it, sees `Fault:0x03 Breakpoint` at its first byte, types `S;` and sees `Fault:0x01 SingleStep` one instruction on, then `G2;`, after which the call ends and prints its result. `Demo/DbgDemo.HC` stops at `<CTRL-ALT-d>` and goes on after `G2;`; the `d` of the key reaches the debugger's line, because `Dbg2` clears `kbd.scan_code` and with it the state of Ctrl and Alt (`KDbg.HC:551`).

### G7. `Cmp` and `Load`

Done as decision I30 (section 4.6): `Cmp` is a compile check and writes no `.BIN` file; `Load` with `LDF_JUST_LOAD` returns NULL. **Check:** `test_jobs.HC` compiles a correct and a broken file with `Cmp` and prints `cmp:0 1`, as the reference machine does.

### G8. The profiler and the rest of the suite

Call `profiler_timer_irq` from the timer interrupt (4.5). Then work through the G1 table until every test runs to its end, and run `Demo/Asm/*`. **Check:** `test_kernel_suite.py` reports every test as "ran" or "skipped on one core", Titanium aside (decision I31), and its screens, looked through beside those of a `tos_suite.py` run, show no demo drawing the wrong thing.

### G9. Close the phase

Run `code-review`, `simplify`, `security-review` and `ponytail-audit` over the phase, as phase 4 did. Write the weak points that phase 6 inherits into a short `Phase-5-Remaining.md` and tick phase 5.

## 7. Order

```
G1 ──► G2 ──────────────────────┐
  └──► G3 ──► G4 ──► G5 ──► G6 ─┼──► G8 ──► G9
                          (G7) ─┘
```

G1 comes first because its table decides how much of G8 there is. G3 needs nothing from G1 and can start at once. G5 uses the unassembler for its dump and the line tables for `CallerRep`, but works without them.

## 8. Risks

- **The debugger runs on the faulting task's stack.** A stack overflow cannot enter it; such a fault must fall back to the dump. Task stacks still have no guard page (Phase-4-Remaining.md).
- **Calling HolyC from the timer interrupt.** `ProfTimerInt` runs with interrupts off inside the tick; a fault in it now enters the debugger from interrupt context. The original has the same exposure.
- **The suite takes about an hour** split over six machines on the reference. The Rust kernel compiles each test at run time as the original does, so it should take about as long; G1 measures it.
- **Unknown failures.** The demos of `Demo/` were never run on the Rust kernel. G1 exists to make this risk a list.

## 9. Size

About 1,500 lines of Rust: the unassembler about 600, the debugger and breakpoints about 400, line tables about 100, the missing names about 200, the suite script about 150, the profiler call about 30, and the compile check of G7 about 40. These are estimates from the line counts of the originals.

## 10. Documentation to update while working

- [Implementation-Plan.md](Implementation-Plan.md): tick G1 to G9 as they finish.
- [OSTestSuite-Reference.md](OSTestSuite-Reference.md): the Rust kernel's result per test (G1, G8).
- [reverse-engineering/03-Kernel.md](reverse-engineering/03-Kernel.md): the debugger's entry and exit (G5, G6).
- [reverse-engineering/04-Compiler.md](reverse-engineering/04-Compiler.md): the unassembler's text format and `CDbgInfo` (G3, G4).
- [RustPort-Plan.md](RustPort-Plan.md) section 10: the decisions of section 5, once answered.
- `CLAUDE.md`: "Commands" for `test_kernel_suite.py`; "Status" when the phase closes.
