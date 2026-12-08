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

- **BattleLines.** The game ran; after the test's `CH_SHIFT_ESC` the log shows `throw Compiler in Unnamed Task` and a new prompt, and the `Exit;` that `DeathWait` sends never runs, so chunk 0 stops there. It is not the stall above: the terminal compiled text after its prompt. It is not yet compared with the reference machine.
- LightTable and RevFile (chunks 2 and 4) were not rerun.
