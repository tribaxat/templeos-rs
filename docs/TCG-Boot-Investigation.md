# TCG boot investigation (#15)

Investigation and fix for [issue #15](https://github.com/AMisljenovic/templeos-rs/issues/15), 2026-12-08. Final gate results are recorded below.

## Cause and fix

The compiler allocation changes in `9dfc812` exposed a pre-existing allocation boundary problem: stacks and generated code could occupy the same hardware page. The original heap's "pages" are **512-byte blocks**, not 4 KiB hardware pages (`Kernel/KernelA.HH:2832`, `MEM_PAG_BITS=9`; `Kernel/Mem/MemPag.HC:1-75`). The regression is not the execution cost of line-table markers or debugger/profiler checks.

A diagnostic main build with `KERNEL_TRACE=1` and stack-address logging recorded:

```text
fun 7d9bec78 BptS
fun 7d97e280 DbgMode
stack Window Mgr base=7d97e640 top=7d9bea00
```

Both boundary pages of the live stack therefore contained generated code. A diagnostic change that moved the initial RSP down one page restored the first prompt to **23.498 seconds**, with the current compiler, debugger, profiler and line tables intact. This was an isolation experiment, not the shipped fix.

QEMU system emulation checks writes to pages containing translated code through its software MMU ([QEMU translator internals](https://www.qemu.org/docs/master/devel/tcg.html#self-modifying-code-and-translated-code-invalidation)). Stack pushes and local-variable stores then take the code-page write path even though the guest is not intentionally modifying instructions. Monitor invalidation counters stayed flat during sampled redraws: this evidence establishes page sharing and its performance consequence, not a count of actual instruction invalidations per push.

`task::stk_new`, shared by initial stacks and `CallStkGrow`, now page-aligns the record and rounds its reserved extent to whole hardware pages. The record and the entire usable stack belong to the same allocation; neither edge can share a page with a different JIT allocation. No executable-page permissions, calling conventions, debugger features or timer behavior change. No faulting guard page is introduced.

`TaskStkNew` originally reports `MSize(record)-offset(stk_base)` (`Kernel/KTask.HC:100-106`). For an aligned allocation `MSize` describes the underlying block, including alignment slack, so using it from the aligned address would overstate the safe span (`Kernel/Mem/MAllocFree.HC:257-261,336-350,423-444`). The fix reports the explicitly reserved span after the record: default **0x40FE8**, versus the historical **0x403C0**. Keeping the incidental old capacity would require duplicating allocator bucket rules or making a throwaway allocation just to discover its size. The reference gate documents this intentional difference (decision I37); timeout bounds are unchanged.

`Free` follows the existing aligned-allocation offset header, and task teardown releases the heap's underlying blocks; neither derives an allocation length from `stk_size`. `UnusedStk`, debugger address checks and stack walks still use the record's actual usable interval. The existing power-of-two heap buckets make a default stack's backing block about **513 KiB rather than 257 KiB**; this memory cost is accepted instead of broadening the change into an allocator rewrite.

The offset-header calculation is performed directly after `mem::malloc`, following `MAllocAligned` (`MAllocFree.HC:423-432`). Calling the generic aligned-allocation helper added enough Rust frames to exhaust the existing 0x800-byte `CallStkGrow` threshold: the first implementation failed `Rec(100000)` with `Bad Free` under both TCG and WHPX, while clean main passed the WHPX control. Inlining only this calculation removes those extra frames and preserves the caller's growth threshold; the repaired WHPX jobs control passes. The existing page allocator also rounds 512-byte blocks into power-of-two buckets and does not provide an exact 4 KiB-aligned allocation path.

## Controlled inputs

- Historical baseline: `4267ed2`; initial main: `29449daac9a25b6de1e0ef5e06ad8adfe67e89e0`; final clean main and fix base: `ba282b92e88069ca567b8d2cbda4886196054a09`.
- Windows host, Rust `1.100.1 (20ddd0171 2026-11-25)`, QEMU `11.1.0 (v11.1.0-12130-ge470268ff4)`.
- Default debug kernel build (only `holyc` has opt-level 2), 2048 MiB, OVMF, `-machine q35`, no accelerator.
- Both checkouts use their own `target/esp`. The historical checkout is disposable and nested under this worktree's ignored `target/tcg/baseline`.
- Identical RAM-disk image, SHA-256 `d9b932ca33d573fbe09db78a87107e2ef093165511b416b63d7a9afe28e0a60a`. Firmware variable storage is refreshed by the unchanged runner on each boot.
- Uncommitted `target/tcg/measure.py` wraps the checkout's own `run_kernel.run`, timestamps serial milestones every 0.2 seconds, and samples QEMU monitor registers every five seconds. Times start at QEMU launch, excluding compilation. Timing-only runs stop at the first prompt; they do not substitute for the full gate's keyboard checks.
- Final comparisons use marked timing windows with other workers asked to hold cargo and QEMU. Reported violations are excluded below; unmarked initial observations are supporting evidence only.

## Timings (seconds from QEMU launch)

Final source, no diagnostic instrumentation. `Adam complete` is the first menu read in `DocTermNew` after `MakeAdam`, described below; core duration is that timestamp minus `Adam start`.

| Revision / run | Compiler ready / Adam start | Adam complete | Core duration | Home start | First prompt |
|---|---:|---:|---:|---:|---:|
| 4267ed2 q35 | 7.064 | 9.762 | 2.698 | 10.578 | 18.237 |
| ba282b9 q35 | 6.876 | 10.193 | 3.317 | 59.365 | 176.804 |
| Fixed q35 | 5.862 | 9.183 | 3.321 | 9.800 | 19.471 |
| ba282b9 WHPX | 9.252 | 9.667 | 0.415 | 9.667 | 9.875 |
| Fixed WHPX | 9.059 | 9.474 | 0.415 | 9.681 | 9.681 |

Timing windows on 2026-12-08, UTC:

- Historical q35: 02:05:05 to 02:05:24.027 (marker start and result-file timestamp).
- Final clean-main q35: 2026-12-08T02:11:24.738639+00:00 to 2026-12-08T02:14:22.831473+00:00 (wrapper timestamps).
- Fixed q35: 02:02:58 to 02:03:19.192 (runner manifest).
- Clean-main WHPX: approximately 02:02:38 to 02:02:49; fixed WHPX: approximately 02:04:19 to 02:04:30 (runner manifests).

Two main samples are **excluded from the quiet comparison**: the 186.210-second run overlapped reported cargo activity from 01:59:11 until before 02:01:56; the 178.425-second repeat (02:06:38.800730 to 02:09:38.591809) overlapped a reviewer run at 02:06:56.915 to 02:08:31.569. Those results are retained locally but are not treated as uncontended measurements. No contention was reported in the final comparison windows above.

Initial, uncoordinated observations: 4267ed2 q35 prompts at 25.805 and 21.465 seconds; 29449da at 181.173 and 212.725; 7b8cfd9 (unassembler only, before 9dfc812) at 18.052. The second historical wrapper captured the prompt then encountered a broken pipe after `quit`; the final wrapper suppresses automatic typing. These observations locate the regression but do not replace the final comparison.

## Isolation evidence

- The regression reproduces between `7b8cfd9` and `9dfc812`. Core Adam compilation remains approximately three seconds; the large delay is after it.
- Monitor RIPs mapped through each build's `target/kernel.map` primarily sample `console::gr_update` and its Rust iterator helpers during the delay.
- Temporary frame instrumentation: a full 38,400-group redraw takes about 0.7 seconds on 4267ed2 and 50 seconds on main. Subsequent similar redraws take about 0.7 and 38 seconds respectively. Geometry is unchanged: scale 1, stride 1280, framebuffer `0x80000000`.
- The cost is roughly uniform across the frame (about 5.8 seconds per 4,096 groups in one diagnostic run), not confined to one buffer page.
- Bypassing breakpoint bookkeeping and profiler dispatch did not remove the delay (Home start 63.551 seconds). Disabling interrupts just during a diagnostic redraw also left a roughly 50-second frame.
- Suppressing line-table publication did not remove the delay (Home start 64.563 seconds); suppressing statement-marker generation alone did not either (56.959 seconds).
- Bypassing the constant-left code-generation optimization still produced a 50.9-second full redraw. The historical code generator with minimal compatibility glue was also slow (Home start 58.154 seconds).
- Reverting legacy VGA aliases to null did not remove the delay (Home start 60.550 seconds).
- The historical kernel with the current HolyC compiler reproduces the slowdown (52.1-second full redraw, Home start 66.590 seconds).
- Historical symbol-publication code with current code generation did not restore baseline timing (Home start 47.890 seconds).
- The current renderer called before compiler initialization draws a full blank frame in 0.532 seconds. Copying the desktop image to a static kernel buffer does not restore the fast path (Home start 68.213 seconds).
- Removing desktop framebuffer stores still leaves a 52.6-second full-frame loop. An earlier experiment mistakenly removed raw-text stores instead; it is excluded as evidence about desktop stores.
- QEMU translation statistics show no repeated code-cache flushing/invalidation during the slow redraw. Renderer and helper code inspection found matching call structure and instructions apart from addresses and instrumentation.

Restoring backup files can preserve old modification times and leave Cargo using a diagnostic binary. Subsequent restoration refreshes source timestamps and checks recompilation. The earlier WHPX restoration measurement is superseded by the final clean-source controls above.

All diagnostic kernel/compiler edits were restored before the allocation fix. The 150-second boot gate remains unchanged.

## Validation

- Passed: `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test` (including the corpus and host differential tests), `cargo build --target x86_64-unknown-uefi`, `cargo clippy -p kernel --target x86_64-unknown-uefi`.
- Passed on the repaired source: `test_kernel.py` (424.46 seconds, all 15 boots) and `test_kernel_ref.py` (38 facts, 57.41 seconds).
- Passed: `TOS_QEMU_ARGS='-accel whpx' py -I tools/scripts/test_kernel_diff.py`, all 45 programs.
- The default TCG differential run reaches its unchanged 300-second timeout in `Carry`, leaving 38 of 45 programs incomplete, on clean main `ba282b9` as well as the first aligned-stack build. The repaired-source repeat reaches `Flow` before the same timeout, leaving 26 programs incomplete. No failed result is reported as a successful default-TCG differential gate; the WHPX run validates all 45 outputs.
- The jobs gate checks page boundaries on an initial stack and, since #173, that a forced grown stack keeps the original unaligned layout (I37), executes the profiler callback, retains the line-table checks and recursive stack-growth tests. The desktop debugger gate still exercises faults, breakpoints, single step and resume.
- The measured main was subsequently rebased onto `ba282b9` (including the merged #32/PR69 isolated-run harness). Final timings and gates use that harness, which records the kernel, image, map, source diff, arguments and outcome in each run directory.

Manual connected-code and unsafe-boundary review found no remaining issue after the stack-growth repair. Independent PR review is pending; no phase-wide audit is claimed.

## Reproducing milestone timings

Use the same RAM-disk and firmware hashes on each revision, clear `KERNEL_FAULT`, `KERNEL_TRACE` and `TOS_TEST_HC`, and run one timed VM at a time. Save this wrapper as an ignored `target/time_boot.py` in the checkout being measured, then run `py -I target/time_boot.py` with `TOS_QEMU_ARGS='-machine q35'` (and separately `'-accel whpx'`). It uses the existing runner without changing its timeouts or input handling for real gates:

```python
from pathlib import Path
import json, subprocess, sys, time
sys.path.insert(0, str(Path('tools/scripts').resolve()))
import run_kernel as runner
original_spawn, original_read = subprocess.Popen, runner.read_log
start, vm, times = None, None, {}
markers = {
    'compiler_ready': 'compiler ready',
    'adam_start': 'file /Adam/',
    'adam_tail': 'file /Adam/Host.HC',
    'adam_compiled_boundary': 'file /Doc/EdPullDown.DD',
    'home_start': 'file /Home/',
    'prompt': '\nprompt\r\n',
}
def spawn(args, *a, **kw):
    global start, vm
    timed = 'qemu-system' in str(args[0]) and '-drive' in args
    if timed:
        start = time.monotonic()
    p = original_spawn(args, *a, **kw)
    if timed:
        vm = p
    return p
def read(path):
    text = original_read(path)
    if start is not None:
        for name, marker in markers.items():
            if name not in times and marker in text:
                times[name] = round(time.monotonic() - start, 3)
        if 'prompt' in times and vm.poll() is None:
            vm.stdin.write('quit\n')
            vm.stdin.flush()
    return text
subprocess.Popen, runner.read_log = spawn, read
log = runner.run(250, ready=('__measurement_no_keys__', 1))
Path('target/timed-serial.log').write_bytes(log.encode('latin-1'))
print(json.dumps(times, indent=2))
```

The `adam_compiled_boundary` marker is the first menu read in `DocTermNew` (`Adam/DolDoc/DocTerm.HC:39-48`), immediately after `StartOS.HC` includes `MakeAdam` and before it spawns the window manager. Its interval from `adam_start` measures the core includes plus the small initial `DocTermNew` setup, without inserting HolyC statements that could perturb the allocation layout being investigated. Polling resolution is 0.2 seconds. Final timed windows use the coordinator's `tcg-timing.active` marker, removed when each run ends.
