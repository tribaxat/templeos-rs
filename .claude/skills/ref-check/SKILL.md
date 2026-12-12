---
name: ref-check
description: Check a question about TempleOS 5.03 behaviour on the reference machine instead of guessing. Use when the original HolyC source does not settle what a function, the compiler or the screen does, when a screen looks wrong or a demo fails on the port, when a review finding claims HolyC behaviour, when porting a function into klib, and when kernel state must be compared with the original.
---

# Reference check

The original source in `extracted/TempleOS/` defines compatibility behaviour, and the reference machine (the original TempleOS 5.03 in QEMU) settles what the source leaves open. Read the original function first; the findings in `docs/reverse-engineering/` summarise and do not replace it.

## Run a program on the original

```sh
py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds] [shots-dir]
```

It prints the program's output as DolDoc text in about 12 seconds. It needs `vm/ref-base.img`, which `py -I tools/scripts/tos_ref.py make-base` installs once (about 4 minutes). With a shots directory, each `shot <name>` line the program writes to port 0xE9 saves the screen there. `TOS_QEMU_ARGS` adds QEMU arguments, for example `-accel whpx`.

Write the program with the Write tool, not through the shell: HolyC sources hold backslashes and control bytes that the Bash tool mangles.

## Rules for the output

- Probe output passes through DolDoc: `$` doubles, and the terminal document keeps about 1000 lines unless the probe calls `DocMax;` or packs several facts per line.
- Print no addresses and no times. They differ between runs and between the two machines.
- A key that differs only through the probe itself is fixed or dropped, with the reason in the commit.

## Which form the check takes

| Purpose | Form |
|---|---|
| One question, once | A scratch `.HC` file and `tos_ref.py run`; state the result and cite it in the commit or the document |
| A function ported into `klib` | A probe in `tools/scripts/probes/` that prints `name(arguments)=result` lines, saved in `klib/tests/ref/`, and a test that recomputes them (`klib/CLAUDE.md`) |
| A compiler back-end change | A program in the differential set; `py -I tools/scripts/diff_ref.py [Name ...]` makes its `.txt` (`holyc/CLAUDE.md`) |
| Kernel state the original also has | `ref key=value` lines from a probe, the same lines logged by the kernel, compared by `py -I tools/scripts/test_kernel_ref.py`; an intended difference goes into that script's `EXPECTED` table with its reason |
| A whole screen or a demo | `tos_ref.py run` with a shots directory, beside `run_kernel.py` with a screenshot path |

Compiler correctness is checked by comparing program output, not machine code. Floating-point results may differ in the last bits (decision 3); nothing else may.

## Before calling something a bug of the port

Run it on the reference machine first. These looked like bugs and were the original's own behaviour: `(U8)` casts, `throw(1)` hanging, `g1[]={...}` failing on 5.03, an empty `Budget` page, and two of seven `code-review` findings.

When the original's behaviour is undefined (an uninitialised variable, for example) and the port legitimately differs, the fix is a minimal patch in `patches/` that reproduces 5.03's observed result, with a "UEFI port" comment and a line in section 5.6 of `docs/RustPort-Plan.md` (decision I44).

## Report

Cite originals as `Kernel/KMain.HC:216`. When something was not run on the reference machine, say that it is unchecked. When the check taught something the findings lack or get wrong, update the matching file in `docs/reverse-engineering/`.
