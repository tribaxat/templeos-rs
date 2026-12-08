# G8: the stall in a new terminal (issue #14)

This document records the investigation of the intermittent terminal stall listed under "Open problems" in [Phase-5-Remaining.md](Phase-5-Remaining.md). The cause is not established yet. The document holds the source comparison, the evidence from the saved suite logs, the hypotheses still open, and the fixture that is to decide between them. The repair acceptance of issue #14 stays open.

## Evidence from the suite logs of 2026-12-07

The logs of the last suite run are in `target/suite/` of the main checkout. Each chunk logs `suite <n>. <name>` when a test starts, `file <path>` when a file is compiled and `prompt` when a terminal waits for a line.

| Log | Test | What the log shows after the test starts |
|---|---|---|
| `chunk0.log` | ZoneOut | `file /Doc/EdPullDown.DD`, `prompt`, then nothing. `/Demo/Games/ZoneOut` is never compiled. |
| `chunk1-stall.log` | Primes | The same: the menu file, `prompt`, then nothing. |
| `chunk2.log` | LightTable | The text compiled: `/Demo/Graphics/LightTable.HC.Z` and every function up to `LightTable` are logged. The stall comes later, while the test posts its messages or waits for the end. |
| `chunk4.log` | RevFile | The text compiled: `/Demo/RevFileDemo/Rev.HC.Z` and `Rev` are logged. No prompt follows, so the stall is inside the program (`Rev`, `Type` or `Sleep`) or in the `Exit` that follows. |

So "the text sent to it never compiles" holds for ZoneOut and Primes only. LightTable and RevFile stalled at a later point. They may be a different problem and are kept apart below.

In ZoneOut and Primes the new terminal reached its prompt, which means `User` returned from `TaskWait` and sent its text with `TaskText`. The text then did not reach the command line: either the keys were never queued for the terminal, or they were queued and then dropped or blocked.

## Comparison with the original

The Rust code was compared line by line with the original `TaskExe`, `TaskText`, `TaskMsg`, `JobResScan`, `JobResGet`, `TaskWait`, `PostMsg`, `JobRunOne`, `JobsHndlr`, `PopUp`, `Adam`, `XTalk` (`Kernel/Job.HC`), `SrvTaskCont`, `UserCmdLine`, `User`, `DeathWait`, `TaskEnd` (`Kernel/KTask.HC`), `InputFilterTask`, `ScanMsg`, `GetMsg`, `GetKey` (`Kernel/SerialDev/Message.HC`), `KDInputFilterPutKey` (`Kernel/KeyDev.HC:108`) and `CmdLinePmt` (`Compiler/CMisc.HC:127`).

`kernel/src/job.rs` and `kernel/src/api/jobs.rs` follow the original in the order of the filter ring updates, the job queue locking, the `TASKf_IDLE`, `TASKf_AWAITING_MSG`, `TASKf_FILTER_INPUT` and `TASKf_CMD_LINE_PMT` flags, and the interrupt state around each. Scheduling is cooperative in both (`Kernel/Sched.HC:19`), so the filter task spawned by `TaskText` cannot run before `TaskText` has linked it into the ring and queued the job. No divergence in these two files explains the stall.

These differences were found:

1. **`ScanMsg` does not run the task's jobs (in `kernel/src/kbd.rs`, outside this task's files).** The original `ScanMsg` (`Message.HC:51`) calls `JobsHndlr` when the task is `Fs`, so a `TaskExe`, call or spawn job at the head of a terminal's queue runs before the messages behind it are read. `kbd::scan_msg` returns `MSG_NULL` when the head job is not a message. A terminal waiting at its prompt with such a job at the head would show exactly the stall of ZoneOut and Primes: the prompt, then no key ever read. With a `JOBT_TEXT_INPUT` job, or any code `JobsHndlr` does not run, at the head the original loops in `ScanMsg` with no `Yield` and stops the core, while the Rust kernel stalls only that task.

   No code path queues such a job for a `User` terminal in the suite's tests. The callers of `TaskExe` that target a new task (`Adam/DolDoc/DocCodeTools.HC:445`, `DocMacro.HC:165`, `DocPopUp.HC:6`, `PopUp` in `Job.HC:359`) all target a `SrvCmdLine` servant, whose `SrvTaskCont` runs `JobsHndlr` in the Rust kernel too. `Adam` targets the Adam task, and `JobQue` targets the Seth task (Adam on one core), whose loop runs jobs. `TaskText` queues to the filter task; it would queue to the terminal itself only if the terminal's `next_input_filter_task` were the terminal while its `last_input_filter_task` were not, which no code sets. So the divergence is real, but nothing found so far brings it into play in the stalled tests. The `--exe` mode of the fixture reproduces it directly.
2. **`User` formats its text once, the original twice.** `User` (`KTask.HC:424`) prints `fmt` with `StrPrintJoin` and passes the result to `XTalk` as its format, which prints it again; the Rust `User` formats once. Text with a `%` differs. The suite's texts have no `%`, so this does not explain the stall. It is unchecked on the reference machine and left for later.
3. **A stale ring unlink in `TaskEnd` (same in the original).** An input filter takes itself out of the ring (`Message.HC:30`) and later `TaskEnd` (`KTask.HC:503`, `task::task_end`) unlinks it again through its own old links. If a new filter is linked between the two, for example because the dying filter is `sys_task_being_scrn_updated` and its `TaskEnd` is postponed, the second unlink resets the terminal's links to itself and drops the new filter from the ring. `TaskWait` then returns early and a later `TaskText` spawns a second filter beside the first. The original has the same code, so this would be a timing difference at most.

## Hypotheses still open

- **H1, keys dropped before the prompt.** `TaskWait` in `User` returns as soon as the new terminal is idle with an empty queue. `Refresh` (`Adam/WinMgr.HC:10`) and `Sleep` set `TASKf_IDLE` while they wait, so a terminal still inside `UserStartUp` can look idle. The filter then queues the keys early. If any code between that point and `GetStr` reads messages with a mask that excludes `MSG_KEY_DOWN`, `ScanMsg` throws the keys away. No such reader in the start-up path has been found yet.
- **H2, keys blocked behind a non-message job.** See difference 1. The source gives this hypothesis no trigger in the stalled tests, so it is the least likely of the three, but it is the only one with a known Rust divergence.
- **H3, a broken filter ring.** See difference 3: a text job queued to a filter that is already gone is freed by `enqueue` and lost.

## The fixture

`tools/scripts/test_terminal_stall.HC` repeats what the suite does around a new terminal, in four shapes that cycle: `User` with text and a deadline in place of `DeathWait` (TSFile), `User` then `XTalk` (TSFileChar), `User` with two line ends then `TaskWait` and a key (DoLightTable), and `XTalk` followed by `::/Demo/Graphics/Lines` and a key (TSFileChar with a demo). The text each cycle sends stores the cycle number in a variable of the fixture, so a missed text is detected directly. Every wait has a five-second deadline. A missed deadline logs `ts stall <stage> cycle=<n>` with the terminal's flags, its filter links and its pop-up, and the first 16 waiting jobs (code, message, arguments) of the terminal and of each filter around it, copied with interrupts off. The stage tells which hypothesis applies: no job and no filter points to H1 or H3, a non-message job at the head points to H2, and a filter that keeps its job points to a scheduling problem.

`TermStallExe` tests H2 directly. It starts a terminal, waits for its prompt, queues `TaskExe(t,NULL,text,1<<JOBf_FREE_ON_COMPLETE)` with text that stores `-cycle`, and then sends text with `XTalk` that stores `cycle`. On the original the terminal's `GetKey` reaches `ScanMsg`, whose `JobsHndlr` runs the job, and then the keys follow. The expected Rust result, from the source, is `ts stall exejob` with a `code=2` (`JOBT_EXE_STR`) job at the head of the terminal's queue, then `ts stall text` with the key messages queued behind it. If both machines behave that way, the divergence is proven. It becomes a product fix only once a trace shows such a job at the head of a terminal in a real stall.

`tools/scripts/test_terminal_stall.py` runs it:

```sh
py -I tools/scripts/test_terminal_stall.py [cycles]               # Rust kernel, -accel whpx by default
py -I tools/scripts/test_terminal_stall.py --ref [cycles]         # the reference machine
py -I tools/scripts/test_terminal_stall.py [--ref] --exe [cycles] # H2, default 4 cycles
```

The fixture has not been run yet: the virtual machines are reserved for the validation of issue #28. It is not known whether the fixture compiles on either machine. No kernel trace hook was added: the fixture's queue dump already shows the job at the head.

## Next steps

1. Run `--ref --exe` and then `--exe` on the Rust kernel. The reference must pass; the Rust kernel is expected to log `ts stall exejob` with `code=2` at the head. That proves or disproves difference 1.
2. Run the fixture on the reference machine with `--ref 40`. Every cycle must pass there; a failure there is a fixture error or the original's behaviour.
3. Run it on the Rust kernel with 40 cycles, several times, under `-accel whpx` and once without it. A run without a stall shows the fixture does not reach the trigger; then run the chunks that stalled (`test_kernel_suite.py 0 1 2 4`) with the same diagnostics added to their tests.
4. From the first `ts stall` lines, decide between H1, H2 and H3, and only then change `job.rs`, `api/jobs.rs`, or, with the owner's agreement, `kbd.rs`.
5. Investigate the LightTable and RevFile stalls separately: their text compiled, so they are not the terminal stall described here.
