# G8-lowmem: the 256 MiB boot gate

This document belongs to issue #16. It holds the memory budget of a 256 MiB guest, the ranked hypotheses for the `-m 256` failure of `test_kernel.py`, and the exact reproduction. It is an analysis slice: no VM was booted for it, because another task held the VM lease. The reproduction and the verdict are still to be run (see "Checkpoint").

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
| Kernel image | PE `SizeOfImage` 0x1D8000 (1.8 MiB), debug build; `DYNAMIC_BASE`, 0x20B8 bytes of relocations | at its preferred base `0x10000000` | relocated by the firmware: `0x10000000` is the RAM end | no |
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
- The kernel's preferred base, `0x10000000` (`kernel/build.rs`), is exactly the RAM end at 256 MiB. The firmware therefore relocates the image there and nowhere else. `target/kernel.map` gives addresses for the preferred base, so a fault dump's `rip` from a 256 MiB run must first be moved by the relocation delta.
- `boot::load` returns `None` when it cannot allocate the image's pages, and the kernel then logs `no TempleOS.IMG on the boot volume`. That message would hide an allocation failure. With 53 MiB of image and about 200 MB free before `ExitBootServices`, this is not reached at 256 MiB; it would be below about 160 MiB.
- The heap use at the prompt is not logged by the plain kernel, so the true headroom at 256 MiB is not known yet. The diagnostic below adds it.

No unchecked size larger than the available memory and no integer problem were found in `boot.rs`, `mem.rs` or `paging.rs`, so this slice fixes nothing.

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

1. **Test-harness timing under TCG (most likely).** The set-up runs without WHPX and inherits the 150-second bound. Between 7b8cfd9 and 9dfc812 every TCG boot slowed by tens of seconds ([TCG-Boot-Investigation.md](TCG-Boot-Investigation.md)); eefab1f fixed it. The one failing log stops in the middle of Adam's compilation with no error, which is what a slow run looks like, and runs with the fix finish in about 50 seconds.
   Confirms it: on 40e5748, `-m 256` under TCG times out at a different file each run, without `throw` lines in a `KERNEL_TRACE` build, while `-m 256 -accel whpx` on the same revision reaches the prompts; on current main, the unchanged gate passes.
2. **Allocation failure in the 151 MB heap.** Every task now holds a stack block of about 513 KiB, and the compiler, line tables and debugger structures grew in 9dfc812. A caught `'OutMem'` in a task could stall it without a panic.
   Confirms it: `throw OutMem in <task>` in a `KERNEL_TRACE` log, or a `heap use:` line before the last `prompt` within a few MB of the pool size. Rules it out: the code pool use at the third `prompt` is far below 151 MB.
3. **Intermittent terminal stall, not memory.** The stall of section 2 of [Phase-5-Remaining.md](Phase-5-Remaining.md) leaves a terminal at its prompt with typed text never compiled. That fits a single unrecorded WHPX failure better than memory does.
   Confirms it: three `prompt` lines but no `42` or `392`, and the same failure at `-m 2048` with the same frequency.
4. **The tick bound.** TCG on a Windows host loses ticks; a 256 MiB run logged 6. A run with fewer than 2 fails with `'tick: (\d+) jiffies in 100 ms' must give 2 to 101`.
   Confirms it: that exact failure message. It is not memory related and the bound is not to be loosened.
5. **Image placement (least likely).** The kernel is relocated at 256 MiB only. Absolute addresses taken from `target/kernel.map` or any code that assumed the preferred base would break there. No such code was found: `mem::image()` reads the loaded base, and the code floor saturates to 1 MB.
   Confirms it: a fault or triple fault at 256 MiB that never happens at 2048 MiB, at the same point of every run, with a `heap use: image` base different from `0x10000000`.

## Diagnostics added

Both are logged only when the kernel is built with `KERNEL_TRACE` set, so plain gates are unchanged:

- `boot::BootInfo::log` dumps every firmware descriptor after `memory map:` as `mmap <TYPE> <start> <pages> pages`.
- `mem::log_use`, called just before each desktop `prompt` line, logs `heap use: image <start>..<end>, code pool <used> of <total> KB`.

`KERNEL_TRACE` also logs every throw (`throw OutMem in ...`) and every HolyC function address. It changes timing slightly, so the plain runs decide pass or fail and the trace runs give the evidence.

## Reproduction

Run one VM at a time. Clear `KERNEL_FAULT` and `TOS_TEST_HC`. In a worktree without `extracted/`, set `TOS_TREE` to the main checkout's `extracted/TempleOS`. Keep each `target/runs/<id>/` directory (serial log, `run.json`, kernel map, image hash).

Current main, in this worktree (Git Bash):

```sh
# The unchanged gate: all fifteen boots, the -m 256 set-up among them (about 6 minutes)
py -I tools/scripts/test_kernel.py
# The set-up alone, as the gate runs it (TCG), then under WHPX, then the default size as the control
TOS_QEMU_ARGS="-m 256" py -I tools/scripts/run_kernel.py 150
TOS_QEMU_ARGS="-m 256 -accel whpx" py -I tools/scripts/run_kernel.py 150
TOS_QEMU_ARGS="" py -I tools/scripts/run_kernel.py 150
# Evidence runs: memory map, heap use at each prompt, every throw
KERNEL_TRACE=1 TOS_QEMU_ARGS="-m 256" py -I tools/scripts/run_kernel.py 150
KERNEL_TRACE=1 TOS_QEMU_ARGS="-m 256 -accel whpx" py -I tools/scripts/run_kernel.py 150
KERNEL_TRACE=1 TOS_QEMU_ARGS="" py -I tools/scripts/run_kernel.py 150
```

Historical baseline: 40e5748 (main after #12, with the slowdown and without the stack fix) and 4267ed2 (main after #9, before 9dfc812). Their `run_kernel.py` predates `TOS_TREE` and the per-run directories, so use a separate worktree with the reference tree available as `extracted/`, and copy each `target/serial.log` away after a run:

```sh
git worktree add ../g8-lowmem-base-40e5748 40e5748
git worktree add ../g8-lowmem-base-4267ed2 4267ed2
# in each of them, three times each, saving target/serial.log between runs:
TOS_QEMU_ARGS="-m 256" py -I tools/scripts/run_kernel.py 150
TOS_QEMU_ARGS="-m 256 -accel whpx" py -I tools/scripts/run_kernel.py 150
TOS_QEMU_ARGS="" py -I tools/scripts/run_kernel.py 150
```

The historical kernels lack the diagnostics above. For milestone times at each revision, use the `target/time_boot.py` wrapper of [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md) with `TOS_QEMU_ARGS='-m 256'`.

## What to capture

From every run, plain or traced:

- `memory map: N entries, M MB usable, RAM ends at ...` and `heap: code pool ... MB, data pool ... MB`;
- `tick: N jiffies in 100 ms` and `sleep: 50 ms took N jiffies`;
- the last `file /...` line and the count of `prompt` lines, `42` and `392`;
- the result and duration in `run.json` (`timed_out`, `seconds`), or the `FAILED [-m 256]: ...` line of `test_kernel.py`;
- any `fault`, `Panic`, `panic` or `no TempleOS.IMG` line.

From the `KERNEL_TRACE` runs, in addition:

- every `mmap` line, to compare the descriptor types and sizes of 256 and 2048 MiB;
- every `heap use:` line, which gives the kernel's load address and the code pool use at each prompt;
- every `throw` line, `OutMem` above all.

## Checkpoint

Done in this slice: the budget, the hypotheses, the two trace diagnostics and the reproduction plan. Next, once the VM lease frees: run the reproduction on current main and on 40e5748 and 4267ed2, decide between hypotheses 1 to 5 from the captured lines, then either fix the cause with a regression test and pass the unchanged `test_kernel.py`, or record the precise unresolved blocker here.
