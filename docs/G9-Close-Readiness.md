# G9: closing phase 5 (open)

This is the record of [issue #18](https://github.com/AMisljenovic/templeos-rs/issues/18) on branch `backlog/g9-close-attempt-1`, based on main `a3e9cd1`. **Phase 5 is not closed.** BattleLines stalls the suite on the current code, and decision I31 exempts only Titanium. #177 owns that stall and is the closure blocker. Every other criterion below is met. The state of the phase is in [Phase-5-Remaining.md](Phase-5-Remaining.md).

## 1. Prerequisites

#13 (G8-baseline), #14 (G8-terminal), #15 (G8-tcg), #16 (G8-lowmem) and #17 (G8-debugkey) were all accepted and closed before this work started. Their evidence is in [G8-Integrated-Results.md](G8-Integrated-Results.md), [G8-Terminal-Stall.md](G8-Terminal-Stall.md), [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md), [G8-Lowmem.md](G8-Lowmem.md) and [G8-Debugkey.md](G8-Debugkey.md).

## 2. Criteria and evidence

| Criterion (#18) | Evidence | Result |
|---|---|---|
| Every non-exempt suite entry finishes or is a one-core skip | #13's acceptance run on `d8ed2c5`: 164 ran, 6 one-core skips, Titanium stalled (I31). Main `a3e9cd1` differs from it in documentation only. A fresh run on `914439c` agrees: 163 ran and 6 skipped (runs `20261209-055846-16356-0` to `20261209-064039-16356-0`, and `20261209-082619-3944-0` for the 16 chunk-0 entries after BattleLines). BattleLines stalled in all three runs on the current code, including the clean-main control `20261209-072942-14368-0`. 5.03 shows the same broad signature (`Exit;` throwing `Compiler`) in only one of five reference runs. The rate differs, and whether the cause is the same is not known (#177). GlblVars throws `Compiler`, a compile rejection identical to 5.03's (`Compiler/PrsVar.HC:247`). The coordinator's disposition on 2026-12-09 counts it as a pass under I31's "as on the reference machine", and the user can still review that decision | **Not met**: BattleLines (#177) |
| Demo/Asm screens reviewed against the reference | Screens of the `d8ed2c5` run beside the retained reference shots, with text comparisons for AsmAndC1, BuzzFizz and MulByHand ([G8-Integrated-Results.md](G8-Integrated-Results.md), "Screens of the acceptance run"). This change touches none of the code those programs reach: it changes the debugger's address checks and refactors compile-error rethrows with the same behaviour | Met; two display-only differences, #170 and #171 |
| Newly found baseline failures have bounded follow-ups | #170 and #171 from the suite; #172 to #176 from the reviews; #177 for BattleLines; a note on #161 | Met |
| `code-review` | Run over the phase 5 delta since the PR #12 review (`40e5748..HEAD`, the phase 5 files). Fixed: `fault2` held a `Vec` across the command line and `Exit`; `ExeFile`'s inverted `Result` chain; the false SAFETY comment of `heaplog`. Given issues: grown-stack bucket size (#173), owned values across HolyC throws (#174), `LIST` rescan (#176), debugger chord decoding (#161) | Met |
| `security-review` | Run over the same delta (`unsafe`, JIT, allocator and interrupt paths). No finding at confidence 8 or more. The one item left open, the stack alignment of the `CallStkGrow` slow path, is sound: the compiler's thunk aligns RSP itself (`holyc/src/run.rs:282-292`, `and rsp,-16`) | Met |
| `simplify` | Applied: `job::rethrow` replaces three drop-then-throw copies, and `ExePrint` delegates to `ExePrint2`. Skipped with reasons: the HeapLog hot-path wrapper (the `GROW_FRAMES` frame budget), the `MultCore` check (a behaviour change), the `Svc` throw sentinel (generated code), the debug-key trace plumbing (development only) | Met |
| `ponytail-audit` | Fixed: the debugger's `rip` line could throw `'BadAddr'` out of the fault entry; `D` and `BptS` read and wrote unchecked addresses; `Da`'s length could wrap. Given issues: `ExePutS` and `ExeFile` do not catch `'Compiler'` and `'Break'` (#172, from `Compiler/CMain.HC:589-601`); the suite runner loses `result.md` on a boot failure (#176); the parser map leak (#174) | Met |
| Phase status updated only with passing evidence | 5.8 and G8-terminal, which #13 and #14 accepted, are ticked in [Implementation-Plan.md](Implementation-Plan.md). 5.9 and phase 5 stay open there, in [RustPort-Plan.md](RustPort-Plan.md), in [Track-G-Tools.md](Track-G-Tools.md) and in "Status" in CLAUDE.md, each naming #177 as the blocker | Met |

## 3. Gates

The gates ran on 2026-12-09 on the code of `914439c` with the `test_kernel.py` change of the PR178 repair, under `TOS_QEMU_ARGS="-accel whpx"` and no other overrides. The unmapped-`rip` debugger entry is run `20261209-084439-3692-0`.

- `cargo fmt --check`, `cargo clippy --all-targets`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `cargo test` (corpus and host differential included): pass.
- `test_kernel.py`: all 15 boots pass, including two new checks:
  - `badaddr:3`, the new `'BadAddr'` throws of `D`, `Da` and `BptS`.
  - A debugger entry whose `rip` is unmapped: a call through an unmapped address, which reaches the prompt and ends with `Exit;`, with no `'BadAddr'` escaping.
- `test_kernel_ref.py`: 52 facts match.
- `test_kernel_diff.py`: 45 programs pass.

Logs: `target/g9/` and the run records under `target/runs/` of the worktree, which are not in git.

The fresh suite runs logged to `target/g9/` of the worktree: `suite-full-914439c/`, `suite-chunk0-rerun/` and `suite-chunk0-tail.log`. The run after BattleLines used a scratch driver around `test_kernel_suite.main`. It turned the entries up to BattleLines into `ts_i++;`, as `tos_suite.chunks` does for entries of other chunks. The driver is not in git.

## 4. Not done

- The fresh run's screens were not compared with the reference again. The screen review is #13's, on `d8ed2c5`.
- No new reference-machine run: the `'BadAddr'` checks replace a fault in Rust code that halted the kernel, and the original's own behaviour there (a fault into its debugger) is not reproduced.
- The q35 TCG and `-m 256` set-ups of `test_kernel.py` ran under WHPX here, as the coordinator's gate list asks; their TCG acceptance is #15's and #16's.
