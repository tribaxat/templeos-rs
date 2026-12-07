# templeos-rs

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS can run on UEFI-era x86-64 machines.

## Homage

This project is a homage to **Terry A. Davis** (1969–2018), who wrote all of TempleOS alone: the kernel, the HolyC compiler, the editor, the graphics library and every program that ships with it. The original source is the reference for everything here, and the goal is to keep his system running on modern hardware, not to replace it.

## Status

Work in progress. The original desktop boots under UEFI in QEMU; the closing reviews of phase 4 are open.

- `holyc/`: the HolyC compiler crate. All 507 HolyC source files from the TempleOS 5.03 ISO parse, and the back end compiles HolyC to x86-64 and runs it one statement at a time. 45 test programs in `holyc/tests/diff/` print the same bytes as on the original.
- `klib/`: the kernel library ported from HolyC: heap, hash tables, strings, `Print` and `StrScan`, dates, sorting, maths.
- `hcbindgen/`: turns the HolyC class definitions of the kernel headers into Rust structs.
- `kernel/`: the Rust kernel. It boots under UEFI in QEMU to the original TempleOS desktop: it mounts a RedSea RAM disk, compiles Adam at boot with the `holyc` crate, and drives the frame buffer, the PS/2 keyboard and mouse. A command typed in a terminal compiles and runs, and the programs of `Apps/` start.
- `patches/`: the few HolyC files that touched VGA hardware, changed to call the kernel's frame-buffer functions.
- `tools/scripts/`: host tools for the RedSea file system and for running HolyC programs on the original TempleOS in QEMU, which serves as the reference for correct behaviour.

Only the kernel and the compiler are rewritten. Everything above them stays as the original HolyC source, compiled at boot, as on the original system.

## Licence

Public domain, like TempleOS itself. See [LICENSE](../LICENSE).
