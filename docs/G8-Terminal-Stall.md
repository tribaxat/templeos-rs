# G8: the stall in a new terminal (issue #14)

This document records the investigation and repair of the intermittent terminal stall listed under "Open problems" in [Phase-5-Remaining.md](Phase-5-Remaining.md): the evidence, the cause, the two repairs in `kernel/src/kbd.rs`, the fixture that reproduces both problems, and what is still open.

## Evidence from the suite logs of 2026-12-07

The logs of that suite run are in `target/suite/` of the main checkout. Each chunk logs `suite <n>. <name>` when a test starts, `file <path>` when a file is compiled and `prompt` when a terminal waits for a line.

| Log | Test | What the log shows after the test starts |
|---|---|---|
| `chunk0.log` | ZoneOut | `file /Doc/EdPullDown.DD`, `prompt`, then nothing. `/Demo/Games/ZoneOut` is never compiled. |
| `chunk1-stall.log` | Primes | The same: the menu file, `prompt`, then nothing. |
| `chunk2.log` | LightTable | The text compiled: `/Demo/Graphics/LightTable.HC.Z` and every function up to `LightTable` are logged. The stall comes later. |
| `chunk4.log` | RevFile | The text compiled: `/Demo/RevFileDemo/Rev.HC.Z` and `Rev` are logged. The stall is inside the program or the `Exit` after it. |

ZoneOut and Primes show the terminal stall described here. LightTable and RevFile stalled after their text compiled and are not covered by this document.

## The cause: `GetKey` slept without being idle

The original `GetKey` (`Kernel/SerialDev/Message.HC:146`) scans for a key and, when none is there, sets `TASKf_IDLE` and then `TASKf_AWAITING_MSG` immediately before `Yield`. The Rust `kbd::get_key` set `TASKf_AWAITING_MSG` first, then scanned the queue with `scan_msg`, and only then set `TASKf_IDLE`.

A timer tick goes through `RESTORE_RSI_TASK` with the interrupted task (`Kernel/KInts.HC:57`, `restore_rsi_task` in `kernel/src/task.rs`), and the scheduler skips a task that has `TASKf_AWAITING_MSG` set. A tick that lands in the Rust window therefore puts the terminal to sleep with `TASKf_IDLE` clear. It wakes only when a message arrives. `TaskWait`, which `User` (`Kernel/KTask.HC:424`) and `DeathWait` call before they send text, waits for `TASKf_IDLE` and never sends that message, so the terminal shows its prompt and the text never comes. In the original the same tick finds `TASKf_IDLE` already set, which makes the sleep harmless.

The bounded fixture caught this state on the Rust kernel: `ts stall user cycle=2` with `flags=210` (`TASKf_CMD_LINE_PMT` and `TASKf_AWAITING_MSG`, no `TASKf_IDLE`), no input filter, and no queued job, for the whole five-second deadline.

The Rust order was chosen to avoid a lost wake-up, but none is possible: the keyboard interrupt only fills a FIFO (`pkt_read`), messages are queued at task level (`msgs_que`), and a tick never switches away from a task that is ready. `kbd::get_key` now follows the original order.

## A second divergence: `ScanMsg` and the task's jobs

The original `ScanMsg` (`Message.HC:51`) calls `JobsHndlr` when the task is `Fs`, so a `TaskExe`, call or spawn job queued for a terminal runs before the messages behind it are read. `kbd::scan_msg` returned `MSG_NULL` when the first job was not a message, so such a job blocked every key behind it. The fixture's `--exe` mode proved it: the reference machine passed 4 of 4 cycles, and the Rust kernel stalled every cycle with a `code=2` (`JOBT_EXE_STR`) job at the head of the terminal's queue and the keys behind it. `kbd::scan_msg` now runs `job::jobs_hndlr` for `Fs`. With a job `JobsHndlr` leaves, such as text input, at the head, the original loops without yielding and stops the core; the Rust kernel returns `MSG_NULL` instead.

No path in the suite queues such a job for a `User` terminal, so this repair is not the cause of the suite stalls.

## Other differences, left as they are

- `User` formats its text once and the original twice (`KTask.HC:424` passes the printed text to `XTalk` as a format). Only text with a `%` differs; it is unchecked on the reference machine.
- `TaskEnd` unlinks an input filter from the ring a second time (`KTask.HC:503`), through links that are stale if a new filter was added in between. The original has the same code.

## The fixture

`tools/scripts/test_terminal_stall.HC` repeats what the suite does around a new terminal, in four shapes that cycle: `User` with text (TSFile), `User` then `XTalk` (TSFileChar), `User` with two line ends then `TaskWait` and a key (DoLightTable), and `XTalk` with `::/Demo/Graphics/Lines` and a key. The text of each cycle stores the cycle number in a variable of the fixture, so a lost text is detected directly. Every wait has a five-second deadline. The fixture does not call `User`, whose `TaskWait` has none: it spawns `UserCmdLine` as `User` does (`Kernel/KTask.HC:427`), waits for the terminal with a deadline (stage `spawn`), and sends the text with `XTalk`. A terminal that does not exit is killed without waiting. The runner refuses a cycle count below 1, which would pass without running anything. A missed deadline logs `ts stall <stage> cycle=<n>` with the terminal's flags, filter links and pop-up, and the first 16 waiting jobs of the terminal and of the filters around it. `TermStallExe` queues a `TaskExe` job for a terminal at its prompt and then sends text, which tests the `ScanMsg` divergence.

```sh
py -I tools/scripts/test_terminal_stall.py [cycles]               # Rust kernel, -accel whpx by default
py -I tools/scripts/test_terminal_stall.py --ref [cycles]         # the reference machine
py -I tools/scripts/test_terminal_stall.py [--ref] --exe [cycles] # the TaskExe case, default 4 cycles
```

## Validation

On 2026-12-08, under `-accel whpx`:

| Run | Before the repairs | After |
|---|---|---|
| `--ref --exe` (reference) | 4 of 4 | (unchanged) |
| `--ref 40` (reference) | 40 of 40 | (unchanged) |
| `--exe` (Rust) | 0 of 4, `code=2` at the head | 4 of 4 |
| `40` (Rust) | one run 40 of 40; the next, with only the `ScanMsg` repair, caught `ts stall user` | three runs, 120 of 120 |
| Suite chunk 1 (Primes..Bounce) | 0 of 26: Primes stalled at its prompt | 26 of 26 |
| Suite chunk 0 (BlackDiamond..MPAdd) | 5 of 26: ZoneOut stalled (2026-12-07); with only the `ScanMsg` repair, 6 of 26, Varoom stalled after its file compiled | 9 of 26: ZoneOut and Varoom ran; BattleLines stopped, see below |

The stall is intermittent, so a run without it does not prove the repair on its own; the evidence is the captured state, the source comparison and repeated runs together.

Kernel gates on the final code, rebased on `main` at d866c66: `test_kernel.py` passed, `test_kernel_ref.py` matched 52 facts, and `test_kernel_diff.py` passed 45 programs both under `-accel whpx` and under plain TCG. On the earlier base 14d1ea5 the TCG differential run ended with `no exit after 300 s` on clean `main` too, and one `test_kernel.py` run lost the first typed line of the `-m 5120` set-up; its rerun passed.

On the same head the fixture passed on the reference machine (4 cycles, and 4 with `--exe`) and on the Rust kernel (40 cycles, and 4 with `--exe`). A temporary edit set the start deadline to zero and replaced the `Exit;` with a long `Sleep`. Both deadlines fired with their dumps (`ts stall spawn` and `ts stall exit`), and the terminals were killed without waiting. The two-cycle run ended in 29 seconds instead of at the host timeout.

## Still open

- **BattleLines.** See the next section.
- LightTable and RevFile (chunks 2 and 4) were not rerun.

## BattleLines: what the saved evidence shows

The suite run of 2026-12-08 on the repaired kernel (`target/suite/chunk0.log` and `shots/chunk0/020-BattleLines.ppm`, `021-BattleLines.ppm`) records this order. `DoBattleLines` is at `Misc/OSTestSuite.HC:777`; the suite runner adds a screenshot (`shot`) before each `DeathWait`.

| Log line | Meaning |
|---|---|
| `file /Demo/Games/BattleLines.HC.Z`, its functions | The terminal compiled the game. |
| `file /Doc/EdPullDown.DD` | The `PopUpOk` window of the game (`DocTermNew`, `Adam/DolDoc/DocTerm.HC:48`). |
| `shot BattleLines` (020) | Before `DeathWait(&task->popup_task)`. The screen shows the game with its `OKAY` window. |
| `file /Doc/EdPullDown.DD`, `prompt` | The game ended after `<SHIFT-ESC>`. `SettingsPop` restarted AutoComplete, because `SettingsPush` found it running (`Adam/TaskSettings.HC:52,84`); the new AutoComplete window loaded the menu. The terminal printed its prompt. This is the original's own behaviour. |
| `shot BattleLines` (021) | Before `DeathWait(&task,TRUE)`. The screen shows the terminal with `0.000000s` and `B:/Home`, and the AutoComplete window "in StandBy". |
| `throw Compiler in Unnamed Task`, `prompt` | `DeathWait` sent `Exit;` with `XTalk`. The terminal compiled a line, which failed, and prompted again. `DeathWait` then waits for ever, as the original's does. |

The text of the compile error was not saved: on the desktop, errors go only to the terminal's document, and no screen was taken after it. Screen 021 does not settle where the terminal's document cursor was. The reference machine's screens of this test were not kept.

Three hypotheses were tested: B1, the document cursor is not at the prompt when `Exit;` arrives; B2, a stray key message is read with `Exit;`; B3, the original fails the same way.

## The BattleLines fixture and its result

`py -I tools/scripts/test_terminal_stall.py [--ref] --battle` runs `DoBattleLines` with a deadline on every wait. It starts the terminal with `TsUser`, waits for the `PopUpOk` window, closes it, and drags the mouse as the test does. It sends `<SHIFT-ESC>` and waits for the terminal's prompt. Then it logs `ts doc before`: the document flags, `cur_col`, whether the cursor is at the end, the type of the entry at the cursor, and the last 1200 bytes of `DocSave` of the document (dollar signs shown as `#`, control bytes as `|`). It sends `Exit;` and waits five seconds. If the terminal is still there, it logs `ts doc after`, which holds the compile error, and the `ts stall exit` queue dump, and kills the terminal without waiting. The run passes with `ts end cycles=1 fails=0`. The fixture contains no dollar sign: the reference machine reads its source as DolDoc, where a dollar sign starts a command.

Runs of 2026-12-08 under `-accel whpx`, on `main` at c0328d1 with the `GetKey` repair:

| Machine | Runs | Failed |
|---|---|---|
| Reference | 5 | 1: `Exit;` threw `Compiler` |
| Rust kernel | 3 | 0 |

The failed reference run logged this (`$LK` links removed; the dump then held the last 300 bytes):

```
ts doc before flags=1008600000 cur_col=0 cur_at_end=0 type=1
ts  end #WW+H,1#17.151236s||C:/Home>#PT#
ts doc after flags=1008600000 cur_col=0 cur_at_end=0 type=1
ts  end t;;|Except:Compiler:&LexExcept+0x00A6:PrsStmt+0x09B3:&LexStmt2Bin+0x005F:&ExeCmdLine+0x016A:&UserTaskCont+0x005B:&UserCmdLine+0x0044|C:/Home>#PT#||C:/Home>#PT#
ts stall exit cycle=1 got=0 focus=73C8C828
ts  term 73C8C828 Unnamed Task flags=218 next=73C8C828 last=73C8C828 popup=0 jobs=0
```

So **B3 holds: the original fails the same way, intermittently.** The terminal's queue was empty, which rules out B2 in that run. On both machines the cursor is not at the end of the document after the game (`cur_at_end=0` in every reference run and in two of the three Rust runs), so the cursor position alone does not cause the failure. The suite's reference run of 2026-12-06 passed BattleLines by chance. The Rust kernel's stop in chunk 0 is therefore not evidence of a divergence. Nothing in the kernel was changed for it.

One difference between the machines is recorded but not explained: the document flags after the game are `0x1008600000` on the reference and `0x1008400000` on the Rust kernel (bit 21, `DOCF_DO_FULL_REFRESH`, which `Refresh` sets and restores around a redraw, `Adam/WinMgr.HC:22,30`; whether the difference matters is not checked).

## RevFile: `BEqu` read its `Bool` argument by the low byte

On 2026-12-08 the suite chunks 0, 2 and 4 ran on the repaired kernel: chunk 0 ran 26 of 26 (BattleLines passed), chunk 2 stopped at LightTable and chunk 4 at RevFile.

`--rev` runs the loop of `Demo/RevFileDemo/Rev.HC` in the fixture's own task with a cap of 1000 passes. Each pass logs the entries left in the input document and in the output, the entries `EdLineDown` selected, the clipboard's size and the cursor line. On the reference machine the input shrinks by two entries a pass and the loop ends after 42 passes. On the Rust kernel the cursor moved down as on the reference, but nothing was selected (`sel=0 clip=0`), so `ClipCut` cut nothing and the loop never ended. After the loop, `--rev` also runs `DoRevFile` itself (`Misc/OSTestSuite.HC:1336`): it deletes `~/DemoPoemFwd.DD*`, starts a terminal, sends the same `#include`, `Type` and `Sleep(750)`, and ends the terminal with deadlines. That second part was added after the runs below and has not run yet.

`EdLineDown` marks the selection with `BEqu(&doc_ce2->type,DOCEt_SEL,sc&SCF_SHIFT)` (`Adam/DolDoc/DocChar.HC:348`). `SCF_SHIFT` is bit 9, so the value is 0x200. The original `_BEQU` tests the whole argument (`TEST RDX,RDX`, `Kernel/KUtils.HC:95`). The generated wrapper of the Rust `BEqu` read it as `a(2) as u8 != 0`, the low byte, which is 0. A probe showed that the compiler passes `sc.u32[0]` the same way on both machines, so the compiler is not involved.

The repair is in `hcbindgen`: a `Bool` argument of an `_extern` assembler function is now tested in full, and one of a HolyC function keeps the low-byte read, as a HolyC callee reads it. Only `BEqu` and `LBEqu` are assembler functions with a `Bool` argument in the kernel headers; `kernel/src/exports.rs` changed in their two lines only. After the repair `--rev` on the Rust kernel logs the same counts as the reference and ends after 42 passes. Suite chunk 4 then ran 24 of 26 tests instead of 19: RevFile passed, and the chunk's time ran out in GlblVars, which is not yet examined.

Validation of the repair, under `-accel whpx` on lane 1 while lane 2 ran #13: `cargo fmt --check`, both `cargo clippy` lines (no warnings), `cargo build --target x86_64-unknown-uefi`, `cargo test` (14 of 14 test binaries, with the new `bool_arguments_follow_the_callee` test and `kernel_exports_are_current`), `test_kernel_diff.py` (45 programs), `test_kernel_ref.py` (52 facts), the 40-cycle fixture and `--exe`. `test_kernel.py` ended with `kernel boot ok`. Its TCG set-ups overlapped with lane 2's VM, so they count as neither a pass nor a failure; they need a run while both lanes are free.

## LightTable: still open

`--light` runs `DoLightTable` (`Misc/OSTestSuite.HC:658`) step for step, with a deadline on every wait and a mark per step: the line drag, the spline clicks and right click, `'4'` and the flood-fill click, `'5'` and the test-ray drag, `Sleep(1500)` and `<ESC>`. The runs below used an earlier version that sent `'4'`, `<ENTER>` and `<ESC>` instead of the last steps; it passed on the reference machine. The corrected version has not run yet. On the Rust kernel, before and after the `BEqu` repair, the terminal compiles the game and then stays busy: `flags=400` (`TASKf_BREAK_LOCKED`, neither idle nor waiting), with the second line end of the text, meant for the `GetI64` question of the game, still queued. `TASKf_BREAK_LOCKED` is set by `BreakLock`, which `DocLock` calls (`Adam/DolDoc/DocNew.HC:9`), so the terminal is inside a document lock or waiting for one.

Source analysis, not yet checked on a machine:

- **L1, `MemBIOSRep` walks an uninitialised list.** Before its `GetI64`, LightTable calls `MemBIOSRep` (`Adam/DevInfo.HC:172`). It walks `dev.mem32_head` from `dev.mem32_head.next` until it is back at the head. The original sets that list up in `Mem32DevInit` (`Kernel/Mem/MemPhysical.HC:31`): `QueInit` and one unused range at 0xE0000000, plus the E820 ranges. No Rust code initialises `dev.mem32_head` (no match for `mem32_head` under `kernel/src`), so its `next` is 0. The walk then starts at address 0, which is mapped, and follows whatever links lie there; with zeros it prints the same line for ever. That fits the evidence: the terminal is busy, `TASKf_BREAK_LOCKED` is set while it prints into its document, and the line end for `GetI64` is never read. The suite's own `MemBIOSRep` test (`Misc/OSTestSuite.HC:1691`) would stop the same way.
- **L2, a document lock held by another task.** If L1 is wrong, the terminal waits in `DocLock` for a lock another task holds.

Runs to decide, on one lane under `-accel whpx`:

1. A two-line program `MemBIOSRep;"done\n";` with `TOS_TEST_HC` on the Rust kernel, timeout 60 s. L1 predicts no `done`; on the reference machine (`tos_ref.py run`) `done` follows the report.
2. If L1 holds, port `Mem32DevInit` without its E820 part (the Rust kernel has no E820 table, and `MEM_E820` reads as empty), run `--light` and `--ref --light`, and the suite chunk that holds `MemBIOSRep`.
3. If not, build with `KERNEL_TRACE`, run `--light`, and sample the terminal's `rip` through the QEMU monitor (memory note `debugging-hung-kernel`).

## GlblVars: a fault in the window manager

After the `BEqu` repair, suite chunk 4 reached GlblVars (`Demo/GlblVars.HC`). The log shows `Task "Window Mgr"`, `Fault:0x0D General Protection`, `RIP:&DocWordWrapDel+0x00A5`, and the debugger's prompt. The window manager stopped in the debugger, so the chunk's time ran out. No earlier run reached this test, so there is no baseline.

`DocWordWrapDel` (`Adam/DolDoc/DocRecalc.HC:3`) joins neighbouring text entries of a document while the window manager redraws it, following `doc_e->next` and reading `tag` strings. A general protection fault there means a non-canonical pointer: an entry or a tag pointer that is corrupt, or an entry freed while the window manager walked the list.

Hypotheses:

- **G1, the program prints what the reference never prints.** On 5.03 the global `Test g1[]={...}` with no size fails to compile (CLAUDE.md lists it among the original's own behaviour), so the reference prints an error and goes on. If the Rust compiler accepts it, the program runs `D(g1,sizeof(g1))`, a hex dump with arbitrary bytes, and the document entries it makes may be what `DocWordWrapDel` trips on.
- **G2, the `BEqu` repair changed document flags.** `LBEqu` is used on document flags (`DocLock`, `Refresh`). The values passed there are 0 or 1, which both wrappers read alike, so this is unlikely, but the run below rules it out.

Runs to decide:

1. `tos_ref.py run` with `#include "::/Demo/GlblVars";` on the reference machine: does it compile there?
2. The same program on the Rust kernel with `TOS_TEST_HC` (raw mode, no window manager), and in a terminal on the desktop with `KERNEL_TRACE`, once on this branch and once on `main` without the `BEqu` repair. At the debugger prompt, `U(rip)` and the registers give the bad pointer.
