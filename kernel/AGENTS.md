# Kernel development

Read the [kernel findings](../docs/reverse-engineering/03-Kernel.md) for compatibility work and the [device and service decisions](../docs/Decision-Index.md) for the subsystem. Read the [API rules](src/api/AGENTS.md) for any HolyC-facing change.

Build the no_std kernel with `-p kernel --target x86_64-unknown-uefi`. Keep port and MMIO access in the module for each device class. Phase 7 drivers and experimental runners require both the matching QEMU model and the corresponding `KERNEL_<NAME>=qemu` build setting. Refuse other builds and devices.

- Kernel state that the original also has (control registers, descriptor tables, page table entries) is compared with the reference machine: print it there from a HolyC probe in `tools/scripts/probes/` as `ref key=value` lines, log the same lines in the kernel, and let `test_kernel_ref.py` compare. An intended difference goes into that script's `EXPECTED` table with its reason.
- A kernel change is not done until `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` pass.
- A kernel gate that fails is rerun on clean `main` (a worktree or `git stash push -u`) and under `TOS_QEMU_ARGS="-accel whpx"` before the change is blamed; TCG runs have failed on `main` itself. Never loosen a timing bound only to make TCG pass. The `kernel-gates` skill has the order.
- Use [kernel-gates](../.agents/skills/templeos-kernel-gates/SKILL.md) before long runs and after rebases. See [host tools](../tools/scripts/AGENTS.md) for worktree and concurrent build setup.

[Claude import](CLAUDE.md)
