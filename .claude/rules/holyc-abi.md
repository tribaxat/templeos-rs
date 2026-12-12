---
paths:
  - "kernel/src/api/**/*.rs"
  - "kernel/exports.txt"
  - "hcbindgen/src/**/*.rs"
  - "patches/Kernel/**/*.HH"
  - "tools/scripts/gen.sh"
---

Read the [callback rules](../../kernel/src/api/CLAUDE.md) and
[binding rules](../../hcbindgen/CLAUDE.md). Check exported names, stack
arguments, layout and throw safety against the original headers. Review
both sides of any changed boundary, including generated wrappers.
