# G8-lowmem: the 256 MiB boot gate

This document belongs to issue #16. It holds the memory budget of a 256 MiB guest, the hypotheses for the `-m 256` failure of `test_kernel.py`, the reproduction, and its result.

## Result

The `-m 256` failure was not a memory problem. It was the TCG slowdown that 9dfc812 introduced and eefab1f (#15) fixed: on 40e5748 the default 2048 MiB size fails under TCG in exactly the same way, and `-m 256` passes there under WHPX. Current main passes the unchanged `-m 256` set-up, so no fix is needed for this issue (hypothesis 1 below). Runs of 2026-12-08, all on the plain debug kernel, through `target/g8_gate.py` (the gate's own `boot()`, input and checks):

| Revision | QEMU arguments (after `-m 2048`) | Runs | Result | Decisive lines |
|---|---|---|---|---|
| 01cbf21 (this branch on origin/main 0aa8f14) | `-m 256` (TCG, the gate) | `20261208-075218-24848-0`, `20261208-075317-32988-0`, `20261208-075409-35688-0` | 3 of 3 `ok   -m 256`, 59.2, 46.6 and 44.9 s | `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000`, `heap: code pool 151 MB, data pool 0 MB` |
| 01cbf21 | `-m 256 -accel whpx` | `20261208-075455-36592-0`, `20261208-075523-32876-0` | 2 of 2 ok, 28.3 and 28.2 s | same |
| 01cbf21 | none (2048 MiB control, TCG) | `20261208-075552-41400-0` | ok, 46.1 s | `memory map: 107 entries, 1943 MB usable, RAM ends at 0x80000000` |
| 01cbf21, `KERNEL_TRACE=1` | `-m 256` (TCG) | `20261208-075647-28436-0` | ok (evidence only) | `heap use: image 0xdaae000..0xdca2000, code pool 46228 of 154676 KB` (highest of six prompts) |
| 01cbf21, `KERNEL_TRACE=1` | none (TCG) | `20261208-075734-38708-0` | ok (evidence only) | `heap use: image 0x10000000..0x101f4000, code pool 45172 of 1989684 KB` (highest) |
| 40e5748 (main after #12) | `-m 256` (TCG) | 2 boots, no run directories (historical runner) | 2 of 2 `FAILED [-m 256]: 'prompt' is missing or out of order`, 161 and 151 s | last line `file /Doc/EdPullDown.DD`, after `file /Home/HomeSys.HC.Z`; no `prompt`, no panic (a plain build does not log throws) |
| 40e5748 | `-m 256 -accel whpx` | 1 boot | `ok   -m 256 -accel whpx`, 28 s | six `prompt` lines |
| 40e5748 | none (2048 MiB control, TCG) | 2 boots | 2 of 2 `FAILED [default size]: 'prompt' is missing or out of order`, 151 s each | `memory map: 107 entries, 1943 MB usable, RAM ends at 0x80000000`; last line `file /Doc/EdPullDown.DD` |
| 4267ed2 (main after #9, before 9dfc812) | `-m 256` (TCG) | 2 boots | 2 of 2 ok, 54 and 47 s | `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000` |
| 4267ed2 | none (TCG) | 1 boot | ok, 47 s | `memory map: 107 entries, 1943 MB usable, RAM ends at 0x80000000` |

The historical runs used detached worktrees of their revision under `target/g8/`, with a copy of the reference tree as `extracted/`; their RAM disk images had SHA-256 `28ff759d...b182c8` (40e5748) and `e1ddf712...c83e44` (4267ed2). Those scratch worktrees and their serial logs were removed after the runs; the decisive lines above were copied from those logs. The runs on this branch keep their records in `target/runs/<id>/` of this checkout, which is not in git.

What the evidence settles:

- **Timing, not memory.** At 40e5748 both sizes stop at the same point, after Adam has compiled (`file /Doc/EdPullDown.DD` is the `adam_compiled_boundary` marker of [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md)), where that investigation measured the slow redraw. The same kernel at 256 MiB passes under WHPX in 28 seconds.
- **Headroom.** At 256 MiB the code pool is 154,676 KiB and at most 46,228 KiB of it was in use at a prompt, the same as at 2048 MiB (45,172 KiB). A prompt snapshot cannot show an earlier peak, but no `OutMem` was thrown in any trace run: the only throws were the deliberate bring-up checks (`TestExc`, `Inner`, `Outer`, `DivZero`).
- **Placement.** Measured load bases: `0xdaae000` at 256 MiB (relocated, since `0x10000000` is the RAM end) and `0x10000000` at 2048 MiB. Both runs passed, so relocation causes no failure.
- **Memory map.** The trace runs' `mmap` lines give the same non-conventional memory at both sizes: `LOADER_DATA` 53.1 MiB (mostly the RAM disk image), `BOOT_SERVICES_DATA` 38.7 MiB, `BOOT_SERVICES_CODE` 4.3 MiB, `RUNTIME_SERVICES_DATA` 2.3 MiB, `LOADER_CODE` 2.0 MiB (the kernel), `ACPI_NON_VOLATILE` 2.0 MiB, `RUNTIME_SERVICES_CODE` 1.0 MiB and `ACPI_RECLAIM` 0.1 MiB. Only `CONVENTIONAL` differs (151.7 against 1943.7 MiB). The 43 MiB of boot-services memory could be reclaimed after `ExitBootServices`; the kernel does not do so, and nothing here needs it.

Gate results on this branch are listed under "Checkpoint".

## The gate

`tools/scripts/test_kernel.py` boots the plain kernel with `TOS_QEMU_ARGS='-m 256'`. `run_kernel.py` puts `-m 2048` first, so QEMU takes the later `-m 256`. The set-up runs under TCG (no `-accel whpx`), with the 150-second timeout of `boot()`. It must log every line of `BRING_UP` and `TASKS` in order, including three `prompt` lines, `42` and `392`, and then:

- `tick: N jiffies in 100 ms` with N from 2 to 101 (TCG loses ticks);
- `sleep: 50 ms took N jiffies` with N from 50 to 52;
- no `panic`, and no `halted` after the last step.

## Memory budget

Sources: `kernel/src/boot.rs`, `kernel/src/mem.rs`, `kernel/src/paging.rs`, `kernel/build.rs`, `kernel/src/task.rs`, the PE header of a debug kernel built in this worktree, `target/esp/TempleOS.IMG` of the main checkout, and the serial logs of recorded runs in sibling worktrees (`target/runs/*/serial.log`, read only).

| Item | Where it comes from | Default (`-m 2048`) | `-m 256` | Scales with RAM? |
|---|---|---|---|---|
| RAM end (`ram_top`) | Highest RAM descriptor, `boot::collect_and_exit` | `0x80000000` | `0x10000000` | yes |
| Conventional memory at the kernel's start (`memory map: ... usable`) | Firmware map after `ExitBootServices` | 1942 to 1945 MB | 151 MB | yes |
| Fixed loss below RAM end | Difference of the two rows above | about 105 MB | about 105 MB | no |
| RAM disk image `TempleOS.IMG` | `boot::load`, `LOADER_DATA` pages; `mkimage.py --free 16` | 55,625,728 bytes (53 MiB) | same | no |
| Kernel image | PE `SizeOfImage` 0x1D8000 (1.8 MiB), debug build; `DYNAMIC_BASE`, 0x20B8 bytes of relocations | measured at its preferred base `0x10000000` (run `20261208-075734-38708-0`) | measured relocated to `0xdaae000` (run `20261208-075647-28436-0`) | no |
| Firmware, boot-services code and data, ACPI, below 1 MB | Not `CONVENTIONAL`, so `mem::init` never reclaims them | the rest of the 105 MB, about 50 MB | same | no |
| Page tables | `paging::init`: 1 PML4, 1 PDPT, 4 directories (the map always covers 4 GB) | 24 KiB | 24 KiB | no |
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
- The kernel's preferred base, `0x10000000` (`kernel/build.rs:1-6`), is exactly the RAM end at 256 MiB, so at that size the firmware cannot load the image there and must relocate it. At other sizes the preferred base is used only when that range is free (`kernel/build.rs:1-3`); RAM size alone does not guarantee it, and other firmware may place the image elsewhere. The kernel row holds the bases measured in the two trace runs of "Result" on this OVMF; other runs need their own measurement.
- `target/kernel.map` gives addresses for the preferred base. Symbolizing a fault dump's `rip` from any run, at any size, therefore needs that run's actual load base: subtract the delta `base - 0x10000000` before looking the address up. Only a `KERNEL_TRACE` build of current main logs the base (`heap use: image <base>..<end>`, see "Diagnostics added"), and only when it reaches a desktop prompt. A run without that line, including every plain run and every historical kernel, has an unknown base, and its `rip` values are not symbolized.
- `boot::load` returns `None` when it cannot allocate the image's pages, and the kernel then logs `no TempleOS.IMG on the boot volume`. That message would hide an allocation failure. Every recorded 256 MiB run logged `RAM disk mounted`, so it did not happen there. At what smaller size it would happen was not measured: it depends on the free, contiguous memory the firmware has left before `ExitBootServices`, which no log records.
- The plain kernel does not log heap use. The `KERNEL_TRACE` diagnostic below logs a snapshot at each prompt; "Result" gives the measured values.

No unchecked size larger than the available memory and no integer problem were found in `boot.rs`, `mem.rs` or `paging.rs`.

## Recorded runs

Serial logs and `run.json` files of `-m 256` runs exist in sibling worktrees (read only, 2026-12-08). All are TCG runs of the plain debug kernel.

| Revision | Contains 9dfc812 (slowdown) | Contains eefab1f (stack fix, #15) | Result |
|---|---|---|---|
| 40e5748 (dirty; main after #12) | yes | no | timed out at 151.8 s while compiling Adam (`file /Adam/Opt/Utils/MakeUtils.HC.Z`); no throw, no panic, no `prompt` |
| ba282b9 (dirty; #15 work in progress) | yes | no (task.rs changes in progress) | passed in 51.9 s |
| f3c9625 (clean) | yes | yes | passed in 51.1 s |
| 5ac9974 (clean) | yes | yes | passed in 49.1 s |
| d7c6abd (clean) | yes | yes | passed in 49.0 s |

Every recorded run, passing or failing, logged `memory map: 107 entries, 151 MB usable, RAM ends at 0x10000000` and `heap: code pool 151 MB, data pool 0 MB`. The run at 5ac9974 logged `tick: 6 jiffies in 100 ms` and `sleep: 50 ms took 50 jiffies`.

The 2026-12-07 failures named in the memory note and in `docs/Phase-5-Remaining.md` left no saved log. The only saved `test_kernel.py` output of that day in the main checkout (`target/tk.out`, 05:58) shows `ok   -m 256`. The reported WHPX failure has no record at all.

## Hypotheses, ranked

Ranked before the reproduction. "Result" confirms hypothesis 1 and finds no evidence for 2 to 5 in the runs it lists.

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

`test_kernel.py` runs every boot as soon as it is loaded, so it cannot be imported. The focused reproduction below reads it instead: it keeps only its imports, its upper-case constants (`BRING_UP`, `KEYS`, `TASKS` and the rest) and its functions, and calls its `boot()` for one machine set-up. `boot()` is the gate's own code: it builds the plain kernel (`KERNEL_FAULT` empty), boots it with `run_kernel.run(150, keys=KEYS)`, which opens the third terminal and types the `42` and `392` lines, and then applies `check()` over `BRING_UP + TASKS` and both `number()` bounds (`tick:` 2 to 101 under TCG and 99 to 101 under WHPX, `sleep:` 50 to 52). Nothing is copied, so the input and checks stay those of the checkout's own `test_kernel.py`. `boot()`, `check()`, `number()`, `BRING_UP`, `KEYS` and `TASKS` are identical in 4267ed2, 40e5748 and current main, so the same file works on all three.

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

Only the plain runs decide pass or fail. A trace build logs more and runs slower, so its pass or fail under the 150-second bound is not a gate result; its lines are the evidence. On current main, `run_kernel.py` also keeps each boot in `target/runs/<id>/` (serial log, `run.json`, kernel map, image hash); in a worktree without `extracted/`, prefix the commands with `TOS_TREE=<main checkout>/extracted/TempleOS`.

### Historical baseline

The baselines are 40e5748 (main after #12: the 9dfc812 slowdown, without the eefab1f stack fix) and 4267ed2 (main after #9, before 9dfc812). Their `run_kernel.py` differs from current main's:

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

Reproduced and attributed (see "Result"); no kernel fix is needed for #16. The unchanged gates pass on this branch (01cbf21, on origin/main 0aa8f14, with the trace-only diagnostics), 2026-12-08:

- `py -I tools/scripts/test_kernel.py`: all fifteen boots ok in 404 s, `-m 256` among them (run `20261208-081323-39844-0`, 46.6 s, under TCG as the gate runs it).
- `py -I tools/scripts/test_kernel_ref.py`: `kernel matches the original: 52 facts`, 78 s.
- `TOS_QEMU_ARGS="-accel whpx" py -I tools/scripts/test_kernel_diff.py`: `kernel differential run ok: 45 programs` (run `20261208-082016-37808-0`), 34 s. It ran under WHPX because the TCG run of this gate also fails on main (CLAUDE.md, "Testing").

All three ran with `KERNEL_TRACE`, `KERNEL_FAULT`, `TOS_TEST_HC`, `TOS_IMAGE` and `TOS_QEMU_ARGS` unset except as shown.
