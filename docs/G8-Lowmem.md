# G8-lowmem: the 256 MiB boot gate

This document belongs to issue #16. It holds the memory budget of a 256 MiB guest, the hypotheses for the `-m 256` failure of `test_kernel.py`, the reproduction, the evidence so far, and the runs still pending.

## Status

- **Attribution.** On 01cbf21 (origin/main 0aa8f14 plus this branch's trace diagnostics), the `-m 256` set-up passes and shows no memory shortage. The retained 40e5748 records below show the same TCG stall at 2048 MiB as at 256 MiB, and WHPX passes. Both facts agree with the TCG slowdown that 9dfc812 introduced and eefab1f (#15) fixed.
- **Shown on the current target.** On 79ebc63 (integrated d80d47f, with the DMA and page-table carve and guest events), bundles W and T pass. That covers `-m 256` three times under TCG and twice under WHPX, both 2048 MiB controls, the trace runs, `test_kernel.py`, `test_kernel_ref.py` and the WHPX `test_kernel_diff.py`. No `OutMem` occurred, and the 256 MiB peak code-pool use at a prompt (45,160 of 153,632 KiB) equals the 2048 MiB value. The runs are listed under "Checkpoint". No kernel fix is needed for this issue.
- **Not diagnosed.** The `-m 256` failure under WHPX reported on 2026-12-07 left no record. Nothing here explains it, and the TCG attribution does not cover it.

## Evidence inventory

### A. Retained historical records (40e5748)

These boots of `test_kernel.py` ran on 2026-12-08 in the AD1 worktree, `backlog-ad1-attempt-1-a07cdc4f5e735b8c/target/runs/`, where they are kept. The checkout was 40e5748 and dirty, but its `source.diff` touches only `CLAUDE.md`, `README.md`, `docs/Agent-Desktop-Plan.md`, `docs/Track-C-Kernel-Bring-Up.md`, `tools/scripts/run_kernel.py`, `tools/scripts/test_kernel_diff.py` and `tools/scripts/test_kernel_suite.py`. No kernel, compiler or image source is in that diff. All five boots used the same kernel, RAM disk image and firmware (OVMF code SHA-256 `33090cc07675baa5...`). `KERNEL_TRACE` was unset in all of them. Serial, kernel and image hashes are SHA-256 prefixes:

| Run | Revision | QEMU arguments (after `-m 2048`) | Trace | Result | Serial log | Kernel | Image |
|---|---|---|---|---|---|---|---|
| `20261208-003629-29372-0` | 40e5748 (dirty) | `-m 256` | no | timeout, 151.8 s, 0 prompts | `de3345828cc20f6d` | `2a5bb88d0e68e537` | `ed425c7663899915` |
| `20261208-004808-28560-0` | 40e5748 (dirty) | `-smp 4` | no | timeout, 151.1 s, 0 prompts | `168b1e2090b9fc5e` | `2a5bb88d0e68e537` | `ed425c7663899915` |
| `20261208-004003-34656-0` | 40e5748 (dirty) | `-machine q35` | no | timeout, 150.9 s, 1 prompt | `a93f6e8bc4ba4a3b` | `2a5bb88d0e68e537` | `ed425c7663899915` |
| `20261208-003921-34656-0` | 40e5748 (dirty) | `-m 5120` | no | exit, 41.9 s, 6 prompts | `4fdf2bbb818df5d9` | `2a5bb88d0e68e537` | `ed425c7663899915` |
| `20261208-005050-31748-0` | 40e5748 (dirty) | `-accel whpx` | no | exit, 28.3 s, 6 prompts | `e6cf96e125616992` | `2a5bb88d0e68e537` | `ed425c7663899915` |

Decisive lines:

- In `-m 256`: `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000`. The last line is `file /Doc/EdPullDown.DD`, with no prompt and no panic.
- In `-smp 4`: `memory map: 112 entries, 1943 MB usable, RAM ends at 0x80000000`, ending at the same `file /Doc/EdPullDown.DD` with no prompt. A 2048 MiB TCG machine therefore stalls at the same point as the 256 MiB one. That run also has four CPUs, so it supports the attribution but is not a control for memory size alone.
- In `-machine q35` (2048 MiB, TCG): one prompt before the timeout.
- `-m 5120` under TCG passed in 41.9 s. The slowdown depends on where code and stacks fall in the heap ([TCG-Boot-Investigation.md](TCG-Boot-Investigation.md)), not on how small RAM is.

The #15 worktree `backlog-g8-tcg-attempt--7bf29793c45acb55` also keeps `target/tcg/final-gates/kernel.log`. That is #15's full `test_kernel.py` on the fix, and it shows `ok   -m 256`. Its retained low-memory record `target/runs/20261208-024705-29880-0` is dirty ba282b9 with the stack fix. Its `source.diff` reproduces eefab1f's `task.rs`, and that run passed the `-m 256` set-up in 51.9 s. It supports the attribution; it says nothing about the current head.

### B. Retained records of 01cbf21 (this branch on 0aa8f14)

These are the reproduction runs of 2026-12-08 through `target/g8_gate.py`, followed by the three kernel gates. The `target/g8/*.log` files are the logs `boot()` returned. They are kept in this worktree, and where a run record survives, each file has the same SHA-256 as that record's `serial.log`. The run records of the first five boots were pruned by `TOS_RUNS_KEEP` (default 20) when the gates ran, so for those only the `target/g8` files remain, without `run.json`. All runs used kernel source 01cbf21 and image `415d63ee36d9b20c...`. The gate runs from `20261208-081257` on are "dirty" only through `docs/G8-Lowmem.md`.

| Evidence | QEMU arguments | Trace | Result | SHA-256 prefix |
|---|---|---|---|---|
| `target/g8/m256-tcg-1.log` (record pruned) | `-m 256` | no | ok, 59.2 s | `6b7f7276c2557ae3` |
| `target/g8/m256-tcg-2.log` (record pruned) | `-m 256` | no | ok, 46.6 s | `5965d84752e04fbd` |
| `target/g8/m256-tcg-3.log` (record pruned) | `-m 256` | no | ok, 44.9 s | `87e0694f2b7af7d3` |
| `target/g8/m256-whpx-1.log` (record pruned) | `-m 256 -accel whpx` | no | ok, 28.3 s | `1e7ba31861a56322` |
| `target/g8/m256-whpx-2.log` (record pruned) | `-m 256 -accel whpx` | no | ok, 28.2 s | `757456b13512779b` |
| `20261208-075552-41400-0`, `target/g8/default-tcg-1.log` | none | no | ok, 46.1 s | `766fc2ca806ca53d` |
| `20261208-075647-28436-0`, `target/g8/m256-tcg-trace-1.log` | `-m 256` | yes | ok (evidence only), 47.3 s | `f48ca30387f382ab` |
| `20261208-075734-38708-0`, `target/g8/default-tcg-trace-1.log` | none | yes | ok (evidence only), 43.1 s | `0ca986668c3fa689` |
| `20261208-081323-39844-0` (in `test_kernel.py`) | `-m 256` | no | ok, 46.6 s | `1233bfff4d0c9e98` |

The full gate outputs are `target/g8/gate-test_kernel.out` (15 boots ok, 404 s), `gate-test_kernel_ref.out` (52 facts, 78 s) and `gate-test_kernel_diff.out` (45 programs under WHPX, run `20261208-082016-37808-0`, 34 s).

What these records show on 01cbf21:

- **Headroom.** At 256 MiB the code pool is 154,676 KiB, and at most 46,228 KiB of it was in use at a prompt. At 2048 MiB the highest value was 45,172 KiB. A prompt snapshot cannot show an earlier peak or fragmentation, but no `OutMem` was thrown: the only throws were the deliberate bring-up checks (`TestExc`, `Inner`, `Outer`, `DivZero`).
- **Placement.** The measured load bases were `0xdaae000` at 256 MiB (relocated) and `0x10000000` at 2048 MiB. Both runs passed.
- **Memory map.** The `mmap` lines are the firmware map before any carving. Non-conventional memory is the same at both sizes: `LOADER_DATA` 53.1 MiB (mostly the RAM disk image), `BOOT_SERVICES_DATA` 38.7 MiB, `BOOT_SERVICES_CODE` 4.3 MiB, `RUNTIME_SERVICES_DATA` 2.3 MiB, `LOADER_CODE` 2.0 MiB (the kernel), `ACPI_NON_VOLATILE` 2.0 MiB, `RUNTIME_SERVICES_CODE` 1.0 MiB and `ACPI_RECLAIM` 0.1 MiB. Only `CONVENTIONAL` differs: 151.7 MiB against 1943.7 MiB.

### C. Unavailable history

- **2026-12-08 reruns, deleted.** The baseline reruns in scratch worktrees under `target/g8/` were 40e5748 `-m 256` (two TCG boots, one WHPX), 40e5748 2048 MiB TCG (two boots) and 4267ed2 `-m 256` and 2048 MiB TCG (three boots). Those worktrees and their logs were deleted after the runs. The lines an earlier version of this document copied from them cannot be checked again, so they are not evidence here. No retained record shows 4267ed2 at 256 MiB.
- **2026-12-07 failures, never recorded.** The TCG and WHPX `-m 256` failures of that day left no log or record.

## The gate

`tools/scripts/test_kernel.py` boots the plain kernel with `TOS_QEMU_ARGS='-m 256'`. `run_kernel.py` puts `-m 2048` first, so QEMU takes the later `-m 256`. The set-up runs under TCG (no `-accel whpx`), with the 150-second timeout of `boot()`. It must log every line of `BRING_UP` and `TASKS` in order, including three `prompt` lines, `42` and `392`, and then:

- `tick: N jiffies in 100 ms` with N from 2 to 101 (TCG loses ticks);
- `sleep: 50 ms took N jiffies` with N from 50 to 52;
- no `panic`, and no `halted` after the last step.

## Historical memory budget and integrated measurement

The table retains the earlier budget estimates and labeled image measurements. The integrated W/T runs below measure a 153,632 KiB code-pool capacity at 256 MiB, versus 154,676 KiB at 01cbf21: a total reduction of 1,044 KiB that includes the 1 MiB DMA reservation. The integrated gate still passes; the capacity change is measured, not a pending hypothesis.

Sources: `kernel/src/boot.rs`, `kernel/src/mem.rs`, `kernel/src/paging.rs`, `kernel/build.rs`, `kernel/src/task.rs`, the PE header of a debug kernel built in this worktree, `target/esp/TempleOS.IMG` of the main checkout, and the serial logs of recorded runs in sibling worktrees (`target/runs/*/serial.log`, read only).

| Item | Where it comes from | Default (`-m 2048`) | `-m 256` | Scales with RAM? |
|---|---|---|---|---|
| RAM end (`ram_top`) | Highest RAM descriptor, `boot::collect_and_exit` | `0x80000000` | `0x10000000` | yes |
| Conventional memory at the kernel's start (`memory map: ... usable`) | Firmware map after `ExitBootServices` | 1942 to 1945 MB | 151 MB | yes |
| Fixed loss below RAM end | Difference of the two rows above | about 105 MB | about 105 MB | no |
| RAM disk image `TempleOS.IMG` | `boot::load`, `LOADER_DATA` pages; `mkimage.py --free 16` | 55,625,728 bytes (53 MiB) | same | no |
| Kernel image | PE `SizeOfImage`: 0x1D8000 (1.8 MiB) for the plain debug build at 3312343, and 0x1F4000 (2.0 MiB) measured from the `heap use: image` span of the `KERNEL_TRACE` build at 01cbf21. The plain build of current main has not been measured. `DYNAMIC_BASE`, with 0x20B8 bytes of relocations at 3312343 | measured at its preferred base `0x10000000` (run `20261208-075734-38708-0`) | measured relocated to `0xdaae000` (run `20261208-075647-28436-0`) | no |
| Firmware, boot-services code and data, ACPI, below 1 MB | Not `CONVENTIONAL`, so `mem::init` never reclaims them | the rest of the 105 MB, about 50 MB | same | no |
| Page tables | `paging::init`: 1 PML4, 1 PDPT, 4 directories (the map always covers 4 GB); on d80d47f carved with `dma::carve` | 24 KiB | 24 KiB | no |
| DMA reservation (d80d47f, not in the 01cbf21 runs) | `dma::init`: 1 MiB of conventional memory below 4 GiB, carved before `paging::init` and `mem::init` (dc3b7c5, c4d8896) | 1 MiB | 1 MiB; integrated W/T measurements include this reservation | no |
| Low page for other cores | `boot.rs`, below 1 MB | 4 KiB at `0x9f000` | same | no |
| Code pool limit | `mem::init`, `BlkPool.HC:37-42`: all RAM when `ram_top` is at most 2 GB | all conventional memory above 1 MB | same rule | yes |
| Code floor | Image end minus (2 GB - 16 MB), at least 1 MB | 1 MB | 1 MB | no |
| Code pool | Conventional memory between floor and limit | 1942 to 1944 MB | 151 MB | yes |
| Data pool | Memory outside the code pool, at least 1 MB | none (0 MB) | none (0 MB) | yes |
| Adam's heaps | Both on the code pool, since there is no data pool | 1.9 GB headroom | 151 MB headroom | yes |
| Task stacks | `MEM_DFT_STK` 256 KiB; since eefab1f the backing block is about 513 KiB (power-of-two bucket, decision I37) | about 0.5 MB per task | same | no |
| Double-fault stack | `cpu.rs` static, inside the image | 16 KiB | same | no |
| Frame buffer | GOP BAR, MMIO, not RAM | 4,096,000 bytes at `0x80000000` | same address | no |

What the table shows:

- The fixed loss is about 105 MB at both sizes. At 256 MiB it is 41 percent of RAM; at 2048 MiB it is 5 percent. The heap at 256 MiB is 151 MB, 7.8 percent of the default heap.
- The pool layout does not change with size. Below 2 GB, both sizes take the same branch of `mem::init`: one code pool, no data pool. No ratio or fixed size in `mem.rs` or `paging.rs` crosses a boundary between 256 and 2048 MiB.
- The frame buffer at `0x80000000` lies above RAM at 256 MiB and right at the RAM end at 2048 MiB. `paging::init` maps at least 4 GB, so it is mapped in both cases.
- The kernel's preferred base, `0x10000000` (`kernel/build.rs:1-6`), is exactly the RAM end at 256 MiB, so at that size the firmware cannot load the image there and must relocate it. At other sizes the preferred base is used only when that range is free (`kernel/build.rs:1-3`); RAM size alone does not guarantee it, and other firmware may place the image elsewhere. The kernel row holds the bases measured in the two trace runs of "Evidence inventory" B, on this OVMF at 01cbf21; other runs need their own measurement.
- `target/kernel.map` gives addresses for the preferred base. Symbolizing a fault dump's `rip` from any run, at any size, therefore needs that run's actual load base: subtract the delta `base - 0x10000000` before looking the address up. Only a `KERNEL_TRACE` build of this branch logs the base (`heap use: image <base>..<end>`, see "Diagnostics added"), and only when it reaches a desktop prompt. A run without that line, including every plain run and every historical kernel, has an unknown base, and its `rip` values are not symbolized.
- `boot::load` returns `None` when it cannot allocate the image's pages, and the kernel then logs `no TempleOS.IMG on the boot volume`. That message would hide an allocation failure. Every recorded 256 MiB run logged `RAM disk mounted`, so it did not happen there. At what smaller size it would happen was not measured: it depends on the free, contiguous memory the firmware has left before `ExitBootServices`, which no log records.
- The plain kernel does not log heap use. The `KERNEL_TRACE` diagnostic below logs a snapshot at each prompt; "Evidence inventory" B gives the values measured at 01cbf21.

No unchecked size larger than the available memory and no integer problem were found in `boot.rs`, `mem.rs` or `paging.rs`.

## Recorded runs

Serial logs and `run.json` files of `-m 256` runs exist in sibling worktrees (read only, 2026-12-08). All are TCG runs of the plain debug kernel.

| Revision | Contains 9dfc812 (slowdown) | Contains eefab1f (stack fix, #15) | Result |
|---|---|---|---|
| 40e5748 (dirty; main after #12) | yes | no | timed out at 151.8 s; the last line is the second `file /Doc/EdPullDown.DD`, after `file /Home/HomeSys.HC.Z`; no panic and no `prompt` (run `20261208-003629-29372-0`, see "Evidence inventory" A) |
| ba282b9 (dirty; #15 work in progress) | yes | no (task.rs changes in progress) | passed in 51.9 s |
| f3c9625 (clean) | yes | yes | passed in 51.1 s |
| 5ac9974 (clean) | yes | yes | passed in 49.1 s |
| d7c6abd (clean) | yes | yes | passed in 49.0 s |

Every recorded run, passing or failing, logged `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000` and `heap: code pool 151 MB, data pool 0 MB`. The run at 5ac9974 logged `tick: 6 jiffies in 100 ms` and `sleep: 50 ms took 50 jiffies`.

The 2026-12-07 failures named in the memory note and in `docs/Phase-5-Remaining.md` left no saved log. The only saved `test_kernel.py` output of that day in the main checkout (`target/tk.out`, 05:58) shows `ok   -m 256`. The reported WHPX failure has no record at all.

## Hypotheses, ranked

Ranked before the reproduction. The retained historical records support hypothesis 1 and show no evidence for 2 to 5. The completed integrated W/T bundles confirm passing current-target gates without a memory fix (see "Status"). None of them explains the unrecorded WHPX failure of 2026-12-07.

1. **Test-harness timing under TCG (most likely).** The set-up runs without WHPX and inherits the 150-second bound. Between 7b8cfd9 and 9dfc812 every TCG boot slowed by tens of seconds ([TCG-Boot-Investigation.md](TCG-Boot-Investigation.md)); eefab1f fixed it. The one failing log stops in the middle of Adam's compilation with no error, which is what a slow run looks like, and runs with the fix finish in about 50 seconds.
   Confirms it: on 40e5748, `-m 256` under TCG times out at a different file each run, without `throw` lines in a `KERNEL_TRACE` build, while `-m 256 -accel whpx` on the same revision reaches the prompts; on current main, the unchanged gate passes.
2. **Allocation failure in the 151 MB heap.** Every task now holds a stack block of about 513 KiB, and the compiler, line tables and debugger structures grew in 9dfc812. A caught `'OutMem'` in a task could stall it without a panic.
   Confirms it: `throw OutMem in <task>` in a `KERNEL_TRACE` log, or a `heap use:` line before the last `prompt` within a few MB of the pool size. A low `heap use:` value does not rule it out: the line is a snapshot at each prompt, and it cannot show an earlier peak or a pool too fragmented for one large request. Only the absence of any `throw OutMem` in a run that fails weakens this hypothesis.
3. **Intermittent terminal stall, not memory.** The stall of section 2 of [Phase-5-Remaining.md](Phase-5-Remaining.md) leaves a terminal at its prompt with typed text never compiled. That fits a single unrecorded WHPX failure better than memory does.
   Confirms it: three `prompt` lines but no `42` or `392`, and the same failure at `-m 2048` with the same frequency.
4. **The tick bound.** TCG on a Windows host loses ticks; a 256 MiB run logged 6. A run with fewer than 2 fails with `'tick: (\d+) jiffies in 100 ms' must give 2 to 101`.
   Confirms it: that exact failure message. It is not memory related and the bound is not to be loosened.
5. **Image placement (least likely).** At 256 MiB the kernel cannot load at its preferred base. Absolute addresses taken from `target/kernel.map`, or any code that assumed the preferred base, would break wherever the image is relocated. No such code was found: `mem::image()` reads the loaded base, and the code floor saturates to 1 MB.
   Confirms it: a fault or triple fault at 256 MiB that never happens at 2048 MiB, at the same point of every run, with the measured `heap use: image` base of the failing set-up different from `0x10000000` and that of the passing control equal to it. Without those two measured bases the hypothesis can be neither confirmed nor ruled out.

## Diagnostics added

Both are logged only when the kernel is built with `KERNEL_TRACE` set, so plain gates are unchanged:

- `boot::BootInfo::log` dumps every firmware descriptor after `memory map:` as `mmap <TYPE> <start> <pages> pages`.
- `mem::log_use`, called just before each desktop `prompt` line, logs `heap use: image <start>..<end>, code pool <used> of <total> KB`.

`KERNEL_TRACE` also logs every throw (`throw OutMem in ...`) and every HolyC function address. It changes timing slightly, so the plain runs decide pass or fail and the trace runs give the evidence.

## Reproduction

Run one VM at a time, from the root of the checkout under test, in Git Bash. Every plain command starts with `env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC`, because `run_kernel.py` builds the kernel with the environment it inherits and a leftover `KERNEL_TRACE` would make a plain run a trace run. Only the evidence runs set `KERNEL_TRACE=1`.

### The full gate

`test_kernel.py` runs all fifteen boots (about 6 minutes on current main) and stops at the first failure, so a `-m 256` failure hides the later set-ups:

```sh
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I tools/scripts/test_kernel.py
```

### One set-up with the gate's own input and checks

`test_kernel.py` runs every boot as soon as it is loaded, so it cannot be imported. The focused reproduction below reads it instead: it keeps only its imports, its upper-case constants (`BRING_UP`, `KEYS`, `TASKS` and the rest) and its functions, and calls its `boot()` for one machine set-up. `boot()` is the gate's own code: it builds the plain kernel (`KERNEL_FAULT` empty), boots it with `run_kernel.run(150, keys=KEYS)`, which opens the third terminal and types the `42` and `392` lines, and then applies `check()` over `BRING_UP + TASKS` and both `number()` bounds (`tick:` 2 to 101 under TCG and 99 to 101 under WHPX, `sleep:` 50 to 52). Nothing is copied, so the input and checks stay those of the checkout's own `test_kernel.py`. `boot()`, `number()`, `BRING_UP`, `KEYS` and `TASKS` are identical in 4267ed2, 40e5748 and d80d47f. `check()` is identical in the two historical revisions; on d80d47f it matches against `guest_events.legacy_text(log)`, and the wrapper keeps that import. The same file therefore works on all three, each time with that revision's own checks.

Save it as the ignored file `target/g8_gate.py` of the checkout under test:

```python
"""One machine set-up of tools/scripts/test_kernel.py, with that file's own input and checks.

Usage: py -I target/g8_gate.py "<qemu args>" <log file>
"""
import ast
import os
import sys

TK = os.path.abspath('tools/scripts/test_kernel.py')
sys.path.insert(0, os.path.dirname(TK))   # test_kernel.py does the same for `import run_kernel`
tree = ast.parse(open(TK, encoding='utf-8').read(), TK)
# Imports, functions and constants only: the loops and calls at module level would run every boot.
tree.body = [n for n in tree.body if isinstance(n, (ast.Import, ast.ImportFrom, ast.FunctionDef))
             or isinstance(n, ast.Assign) and all(isinstance(t, ast.Name) and t.id.isupper() for t in n.targets)]
gate = {'__name__': 'test_kernel_defs', '__file__': TK}
exec(compile(tree, TK, 'exec'), gate)
qemu, out = sys.argv[1], sys.argv[2]
# boot() raises SystemExit with "FAILED [...]" after printing the log; on success the log is saved here.
log = gate['boot'](qemu or 'default size', qemu, '')
with open(out, 'w', encoding='utf-8', errors='replace', newline='\n') as f:
    f.write(log)
```

A failing run prints the whole serial log and then the `FAILED [...]` reason, so redirect its output too. Current main, three times each:

```sh
mkdir -p target/g8
# The gate's -m 256 set-up (TCG), the same under WHPX, and the default size as the control
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "-m 256" target/g8/m256-tcg-1.log > target/g8/m256-tcg-1.out 2>&1
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "-m 256 -accel whpx" target/g8/m256-whpx-1.log > target/g8/m256-whpx-1.out 2>&1
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "" target/g8/default-tcg-1.log > target/g8/default-tcg-1.out 2>&1
# Evidence runs on a KERNEL_TRACE build: memory map, load base and heap use at each prompt, every throw
env -u KERNEL_FAULT -u TOS_TEST_HC KERNEL_TRACE=1 py -I target/g8_gate.py "-m 256" target/g8/m256-tcg-trace-1.log > target/g8/m256-tcg-trace-1.out 2>&1
env -u KERNEL_FAULT -u TOS_TEST_HC KERNEL_TRACE=1 py -I target/g8_gate.py "-m 256 -accel whpx" target/g8/m256-whpx-trace-1.log > target/g8/m256-whpx-trace-1.out 2>&1
env -u KERNEL_FAULT -u TOS_TEST_HC KERNEL_TRACE=1 py -I target/g8_gate.py "" target/g8/default-tcg-trace-1.log > target/g8/default-tcg-trace-1.out 2>&1
```

Only the plain runs decide pass or fail. A trace build logs more and runs slower, so its pass or fail under the 150-second bound is not a gate result; its lines are the evidence. On current main, `run_kernel.py` also keeps each boot in `target/runs/<id>/` (serial log, `run.json`, kernel map, image hash). Set `TOS_RUNS_KEEP=1000000`: the default of 20 pruned five of this issue's records once. In a worktree without `extracted/`, prefix the commands with `TOS_TREE=<main checkout>/extracted/TempleOS`. Never delete `target/g8/` files or run directories made for this issue.

### Historical baseline (optional, not part of acceptance)

The retained 40e5748 records of "Evidence inventory" A are the historical baseline for this issue. What follows applies only to a further investigation outside acceptance, run in an existing checkout of the revision that the coordinator provides. It creates no worktree. The baselines are 40e5748 (main after #12: the 9dfc812 slowdown, without the eefab1f stack fix) and 4267ed2 (main after #9, before 9dfc812). Their `run_kernel.py` differs from current main's:

- it has no `TOS_TREE`, so the checkout needs the reference tree at `extracted/TempleOS`;
- it has no per-run directories and no `run.json`: each boot overwrites `target/serial.log`, so only the files that `g8_gate.py` writes keep a run;
- it builds its own `target/esp/TempleOS.IMG` from its own `extracted/` and `patches/` when the file is missing, so the image differs from main's; record its SHA-256;
- the kernels lack the `mmap` and `heap use:` diagnostics, so no historical run gives a memory-map dump or a load base. `KERNEL_TRACE` there still logs every throw.

In a checkout of each baseline, with `target/g8_gate.py` saved as above, run the same three plain set-ups three times each, and one `KERNEL_TRACE=1` run of `"-m 256"` for its throw lines:

```sh
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "-m 256" target/g8/m256-tcg-1.log > target/g8/m256-tcg-1.out 2>&1
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "-m 256 -accel whpx" target/g8/m256-whpx-1.log > target/g8/m256-whpx-1.out 2>&1
env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC py -I target/g8_gate.py "" target/g8/default-tcg-1.log > target/g8/default-tcg-1.out 2>&1
env -u KERNEL_FAULT -u TOS_TEST_HC KERNEL_TRACE=1 py -I target/g8_gate.py "-m 256" target/g8/m256-tcg-trace-1.log > target/g8/m256-tcg-trace-1.out 2>&1
```

For milestone times at each revision, use the `target/time_boot.py` wrapper of [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md) with `TOS_QEMU_ARGS='-m 256'`. It stops at the first prompt and types nothing, so it measures timing only and is not a gate run.

## What to capture

From every run, plain or traced:

- `memory map: N entries, M MB usable, RAM ends at ...` and `heap: code pool ... MB, data pool ... MB`;
- `tick: N jiffies in 100 ms` and `sleep: 50 ms took N jiffies`;
- the last `file /...` line and the count of `prompt` lines, `42` and `392`;
- the `ok   <set-up>` or `FAILED [<set-up>]: ...` line that `boot()` prints, and on current main the result and duration in `run.json` (`timed_out`, `seconds`);
- any `fault`, `Panic`, `panic` or `no TempleOS.IMG` line.

From the `KERNEL_TRACE` runs, in addition:

- every `mmap` line, to compare the descriptor types and sizes of 256 and 2048 MiB;
- every `heap use:` line, which gives the kernel's measured load base and the code pool use at each prompt (current main only; the base is what any `rip` of that run is symbolized against);
- every `throw` line, `OutMem` above all.

## Checkpoint

### Done on 01cbf21 (origin/main 0aa8f14 plus the trace diagnostics), 2026-12-08

The unchanged gates passed:

- `py -I tools/scripts/test_kernel.py`: all fifteen boots ok in 404 s, `-m 256` among them (run `20261208-081323-39844-0`, 46.6 s, under TCG as the gate runs it).
- `py -I tools/scripts/test_kernel_ref.py`: `kernel matches the original: 52 facts`, 78 s.
- `TOS_QEMU_ARGS="-accel whpx" py -I tools/scripts/test_kernel_diff.py`: `kernel differential run ok: 45 programs` (run `20261208-082016-37808-0`), 34 s. It ran under WHPX because the TCG run of this gate also fails on main (CLAUDE.md, "Testing").

All three ran with `KERNEL_TRACE`, `KERNEL_FAULT`, `TOS_TEST_HC`, `TOS_IMAGE` and `TOS_QEMU_ARGS` unset except where shown. These results belong to 01cbf21 only. They do not stand for the rebased branch, because d80d47f changed `dma.rs`, `paging.rs`, `main.rs`, `serial.rs`, `serial_events.rs`, `api/jobs.rs`, `api/desk.rs`, `run_kernel.py` and `test_kernel.py`.

### Completed: VM bundles for the integrated head

Bundles W and T are complete; the retained run identities and results are recorded below. These commands document their reproduction and do not request another run. Any future reproduction needs a coordinator VM grant and runs in the admitted worktree, at its recorded head, from the repository root in Git Bash. The common set-up:

```sh
export PATH="$HOME/.cargo/bin:$PATH" TOS_TREE=C:/Projects/TempleOS/extracted/TempleOS TOS_RUNS_KEEP=1000000 CARGO_BUILD_JOBS=4
H=$(git rev-parse --short HEAD); mkdir -p target/g8/$H
git status --porcelain > target/g8/$H/status.txt    # must be empty apart from ignored files
PLAIN="env -u KERNEL_TRACE -u KERNEL_FAULT -u TOS_TEST_HC -u TOS_IMAGE -u TOS_QEMU_ARGS"
TRACE="env -u KERNEL_FAULT -u TOS_TEST_HC -u TOS_IMAGE -u TOS_QEMU_ARGS KERNEL_TRACE=1"
```

Every kernel build in them takes the coordinator's CPU-budget lease first and releases it with the same token. `target/g8_gate.py` is the doc's wrapper, written from this file as in "Reproduction". Nothing is deleted afterwards.

**Bundle W, WHPX, one lane (about 10 minutes):**

```sh
for i in 1 2; do $PLAIN py -I target/g8_gate.py "-m 256 -accel whpx" target/g8/$H/m256-whpx-$i.log > target/g8/$H/m256-whpx-$i.out 2>&1; done
$PLAIN py -I target/g8_gate.py "-accel whpx" target/g8/$H/default-whpx-1.log > target/g8/$H/default-whpx-1.out 2>&1
$TRACE py -I target/g8_gate.py "-m 256 -accel whpx" target/g8/$H/m256-whpx-trace-1.log > target/g8/$H/m256-whpx-trace-1.out 2>&1
$TRACE py -I target/g8_gate.py "-accel whpx" target/g8/$H/default-whpx-trace-1.log > target/g8/$H/default-whpx-trace-1.out 2>&1
$PLAIN TOS_QEMU_ARGS="-accel whpx" py -I tools/scripts/test_kernel_diff.py > target/g8/$H/gate-test_kernel_diff.out 2>&1
```

**Bundle T, exclusive (both lanes, because TCG timing is measured; about 60 minutes):**

```sh
for i in 1 2 3; do $PLAIN py -I target/g8_gate.py "-m 256" target/g8/$H/m256-tcg-$i.log > target/g8/$H/m256-tcg-$i.out 2>&1; done
$PLAIN py -I target/g8_gate.py "" target/g8/$H/default-tcg-1.log > target/g8/$H/default-tcg-1.out 2>&1
$TRACE py -I target/g8_gate.py "-m 256" target/g8/$H/m256-tcg-trace-1.log > target/g8/$H/m256-tcg-trace-1.out 2>&1
$TRACE py -I target/g8_gate.py "" target/g8/$H/default-tcg-trace-1.log > target/g8/$H/default-tcg-trace-1.out 2>&1
$PLAIN py -I tools/scripts/test_kernel.py > target/g8/$H/gate-test_kernel.out 2>&1
mkdir -p vm && cp -n C:/Projects/TempleOS/vm/ref-base.img vm/    # read-only copy of the reference machine's base image
$PLAIN py -I tools/scripts/test_kernel_ref.py > target/g8/$H/gate-test_kernel_ref.out 2>&1
```

### Bundle W result (head 3a731da on d80d47f, 2026-12-08, lane 1)

Run with `py -I target/g8/bundle_w.py` (kept in `target/g8/`). The script runs the commands above one at a time, with `TOS_RUNS_KEEP=1000000` and `CARGO_BUILD_JOBS=4`, at most one QEMU of its own, and a QEMU process count checked before each boot. The runs were not dirty. Every boot used the runner's default `dev-guest-events` debug build and image `415d63ee36d9b20c...`. Outputs are in `target/g8/3a731da/`, with `results.json` and `summary.txt`.

| Step | Run | Result | Decisive lines |
|---|---|---|---|
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | none | exit 0 | |
| `cargo build --target x86_64-unknown-uefi` | none | exit 0 | |
| `-m 256 -accel whpx`, plain | `20261208-112808-37052-0` | `ok`, 34.3 s | `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000`, `heap: code pool 150 MB, data pool 0 MB`, `tick: 100 jiffies in 100 ms`, `sleep: 50 ms took 50 jiffies` |
| `-m 256 -accel whpx`, plain | `20261208-112843-40172-0` | `ok`, 31.5 s | same |
| `-accel whpx` (2048 MiB), plain | `20261208-112915-37556-0` | `ok`, 31.8 s | `1943 MB usable`, `heap: code pool 1942 MB` |
| `-m 256 -accel whpx`, `KERNEL_TRACE=1` | `20261208-112947-40684-0` | `ok` (evidence), 33.7 s | peak `heap use: image 0xdaa3000..0xdc9c000, code pool 45168 of 153632 KB`; 107 `mmap` lines; throws only `TestExc`, `Inner`, `Outer`, `DivZero`; no `OutMem` |
| `-accel whpx` (2048 MiB), `KERNEL_TRACE=1` | `20261208-113021-37264-0` | `ok` (evidence), 32.8 s | peak `heap use: image 0x10000000..0x101f9000, code pool 45153 of 1988640 KB`; same throws, no `OutMem` |
| `TOS_QEMU_ARGS="-accel whpx" test_kernel_diff.py` | `20261208-113054-35580-0` | `kernel differential run ok: 45 programs`, 35.8 s | |

At d80d47f the code pool at 256 MiB is 1,044 KiB smaller than at 01cbf21, because of the 1 MiB DMA reservation. The kernel is still relocated at 256 MiB, and its trace image span is 0x1F9000 bytes. The word "Panic" appears in the trace logs only as a HolyC function name (`fun ... Panic`); no log contains `panic`. Bundle T's results follow.

### Bundle T result (head 79ebc63 on d80d47f, 2026-12-08, both lanes exclusive)

Run with `py -I target/g8/bundle_t.py`, kept in `target/g8/`, from 11:17:42Z to 11:29:39Z. The script runs the commands above one at a time and stops at the first failure. Before each boot it checks that no other QEMU is running. Settings were `TOS_RUNS_KEEP=1000000` and `CARGO_BUILD_JOBS=4`. Before the reference run, `vm/ref-base.img` was copied from the main checkout and checked against SHA-256 `2027d67af886a6b85b435a8510e82462cca360e8ef0ede3cac9a2fba832a0650`.

The tree was clean at 79ebc63. origin/main 8bee0e3 differs from d80d47f only in `docs/G9-Close-Readiness.md`. Every boot used the runner's `dev-guest-events` debug build and image `415d63ee36d9b20c...`. Outputs are in `target/g8/79ebc63/` (one `.out` and `.log` per step, plus `results-t.json`) and `target/g8/79ebc63-summary.txt`. Every step passed under the unchanged bounds:

| Step | Run | Result | Decisive lines |
|---|---|---|---|
| `-m 256`, TCG, plain | `20261208-121742-41456-0` | `ok`, 46.4 s | `151 MB usable, RAM ends at 0x10000000`, `heap: code pool 150 MB`, `tick: 6`, six prompts |
| `-m 256`, TCG, plain | `20261208-121829-23236-0` | `ok`, 44.1 s | same, `tick: 7` |
| `-m 256`, TCG, plain | `20261208-121913-41664-0` | `ok`, 44.5 s | same, `tick: 6` |
| 2048 MiB, TCG, plain | `20261208-121958-41628-0` | `ok`, 45.1 s | `1943 MB usable`, `heap: code pool 1942 MB` |
| `-m 256`, TCG, `KERNEL_TRACE=1` | `20261208-122043-32052-0` | `ok` (evidence), 45.2 s | peak `heap use: image 0xdaa3000..0xdc9c000, code pool 45160 of 153632 KB`; throws only the four bring-up checks; no `OutMem` |
| 2048 MiB, TCG, `KERNEL_TRACE=1` | `20261208-122128-31836-0` | `ok` (evidence), 44.7 s | peak `heap use: image 0x10000000..0x101f9000, code pool 45177 of 1988640 KB`; same throws |
| `py -I tools/scripts/test_kernel.py` | `20261208-122213-4800-0` to `20261208-122746-4800-0` (15 boots) | `kernel boot ok`, 398 s | `ok   -m 256` in `20261208-122319-4800-0`, 45.9 s |
| `py -I tools/scripts/test_kernel_ref.py` | `20261208-122905-32340-0` | `kernel matches the original: 52 facts`, 47.5 s | |

Bundles W and T together give integrated current-head evidence for every gate this issue requires, at both memory sizes and under both accelerators. Kernel clippy and the UEFI build came from bundle W, on the same source. No run contains `panic` or `OutMem`. The only "Panic" in the trace logs is the HolyC function name in a `fun ... Panic` line.

### What decides the outcome

- **Fixed (no code change).** Bundles W and T pass on the rebased head, with no `OutMem` and with the code pool use at 256 MiB like that at 2048 MiB. Together with the retained 40e5748 records of "Evidence inventory" A, which are the historical baseline, the TCG attribution then holds at the current target. No historical rerun is part of acceptance.
- **Blocker.** A failure of the `-m 256` set-up on the rebased head that the 2048 MiB control does not show, or any `throw OutMem`. It is recorded here with its run id and decisive lines, and diagnosed from the trace runs before any change is made.
- **Out of scope here.** The unrecorded WHPX failure of 2026-12-07 can only be followed up if it recurs in bundle W.
