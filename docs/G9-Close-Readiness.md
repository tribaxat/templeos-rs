# G9 closure readiness

Preparation for [issue #18](https://github.com/AMisljenovic/templeos-rs/issues/18) (G9-close), written 2026-12-08 on `origin/main` `b1cd65a`. **No VM, QEMU, reference machine, cargo build or review skill ran for this document.** It maps each phase 5 closure criterion to the source, runner and artifact that must prove it, and lists the source mechanisms a closing review must check. It is not a final audit, does not close G9, and changes no phase status.

## 1. Sources and what was read

- Acceptance: [Track-G-Tools.md](Track-G-Tools.md) sections 1, 6 (G8, G9) and 8; [Phase-5-Remaining.md](Phase-5-Remaining.md) sections 1 to 4; decisions I30, I31, I33, I34 and I37 in section 10 of [RustPort-Plan.md](RustPort-Plan.md); the phase 5 row "`Demo/Asm/*` run; every `OSTestSuite` test runs to its end on one core, Titanium aside (I31)" of the same plan; item 5.8 of [Implementation-Plan.md](Implementation-Plan.md); issue #18's acceptance list.
- Merged scope: PR #9 (5.1, the suite runner), PR #10 (5.3, the unassembler), PR #12 (5.2 to 5.7 and the profiler call, merge `40e5748`), PR #70 ([G8-Baseline-Preparation.md](G8-Baseline-Preparation.md)), PR #86 (G8-tcg, closes #15).
- Source read for this document: the files cited in sections 5 and 6, at `b1cd65a`, and the original lines cited there under `C:/Projects/TempleOS/extracted/TempleOS`.
- **Claims, not evidence.** PR bodies and `Phase-5-Remaining.md` report results (for example "`security-review` reported nothing", "`test_kernel_diff.py` passes all 45 programs"). This document repeats them only as reported claims. No log, screen or `result.md` of any run was read.

## 2. Dependency checkpoint (#13 to #17)

G9 closure needs the merged, accepted outcome of each prerequisite. State observed on GitHub on 2026-12-08:

| Issue | Accepted scope | Merged so far | Missing outcome that gates G9 |
|---|---|---|---|
| #13 G8-baseline | Fresh suite baseline, per-test table, screen review | PR #70: inventory of 171 IDs, chunks, skips, evidence checklist | The fresh Rust and reference suite runs, the adjudicated table, the Demo/Asm screen review |
| #14 G8-terminal | Cause and repair of the stall in a new terminal | None (PR #87 open, preparation, nothing ran) | A demonstrated cause, a fix or an accepted bound, and a suite run without the stall |
| #15 G8-tcg | q35 TCG boot regression | PR #86 merged, issue closed; I37 | None for G9, beyond running the gates on the final head |
| #16 G8-lowmem | The `-m 256` set-up | None (PR #94 open, diagnostics only) | `test_kernel.py`'s `-m 256` set-up passing on the final head, or an accepted, recorded limit |
| #17 G8-debugkey | `<CTRL-ALT-d>` leaves its `d` | None (PR #93 open, probe not run) | The reference machine's behaviour, and a fix only if it differs |

**VM checkpoint.** #14 holds the serialized VM lease. Every VM step of section 4 waits for that lease and for the isolation contract of the merged harness. Resume G9 in this thread after #13, #14, #16 and #17 have merged acceptance PRs: rebase, reread their outcomes, then run section 4.

## 3. Criterion to evidence map

"Available" means evidence that a later reviewer can read today. None of the runtime evidence below is available.

| Criterion (source) | Proven by | Oracle | Available |
|---|---|---|---|
| Every non-exempt suite test runs to its end (I31; Track G section 1; issue #18 item 1) | `py -I tools/scripts/test_kernel_suite.py`: chunk logs, `target/suite/result.md` | `tos_suite.py` run of the same chunks; the adjudication rules of [G8-Baseline-Preparation.md](G8-Baseline-Preparation.md), "Classification contract" | No. Historical totals 110 and 121 of 171 predate the PR #12 fixes |
| One-core skips are only IDs 29 to 33 and 162 (`Misc/OSTestSuite.HC:1559-1564`, `:1697`) | Same run, with a one-core configuration that is recorded | The `mp_cnt>1` guards in the original source | No |
| Titanium (ID 12) may stall (I31) | Chunk 6 log and screen | Reference stall in [OSTestSuite-Reference.md](OSTestSuite-Reference.md) (2026-12-06, a historical claim) | Reference claim only |
| `Demo/Asm/*` run, eight programs (plan phase 5 row; IDs 146 to 153) | Chunk 5 log and `shots/chunk5/` | Reference screens from `tos_suite.py`; the expectations listed in G8-Baseline-Preparation.md | No |
| Screens reviewed beside the reference (I31; issue #18 item 1) | `target/suite/shots/` beside `<workdir>/shots/` | Review by eye, recorded per test with reviewer and date | No |
| Newly found baseline failures resolved by bounded follow-ups (issue #18 item 2) | Follow-up issues, each with a merged PR or a decision | Clean-main and WHPX reproduction before blame (CLAUDE.md, "Testing") | No: depends on #13's table |
| Profiler call works (G8; `Kernel/KInts.HC:37-41`) | `test_kernel.py` jobs boot, line `profiler:1` (`tools/scripts/test_jobs.HC:100-109`) | Fixed expected line | Reported in PR #12 |
| Debugger, breakpoint, single step (G5, G6) | `test_kernel.py` debugger boot, `DBG_KEYS` (`tools/scripts/test_kernel.py:44-52`) | Fixed expected lines, ending with `sq=9` | Reported in PR #12 |
| Integration gates on the final head (CLAUDE.md, "Definition of done") | `test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`, `test_power.py` (because `kernel/src/acpi` changed after `40e5748`), cargo gates, `cargo test -p holyc --test diff` | Each script's own checks; `test_kernel_ref.py` against `probes/CpuState.HC` | No |
| `code-review` over the phase (G9; issue #18 item 3) | A review run on the final diff from the phase 5 base to the final head | Findings fixed, HolyC claims checked on the reference machine | Reported for the PR #12 tree only; #86 and later kernel changes are not covered |
| `security-review` (G9) | Same diff; required because `unsafe` code and the JIT changed (`cpu.rs`, `task.rs`, `api/dbg.rs`, `holyc` back end) | Findings fixed or recorded | Reported "nothing" for the PR #12 tree only |
| `simplify` and `ponytail-audit` (G9) | Runs on the final diff | Findings applied or recorded | No: never run (`Phase-5-Remaining.md`, section 3) |
| Status updates only with passing evidence (issue #18 items 3, 4) | Ticks of 5.8 and phase 5; `Phase-5-Remaining.md` rewritten as the weak points phase 6 inherits; "Status" in CLAUDE.md | The evidence rows above | Not yet allowed |

## 4. Final gate order and artifacts

Run in this order on the final head, after the section 2 checkpoint. Clear `TOS_TEST_HC`, `TOS_IMAGE`, `TOS_QEMU_ARGS`, `KERNEL_TRACE` and `KERNEL_FAULT` before each scenario, and record the values each one used.

1. Record the base and head SHAs, the dirty state, and the toolchain, QEMU and firmware versions.
2. `cargo fmt --check`, `cargo clippy --all-targets`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `cargo test`, `cargo test -p holyc --test diff`. Keep the console output.
3. `py -I tools/scripts/test_kernel.py`, `py -I tools/scripts/test_kernel_ref.py`, `py -I tools/scripts/test_kernel_diff.py`, `py -I tools/scripts/test_power.py`. Keep each `target/runs/<id>/run.json` and `serial.log`. A failure is rerun on clean `main` and under `-accel whpx` before it is blamed; no timeout is loosened.
4. The reference suite: `TOS_QEMU_ARGS="-accel whpx -m 1024" py -I tools/scripts/tos_suite.py <workdir>`, then the Rust suite: `py -I tools/scripts/test_kernel_suite.py`. Use the memory and core settings that #13 fixes for both runs. Archive `result.md`, the `chunk*.log`, `.out` and `.err` files, and both `shots/` trees under one attempt name before any rerun.
5. The adjudicated 171-row table and the screen review, by #13's contract. Demo/Asm IDs 146 to 153 are reviewed one by one.
6. `code-review`, then `security-review`, then `simplify`, then `ponytail-audit`, all on the diff from the phase 5 base to the final head. After any fix, rerun steps 2 and 3. Rerun step 4 too when the fix touches the kernel, the compiler or the harness.
7. Documentation: tick 5.8 and phase 5, rewrite `Phase-5-Remaining.md`, update "Status" in CLAUDE.md, and add the Rust result to [OSTestSuite-Reference.md](OSTestSuite-Reference.md).

## 5. Source mechanisms for the closing review

Each row is a mechanism that phase 5 added or changed, with the smallest check that covers it. These checks narrow `code-review` and `security-review`. They do not replace them.

| Mechanism | Source | Minimum validation |
|---|---|---|
| Debugger entry: `INT I_DBG`, `#BP` and `#DB` always enter; other exceptions enter only when `rip` is outside the kernel image and no dump is running; a divide fault throws | `kernel/src/cpu.rs:134-145`, `:161-165`, `:214` | The six fault builds and the debugger boot of `test_kernel.py`. Review: a `#BP` or `#DB` in Rust code also enters `debug`, by design (`cpu.rs:139`) |
| Owned values across HolyC calls and throws | `kernel/src/api/dbg.rs:752`, `:770`, `:779`; `kernel/src/api/strs.rs:169-173`; `kernel/src/api/desk.rs:265` | Check each `api/*` function that phase 5 added for a `Vec`, `Box` or `String` alive across `hc::`, `hc_bool`, `PutS` or a non-returning call. One case is found: CF1 below |
| The debugger's command line catches throws, so it does not unwind `fault2` | `kernel/src/api/dbg.rs:680-684`; `kernel/src/job.rs:15-21`; `kernel/src/task.rs:1169` | A throw typed at the debugger prompt. It is not in `DBG_KEYS`; add it only if review finds the path unproven |
| `Exit` in the debugger sets `TASKf_KILL_AFTER_DBG`, resumes, and then ends the task from `fault2` | `kernel/src/api.rs:398-410`; `kernel/src/api/dbg.rs:778-780`; `kernel/src/task.rs:880` | Covered by `DBG_KEYS` (`Exit;`, then `Exit Dbg`) |
| Breakpoint bytes leave the code on a task switch and return on resume | `kernel/src/task.rs:78-102`; `kernel/src/api/dbg.rs:742`, `:784` | Covered by `DBG_KEYS` (`B(&Sq)`, `S;`, `G2;`, `sq=9`) |
| Profiler call from the timer interrupt, with interrupts off; a fault in it enters the debugger from interrupt context (Track G section 8) | `kernel/src/task.rs:233-236`; original `Kernel/KInts.HC:37-41` | `profiler:1` in the jobs boot. The suite's Prof entry, which runs `Adam/Opt/Utils/Profiler.HC` |
| Debugger input: `kbd.scan_code` cleared on entry, `fp_getstr2` NULL for the raw line | `kernel/src/api/dbg.rs:660-666`; original `Kernel/KDbg.HC:551` | Owned by #17. Do not duplicate it here |
| Text sent to a new terminal | `kernel/src/job.rs:117` (`task_text`) | Owned by #14. Do not duplicate it here |
| `CallStkGrow` on a second stack; a throw leaves that stack in `Fs->stk`, as in the original | `kernel/src/task.rs` `call_stk_grow`, `call_stk_grow_fast` | `grow`, `grow3`, `stkabi` and `stkspan` in the jobs boot; the suite's StkGrow entry |
| `Cmp` compiles with `just_load`, so no `#exe{}` block runs; `text` is dropped before the print | `kernel/src/api/cmp.rs:481-499`; `kernel/src/hc.rs:110-117`; `holyc/src/prs.rs:96-98` | `cmp:0 1` in the jobs boot |
| Stack pages apart from JIT code (I37) | `kernel/src/task.rs` stack allocation, PR #86 | `stackpages:1 1` and `stackbounds:2`; the q35 TCG set-up of `test_kernel.py` |

## 6. Accepted limitations kept as they are

These are not new requirements and do not block closure. The rewritten `Phase-5-Remaining.md` carries them into phase 6:

- I30: `Cmp` writes no `.BIN` file; `Load` without `LDF_JUST_LOAD` traps.
- I31: Titanium may stall; screens are reviewed by eye, with no pixel comparison.
- I33: one line-table entry per statement, coarser than the original's.
- I34: an exception thrown in Rust code that nobody catches panics and halts; `Fs->dbg_task` (`EXT_DBG_RESUME`) is ignored.
- `PassTrace` keeps its value and shows nothing; `ScrnCast` keeps no sound log; 16- and 32-bit unassembly is unchecked.
- I32 and phase 7: files written at run time are lost at power-off.

## 7. Candidate follow-ups for the coordinator

Only source-backed findings. Nothing here was filed or fixed.

| ID | Finding | Evidence | Impact | Smallest fix | Validation |
|---|---|---|---|---|---|
| CF1 | `fault2` keeps the `Vec` `t` alive until the end of its scope. That scope includes `fault3`, which runs the HolyC command line, and `super::Exit()`, which never returns when `Exit;` was typed. This breaks the CLAUDE.md rule on owned values across HolyC calls. | `kernel/src/api/dbg.rs:752` (`let mut t`), `:770` (`fault3`), `:779` (`super::Exit()`); `kernel/src/api.rs:409` (`task::exit()`); `kernel/src/task.rs:880` (`-> !`) | One heap allocation leaks each time a debugger session ends its task. Throws inside are caught at `dbg.rs:680`, so nothing unwinds wrongly. Low severity | Put `t` in a block that ends after `puts(&t)` | The `DBG_KEYS` boot of `test_kernel.py`; the kernel clippy |

`puts` (`kernel/src/api/strs.rs:169-173`) also keeps a `Vec` across `PutS`, which can call HolyC key devices (`kernel/src/api/desk.rs:265`). That code is from phase 4, and no throw from a `put_s` callback is known, so this is a review item for `code-review`, not a finding.

## 8. Not done here

- No suite, gate, screen review, `code-review`, `security-review`, `simplify` or `ponytail-audit` ran for this document.
- No phase status, `Phase-5-Remaining.md` or plan tick changed. #14 owns `Phase-5-Remaining.md` while its work runs.
- No diagnosis that #13, #14, #16 or #17 own is repeated here.
