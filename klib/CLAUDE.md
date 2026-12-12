# klib testing rules

These extend "Testing" in the root `CLAUDE.md`.

- A function ported into `klib` gets a probe in `tools/scripts/probes/` that prints `name(arguments)=result` lines on the reference machine, and a test that recomputes the saved lines in `klib/tests/ref/`. Floating-point results may differ in the last bits (decision 3); nothing else may. Compare floats by their bits, so NaN matches NaN.
- Follow the [probe output rules](../tools/scripts/probes/CLAUDE.md) for DolDoc and the [binding rules](../hcbindgen/CLAUDE.md) for generated structs. Keep Print in Rust.
