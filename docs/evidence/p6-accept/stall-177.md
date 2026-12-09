# BattleLines stalls during P6 acceptance (#177)

In the first suite runs of the P6 acceptance, every fresh boot of chunk 0 stalled in BattleLines. The runs were at head `c06f960`, which is main `23cd3de` (PR191 and #198) plus a runner-only change to the suite marker. They used WHPX, `-m 1024` and `KERNEL_TRACE`.

| Run | `-smp` | Result |
|---|---|---|
| `20261209-211341-11692-1` | 1 | `throw Compiler` after the second `shot BattleLines`; QEMU stopped at the runner budget (about 1980 s) |
| `20261209-214644-26500-0` | 2 | the same |
| `20261209-221947-5124-0` | 4 | the same |
| `20261209-232212-23640-0` | 4 | `throw Compiler` after the second `shot BattleLines`; stopped by hand about 30 minutes in |

Runs 1 to 3 ran beside a second suite chunk (`TOS_SUITE_JOBS=2`); run 4 ran alone. The screen before `DeathWait(&task,TRUE)` shows #177's signature: the cursor is on the `0.000000s` line, one line above the `B:/Home>` prompt, so the suite's `Exit;` lands in the answer line.

Before PR191, after the I44 patch, the `--battle` fixture stalled in 1 of 56 fresh boots, and the closing suite on `01ac06b` passed BattleLines. After PR191, chunk 0 stalled in 4 of 4 fresh boots. The two rates come from different harnesses (the fixture and the full chunk 0), so the comparison suggests a regression but does not prove one. Neither harness was rerun on pre-PR191 code: the user stopped that comparison for #21. On 2026-12-09 the user decided that BattleLines no longer gates the suite (decision I53). The rates and run ids are also in the comment on #177.
