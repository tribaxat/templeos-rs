# G9: closing phase 5

This is the closing record of [issue #18](https://github.com/AMisljenovic/templeos-rs/issues/18). Phase 5 closed on 2026-12-09, on clean main `01ac06b`. The review fixes merged as PR #178, the XCaliber runner fix as PR #182, and the BattleLines fix (I44) as PR #183. The weak points phase 6 inherits are in [Phase-5-Remaining.md](Phase-5-Remaining.md).

## 1. Prerequisites

#13 (G8-baseline), #14 (G8-terminal), #15 (G8-tcg), #16 (G8-lowmem) and #17 (G8-debugkey) were all accepted and closed before this work started. Their evidence is in [G8-Integrated-Results.md](G8-Integrated-Results.md), [G8-Terminal-Stall.md](G8-Terminal-Stall.md), [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md), [G8-Lowmem.md](G8-Lowmem.md) and [G8-Debugkey.md](G8-Debugkey.md).

## 2. Criteria and evidence

| Criterion (#18) | Evidence | Result |
|---|---|---|
| Every non-exempt suite entry finishes or is a one-core skip | **Closing suite** on clean main `01ac06b` (`source.dirty` false, WHPX, 1024 MiB, one core, `KERNEL_TRACE`, `TOS_RUNS_KEEP=1000`, nothing else running), one boot per chunk. Chunks 1 to 6 come from the full run of 15:03 to 15:46 UTC: `20261209-163638-3432-0`, `-163810-3432-0`, `-164008-3432-0`, `-164156-3432-0`, `-164337-3432-0`, `-164529-3432-0`. That run's chunk 0, `20261209-160334-3432-0`, failed before any test: the typed `#include` threw `Compiler` before the suite loaded, typed during the focus changes of `StartUpTasks` (#184). It was replaced by the separate boot `20261209-164652-15296-0`, run on the same tree and settings and accepted by the coordinator. Result: 171 of 171 ran or were skipped on one core. 165 ran, BattleLines, XCaliber and Titanium among them; 6 were skipped. No entry stalled, faulted or panicked. Earlier runs on `914439c`, `a3e9cd1` and `3073250` stalled in BattleLines. The cause was a port-side bug: `Refresh`'s uninitialised `old_full_refresh` (`Adam/WinMgr.HC`) cleared the terminal's `DOCF_DO_FULL_REFRESH`, where 5.03 keeps it set. I44 patches it. The fixture stalls 1 in 56 fresh boots after the patch against 11 in 15 before, and 5.03 stalls 0 in 45. The residual cause is unresolved (#177). GlblVars throws `Compiler`, a compile rejection identical to 5.03's (`Compiler/PrsVar.HC:247`). The coordinator's disposition on 2026-12-09 counts it as a pass under I31's "as on the reference machine", and the user can still review that decision | Met |
| Demo/Asm screens reviewed against the reference | Screens of the `d8ed2c5` run beside the retained reference shots, with text comparisons for AsmAndC1, BuzzFizz and MulByHand ([G8-Integrated-Results.md](G8-Integrated-Results.md), "Screens of the acceptance run"). This change touches none of the code those programs reach: it changes the debugger's address checks and refactors compile-error rethrows with the same behaviour | Met; two display-only differences, #170 and #171 |
| Newly found baseline failures have bounded follow-ups | #170 and #171 from the suite; #172 to #176 from the reviews; #177 for the residual BattleLines stall; #179 for XCaliber (fixed); #184 for the failed chunk start; a note on #161 | Met |
| `code-review` | Run over the phase 5 delta since the PR #12 review (`40e5748..HEAD`, the phase 5 files). Fixed: `fault2` held a `Vec` across the command line and `Exit`; `ExeFile`'s inverted `Result` chain; the false SAFETY comment of `heaplog`. Given issues: grown-stack bucket size (#173), owned values across HolyC throws (#174), `LIST` rescan (#176), debugger chord decoding (#161) | Met |
| `security-review` | Run over the same delta (`unsafe`, JIT, allocator and interrupt paths). No finding at confidence 8 or more. The one item left open, the stack alignment of the `CallStkGrow` slow path, is sound: the compiler's thunk aligns RSP itself (`holyc/src/run.rs:282-292`, `and rsp,-16`) | Met |
| `simplify` | Applied: `job::rethrow` replaces three drop-then-throw copies, and `ExePrint` delegates to `ExePrint2`. Skipped with reasons: the HeapLog hot-path wrapper (the `GROW_FRAMES` frame budget), the `MultCore` check (a behaviour change), the `Svc` throw sentinel (generated code), the debug-key trace plumbing (development only) | Met |
| `ponytail-audit` | Fixed: the debugger's `rip` line could throw `'BadAddr'` out of the fault entry; `D` and `BptS` read and wrote unchecked addresses; `Da`'s length could wrap. Given issues: `ExePutS` and `ExeFile` do not catch `'Compiler'` and `'Break'` (#172, from `Compiler/CMain.HC:589-601`); the suite runner loses `result.md` on a boot failure (#176); the parser map leak (#174) | Met |
| Phase status updated only with passing evidence | 5.8, 5.9 and the phase's "Done when" are ticked or marked met in [Implementation-Plan.md](Implementation-Plan.md), citing the closing suite. Phase 5 is marked done in [RustPort-Plan.md](RustPort-Plan.md), [Track-G-Tools.md](Track-G-Tools.md) and "Status" in CLAUDE.md | Met |

## 3. Gates

The gates ran on 2026-12-09 on the code of `914439c` with the `test_kernel.py` change of the PR178 repair, under `TOS_QEMU_ARGS="-accel whpx"` and no other overrides. The unmapped-`rip` debugger entry is run `20261209-084439-3692-0`.

- `cargo fmt --check`, `cargo clippy --all-targets`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `cargo test` (corpus and host differential included): pass.
- `test_kernel.py`: all 15 boots pass, including two new checks:
  - `badaddr:3`, the new `'BadAddr'` throws of `D`, `Da` and `BptS`.
  - A debugger entry whose `rip` is unmapped: a call through an unmapped address, which reaches the prompt and ends with `Exit;`, with no `'BadAddr'` escaping.
- `test_kernel_ref.py`: 52 facts match.
- `test_kernel_diff.py`: 45 programs pass.

Logs: `target/g9/` and the run records under `target/runs/` of the worktree, which are not in git.

The closing suite's files are in `target/g9/suite-final4-01ac06b/` of the worktree. That directory holds `runs/<id>/run.json` and `serial.log` for all eight boots, the replacement chunk 0 among them, plus the chunk logs, `result.md` and the screens. Earlier suite runs that did not close the phase are kept beside it as `suite-full-914439c/`, `suite-final2-d53121e/` and `suite-final3-3073250/`.

## 4. Not done

- The closing suite's screens were not compared with the reference again. The screen review is #13's, on `d8ed2c5`.
- No new reference-machine run: the `'BadAddr'` checks replace a fault in Rust code that halted the kernel, and the original's own behaviour there (a fault into its debugger) is not reproduced.
- The q35 TCG and `-m 256` set-ups of `test_kernel.py` ran under WHPX here, as the coordinator's gate list asks; their TCG acceptance is #15's and #16's.
