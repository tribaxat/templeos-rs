---
paths:
  - "kernel/src/**/*.rs"
  - "klib/src/**/*.rs"
  - "desktop/src/**/*.rs"
  - "holyc/src/**/*.rs"
  - "clippy.toml"
  - "tools/arch/baseline.json"
---

Follow the [architecture rules](../../docs/Architecture.md): crate graph, kernel
layers, hardware access, one `// SAFETY:` comment per unsafe block, no unwrap
outside tests. Run `py -I tools/scripts/arch_check.py` before review.
