# Compatibility patches

- Changes to files under `Adam/`, `Apps/` or `Demo/` are limited to the hardware-touching files listed in section 5.6 of the plan, and to minimal fixes of undefined behaviour in the original (such as an uninitialised variable) where the port's compiler legitimately gives a different result. Such a fix reproduces 5.03's observed behaviour, carries a "UEFI port" comment and is listed in 5.6 (decision I44, approved 2026-12-09). Keep our patched copies outside `extracted/`.

Verify the observed result using [ref-check](../.agents/skills/templeos-ref-check/SKILL.md). Document each exception in section 5.6 of the [port plan](../docs/RustPort-Plan.md). See [Layout](../docs/Layout.md) for the image overlay.

[Claude import](CLAUDE.md)
