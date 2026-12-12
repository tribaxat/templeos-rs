---
name: debug-hung-kernel
description: Find where the Rust TempleOS kernel hangs, why it resets or triple faults, or who corrupts memory. Use when a boot stops without output, a gate times out on the branch but not on main, the kernel resets without a message, or data changes that no code path should touch.
---

# Debugging a hung kernel

First make sure the failure belongs to the change: the [kernel-gates](../kernel-gates/SKILL.md) skill says how to rule out a gate that fails on `main` too. Rebuild the image before sampling it; a stale image shows the old bug.

These techniques found the hard bugs of phase 4.

## What every run leaves behind

Each boot of `run_kernel.py` is recorded in `target/runs/<id>/`: `serial.log`, `kernel.map`, `source.diff`, `run.json` and its own `esp/`. `py -I tools/scripts/run_kernel.py --replay target/runs/<id>` boots the recorded kernel, image and firmware again with the same QEMU arguments and keys.

## A reset without a message

Set `TOS_QEMU_ARGS="-d int,cpu_reset"` before `run_kernel.py`. QEMU then logs each interrupt and the register state at the reset.

## A hang

1. Boot the last built image with `-monitor stdio` from a scratch script and wait for the hang.
2. Send `info registers` a dozen times and `x /200gx $rsp`.
3. Map each RIP. `target/kernel.map` names the Rust function. For HolyC code, build with `KERNEL_TRACE=1`: the kernel then logs a `fun <addr> <name>` line for each compiled function, and every throw.
4. Read `cnts.jiffies` twice (its address is in the map). Whether the counter still advances tells a livelock with interrupts off from a deadlock.

## Memory corruption

Dump the page directories with `xp` in the monitor. The tables start at 0x100000 (the address is logged at boot), the directories at 0x102000. Compare the entries with `i*2MB|0x87`. The stride of the damaged entries hints at the writer: 640 is one row of a device context.

## Who writes an address

Set DR0 and DR7 with inline assembly just before `start_os`. DR7 = 0x0009_0002 is an 8-byte write watch. WHPX does not deliver the trap reliably; plain TCG (`TOS_QEMU_ARGS=""`) does, and the #DB fault dump gives the writer's RIP. Remove the watch before the commit.

## Rules that still apply

- A build with `KERNEL_TRACE` or `KERNEL_FAULT` rebuilds the shared `target/x86_64-unknown-uefi`; work in an own worktree when other sessions build in this checkout.
- Write scratch scripts with the Write tool. Heredocs and `-c` one-liners in the Bash tool mangle backslashes.
- An address HolyC asks the kernel to read is checked and throws `'BadAddr'`; a fault inside Rust on such an address is itself a bug to fix.
- When the cause was something the findings lack, record it in `docs/reverse-engineering/03-Kernel.md` or the document of the area.
