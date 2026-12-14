---
paths:
  - "**/Cargo.toml"
  - "Cargo.lock"
---

Check the [approved dependency scopes](../../AGENTS.md#decisions-already-made)
before changing versions or features. Ask before adding an unapproved dependency.
Inspect the resolved graph and lockfile diff. Keep tls and wasirt outside
the kernel graph and preserve the UEFI-only workspace exclusions.
