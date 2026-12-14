# holyc testing rules

These extend "Testing" in the root `AGENTS.md`.

- The 500 `.HC` and 7 `.HH` files from the ISO are the parser's corpus. Account for every file as parsed or rejected by a declaration rule verified on 5.03, with disjoint counts and the rejection diagnostic reported. Rejected files are not parsed successes; do not exempt files by name.
- A back-end change is not done until the differential set (`cargo test -p holyc --test diff`) passes. A new program gets its `.txt` from `diff_ref.py`; it prints no `$`, no addresses or times, and compiles on the original without warnings.

Build with std on the host and no_std for UEFI. Run JIT tests on Windows only. Compare output against the reference machine. Use the [front end](../docs/Track-B-Front-End.md), [back end](../docs/Track-D-Back-End.md) and [compiler findings](../docs/reverse-engineering/04-Compiler.md) for scope, including member metadata, HashFind, register variables and speed steps. Follow the [ABI rules](../kernel/src/api/AGENTS.md) for generated calls.

[Claude import](CLAUDE.md)
