# Development workflow measurements

Measured on Windows on 2026-12-12 against `16563b6c`. The [command reference](Commands.md#focused-checks) describes the edit, feature and final checks. Use the final list for PR acceptance.

## Test selection

The table counts distinct commands from the selector's `gates()` function. The CLI appends the same documentation check to both lists. The scheduler example uses the paths from `git diff --name-only d5e0e0b7^ d5e0e0b7`. The other rows isolate individual edits. Both selectors read the same current scripts.

| Input | Before | After |
|---|---:|---:|
| Scheduler change including kernel and host code | 46 | 8 |
| AD6 scheduler entry point alone | 40 | 2 |
| AD6 shared common module | 40 | 40 |
| AD11 window driver entry and description only | 11 | 1 |

For the scheduler change, the eight commands cover formatting, host lint and tests, kernel lint, all three kernel gates and the scheduler scenario. The scheduler fixture alone selects formatting and its scenario. Shared inputs still reach indirect users. Counts describe selected work, not elapsed time. The selector tests cover ambiguous fixture tables and changes to imported code.

The selected scheduler command took 29.0 seconds including the fixture build. Its recorded boot took 24.4 seconds. It passed all 365 cancellation cycles. The longest peer round trip was 10.01 ms and the longest cancellation cleanup was 2.457 ms, each below the unchanged 50 ms bound.

## GUI completion

The window test ran at 1280×800 and 1920×1080 with WHPX on the same checkout before and after the edit. In both versions the ordered events, geometry, input behavior, pointer shapes, font handling and final image hashes passed. The initial run compiled dependencies. To isolate waiting, the table measures from creation of each Windows `serial.log` to `result.ended` in its sibling `run.json`. This includes firmware, guest execution, screenshot and shutdown. The interval excludes compilation and preparation of the image.

| Window scenario | Before | After |
|---|---:|---:|
| 1280×800 | 132.2 s | 64.5 s |
| 1920×1080 with fallback fonts | 132.2 s | 64.3 s |
| Both boots | 264.4 s | 128.8 s |

The two boots took **51.3% less time** by this measure. Their recorded durations including setup were 164.1 and 133.7 seconds before, 66.1 and 65.8 after. The complete commands took 300.6 and 134.7 seconds respectively. A cold first build accounts for some of that larger difference.

Both USB boots passed in 84.9 and 81.4 seconds including setup, below their 140-second guest deadlines. The shell's two desktop boots passed in 100.4 and 97.9 seconds with 150-second deadlines. The complete shell command took 273.2 seconds including installation and compilation. The second boot verified the first boot's installations. These are individual observations. The machine can also be running other VMs. No overall project speedup is inferred.

The runner waits for input delivery, the scenario's exact final line and a later complete screen hash. The test still compares the captured pixels to the logged hash. The runner records `finish_after` for replay. A missing final frame fails, and scenarios without a completion marker retain their previous behavior. Do not opt a sustained observation test into early completion.

## Build isolation

Cargo already reuses dependencies in the checkout. The full kernel test also keeps the ordinary build's bytes for its own machine matrix. A newly started process consults Cargo again. Each injected fault gets its own build. This avoids relying on a mutable EFI file from a different worktree or a previous run. The host tests replace the output between two simulated boots and check the original executable and map, then change the fault setting, source diff and untracked inputs to verify rebuilding.

The WHPX smoke command passed in 43.7 seconds. The complete matrix passed in 519.3 seconds. These commands cover different cases. The matrix invoked Cargo seven times instead of fifteen. All six fault binaries were distinct. All nine ordinary EFI files matched the same SHA-256 digest, `f3a02c6d7d07468213b3a364e5d8861a0fed83239f3b56774953a7268e939301`. Eight records named the first ordinary run as their source. All fifteen recorded digests matched their files.

To isolate the build saving, four trials each staged nine warm debug builds into fresh temporary directories with the same source, toolchain and environment. The order was ordinary, reused, reused, ordinary. Each call to `run_kernel.build_kernel` used either `batch=None` or one dictionary shared only within its trial. The ordinary trials took 5.274 and 4.361 seconds, the reuse trials 2.235 and 2.367 seconds. All 36 EFI digests matched. The mean saving was 2.52 seconds for nine preparations, excluding VM execution. This small saving does not justify sharing writable build directories between worktrees.

Kernel Clippy passed. The runner's 38 host tests and six recovery tests passed. The reference comparison matched 54 facts in 37.9 seconds and the differential check passed 47 programs in 43.4 seconds. The selector self-test and documentation check passed.

To reproduce, use a worktree with the extracted source and reference image as described in the [development recipe](AD3-Development-Recipe.md). Run `py -I tools/scripts/gate_overlap.py --test`, then the window, USB and shell commands in [Commands](Commands.md). Record the exit status of each driver. Run the smoke and full kernel commands separately. Count `build.reused_from` in the full run's manifests and compare the ordinary kernel digests. Preserve the manifests before older runs expire. A successful QEMU exit alone is insufficient evidence.
