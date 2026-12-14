# Generated bindings

- Kernel structs that HolyC code touches must match `Kernel/KernelA.HH` byte for byte. Generate them with `hcbindgen` from the header. Never hand-write or reorder them. One exception stands: the GDT in `kernel/src/cpu.rs` is a hand-written array that follows `CGDT`.
- Regenerate `klib/src/hc.rs` and `kernel/src/exports.rs` only with `sh tools/scripts/gen.sh`: redirecting the generator straight onto a file the build needs empties it.
- Check both sides against the [HolyC ABI](../kernel/src/api/AGENTS.md) and original headers. Use the [compiler findings](../docs/reverse-engineering/04-Compiler.md) for context.

[Claude import](CLAUDE.md)
