# Host tools and validation

`py -I tools/scripts/doctor.py` checks this environment and names the fix for each miss.

Environment: Rust stable with the `x86_64-unknown-uefi` target is in `%USERPROFILE%/.cargo/bin`, which a project hook adds to `PATH` for the Bash tool (other shells may lack it). QEMU 11.1.0 is in `C:\Program Files\qemu` (not on `PATH`); its `share/edk2-x86_64-code.fd` is the OVMF firmware. `tools/scripts/tos_ref.py` runs a HolyC file on the original TempleOS (the reference machine) in QEMU and returns its output.

- Concurrent `run_kernel.py` boots in one checkout are safe: each has its own directory under `target/runs/`. Concurrent builds share `target/x86_64-unknown-uefi`, so a session that builds other `KERNEL_FAULT` or `KERNEL_TRACE` settings works in its own worktree.
- Every `run_kernel.run` boot holds one machine-wide VM slot (`run_kernel.Slot`, `TOS_VM_SLOTS`). A script that starts QEMU itself for a gate takes a slot the same way.
- A scenario test that runs boots through `verification.boots` gives each case its own disk copy and output paths. A case that starts from another case's disk names it in `after`. Boots pass `qemu_args` and `build_env` to `run_kernel.run` and never change `os.environ` or shared module globals. Host steps that need such globals, such as `ad7.install`, hold a lock.
- `tools/scripts/redsea_extract.py` is an independent implementation of RedSea and `.Z`. Use its output to check the Rust versions.
- Read the [probe rules](probes/AGENTS.md) for reference output. For SDK or image changes use the [distribution matrix](../../docs/Distribution.md#verification).

In a worktree without `extracted/`, set `TOS_TREE` to a read-only extracted tree. Add `TOS_QEMU_ARGS="-accel whpx"` when a gate is rerun to check a failure.

Keep commands and timings in the [command reference](../../docs/Commands.md). Follow [kernel-gates](../../.agents/skills/templeos-kernel-gates/SKILL.md) for gate selection and retries.

[Claude import](CLAUDE.md)
