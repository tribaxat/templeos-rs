# templeos-rs

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS can run on UEFI-era x86-64 machines.

## Homage

This project is a homage to **Terry A. Davis** (1969–2018), who wrote all of TempleOS alone: the kernel, the HolyC compiler, the editor, the graphics library and every program that ships with it. The original source defines the compatibility environment, which keeps his system running on modern hardware. A separate planned modern environment builds on that foundation.

## Status

Work in progress. Phases 0 to 7 are done: the original desktop boots under UEFI in QEMU on several cores, and in QEMU it installs to and boots from an NVMe disk with a USB keyboard as the only input, and the USB mouse works on the same USB-only desktop. Real hardware (phase 8) is not yet tested.

- `holyc/`: the HolyC compiler crate. All 507 HolyC source files from the TempleOS 5.03 ISO parse, and the back end compiles HolyC to x86-64 and runs it one statement at a time. 45 test programs in `holyc/tests/diff/` print the same bytes as on the original.
- `klib/`: the kernel library ported from HolyC: heap, hash tables, strings, `Print` and `StrScan`, dates, sorting, maths.
- `hcbindgen/`: turns the HolyC class definitions of the kernel headers into Rust structs.
- `kernel/`: the Rust kernel. It boots under UEFI in QEMU to the original TempleOS desktop: it mounts a RedSea RAM disk, compiles Adam at boot with the `holyc` crate, and drives the frame buffer, the PS/2 keyboard and mouse. A command typed in a terminal compiles and runs, and the programs of `Apps/` start.
- `patches/`: the few HolyC files that touched VGA hardware, changed to call the kernel's frame-buffer functions.
- `tools/scripts/`: host tools for the RedSea file system and for running HolyC programs on the original TempleOS in QEMU, which serves as the reference for correct behaviour.

In the compatibility environment, only the kernel and compiler are rewritten. Adam stays in HolyC and compiles at boot; applications and demos compile when loaded.

## Roadmap

The [implementation plan](../docs/Implementation-Plan.md) retains the original desktop, multicore, modern drivers and hardware-validation milestones. The [agent-first desktop plan](../docs/Agent-Desktop-Plan.md) adds a separate modern environment with UNIX-style tools, a higher-resolution desktop, protected applications, networking and an integrated coding agent. These additions are planned, not implemented.

The new work expands host-assisted development first, then moves agent orchestration and workspace tools into the OS. Later gates add local application compilation and recovery from failed updates. Desktop and application languages will be selected by fit; they are not restricted to Rust or HolyC. See the [architecture and decisions](../docs/RustPort-Plan.md) and [project guide](../CLAUDE.md).

## Licence

Public domain, like TempleOS itself. See [LICENSE](../LICENSE).
