# P6 acceptance runs

Each row is taken from the run's `run.json` and `serial.log` (WHPX; `-m 1024` for the suite runs). Step names refer to the acceptance driver: `suite<n>` is chunks 0 to 5 at `-smp <n>`, `c0x<n>` is chunk 0 alone at `-smp <n>` after the BattleLines skip, `multicore` is `test_multicore.py 1 2 4`. The heads are pre-rebase commits: `c06f960` is `976fc24` on the merged branch, `c2c26ca` is `0c4eaf0`, `2bd5be9` is `ef46c99`. For the short-check run, `test_kernel_diff.py` itself exited 0 (all programs ok). Rows without a record were pruned by `TOS_RUNS_KEEP`; their outcomes are in the suite tables.

| Run | Head | Dirty | `-smp` | What | Step | Result |
|---|---|---|---|---|---|---|
| `20261209-211341-11692-0` | | | | | suite1 | record pruned (TOS_RUNS_KEEP); outcome in the result tables |
| `20261209-211341-11692-1` | `c06f960` | false | 1 | suite chunk from BlackDiamond | suite1 | timed out (stalled) |
| `20261209-211522-11692-0` | | | | | suite1 | record pruned (TOS_RUNS_KEEP); outcome in the result tables |
| `20261209-211730-11692-0` | | | | | suite1 | record pruned (TOS_RUNS_KEEP); outcome in the result tables |
| `20261209-211924-11692-0` | | | | | suite1 | record pruned (TOS_RUNS_KEEP); outcome in the result tables |
| `20261209-212113-11692-0` | | | | | suite1 | record pruned (TOS_RUNS_KEEP); outcome in the result tables |
| `20261209-214644-26500-0` | `c06f960` | false | 2 | suite chunk from BlackDiamond | suite2 | timed out (stalled) |
| `20261209-214644-26500-1` | `c06f960` | false | 2 | suite chunk from Primes | suite2 | exit 0, 111.7 s, end marker |
| `20261209-214836-26500-0` | `c06f960` | false | 2 | suite chunk from MsgLoop | suite2 | exit 0, 126.8 s, end marker |
| `20261209-215043-26500-0` | `c06f960` | false | 2 | suite chunk from PredatorPrey | suite2 | exit 0, 113.8 s, end marker |
| `20261209-215236-26500-0` | `c06f960` | false | 2 | suite chunk from ScrnDCodes | suite2 | exit 0, 108.8 s, end marker |
| `20261209-215425-26500-0` | `c06f960` | false | 2 | suite chunk from ParenWarn | suite2 | exit 0, 121.0 s, end marker |
| `20261209-221947-5124-0` | `c06f960` | false | 4 | suite chunk from BlackDiamond | suite4 | timed out (stalled) |
| `20261209-221947-5124-1` | `c06f960` | false | 4 | suite chunk from Primes | suite4 | exit 0, 110.8 s, end marker |
| `20261209-222138-5124-0` | `c06f960` | false | 4 | suite chunk from MsgLoop | suite4 | exit 0, 127.0 s, end marker |
| `20261209-222345-5124-0` | `c06f960` | false | 4 | suite chunk from PredatorPrey | suite4 | exit 0, 115.6 s, end marker |
| `20261209-222541-5124-0` | `c06f960` | false | 4 | suite chunk from ScrnDCodes | suite4 | exit 0, 109.9 s, end marker |
| `20261209-222731-5124-0` | `c06f960` | false | 4 | suite chunk from ParenWarn | suite4 | exit 0, 125.9 s, end marker |
| `20261209-232212-23640-0` | `c06f960` | false | 4 | suite chunk from BlackDiamond | c0x4 (first try, stopped at user decision) | stopped by hand |
| `20261209-233719-22896-0` | `c2c26ca` | false | 1 | suite chunk from BlackDiamond | c0x1 | exit 0, 173.9 s, end marker |
| `20261209-234014-4796-0` | `c2c26ca` | false | 2 | suite chunk from BlackDiamond | c0x2 | exit 0, 170.0 s, end marker |
| `20261209-234306-9284-0` | `c2c26ca` | false | 4 | suite chunk from BlackDiamond | c0x4 | exit 0, 177.8 s, end marker |
| `20261209-234929-23968-0` | `2bd5be9` | false | 1 | test_multicore | multicore | exit 0, 174.1 s, end marker |
| `20261209-235318-23968-0` | `2bd5be9` | false | 2 | test_multicore | multicore | exit 0, 77.9 s, end marker |
| `20261209-235529-23968-0` | `2bd5be9` | false | 4 | test_multicore | multicore | exit 0, 79.2 s, end marker |
| `20261209-235906-25088-0` | `57b8ca2` | false | 1 | diff programs | short check: test_kernel_diff.py | exit 1, 52.1 s |
