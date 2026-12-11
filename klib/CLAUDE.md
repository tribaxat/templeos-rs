# klib testing rules

These extend "Testing" in the root `CLAUDE.md`.

- A function ported into `klib` gets a probe in `tools/scripts/probes/` that prints `name(arguments)=result` lines on the reference machine, and a test that recomputes the saved lines in `klib/tests/ref/`. Floating-point results may differ in the last bits (decision 3); nothing else may. Compare floats by their bits, so NaN matches NaN.
- Probe output passes through DolDoc: `$` doubles, and the terminal document keeps about 1000 lines unless the probe calls `DocMax;` or packs several facts per line. A probe key that differs only through the probe itself is fixed or dropped, with the reason in the commit.
