# templeos-rs

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS can run on UEFI-era x86-64 machines.

## Homage

This project is a homage to **Terry A. Davis** (1969–2018), who wrote the original TempleOS, including the kernel, HolyC compiler, editor, graphics library and bundled programs. His source defines the compatibility environment. The modern environment builds on that foundation.

## Status

The base OS, compiler, desktop and tools share one repository. The [distribution guide](../docs/Distribution.md) explains how to choose an image or build a guest application outside the checkout.

Work in progress. Phases 0 to 7 are done: the original desktop boots under UEFI in QEMU on several cores, and in QEMU it installs to and boots from an NVMe disk with a USB keyboard as the only input, and the USB mouse works on the same USB-only desktop. Real hardware (phase 8) is not yet tested.

- `holyc/`: the HolyC compiler crate. All 507 HolyC source files from the TempleOS 5.03 ISO parse, and the back end compiles HolyC to x86-64 and runs it one statement at a time. 45 test programs in `holyc/tests/diff/` print the same bytes as on the original.
- `klib/`: the kernel library ported from HolyC: heap, hash tables, strings, `Print` and `StrScan`, dates, sorting, maths.
- `hcbindgen/`: turns the HolyC class definitions of the kernel headers into Rust structs.
- `kernel/`: the Rust kernel. It boots under UEFI in QEMU to the original TempleOS desktop: it mounts a RedSea RAM disk, compiles Adam at boot with the `holyc` crate, and drives the frame buffer, the PS/2 keyboard and mouse. A command typed in a terminal compiles and runs, and the programs of `Apps/` start.
- `patches/`: the few HolyC files that touched VGA hardware, changed to call the kernel's frame-buffer functions.
- `tools/scripts/`: host tools for the RedSea file system and for running HolyC programs on the original TempleOS in QEMU, which serves as the reference for correct behaviour.

In the compatibility environment, only the kernel and compiler are rewritten. Adam stays in HolyC and compiles at boot; applications and demos compile when loaded.

## Roadmap

The [implementation plan](../docs/Implementation-Plan.md) covers the original desktop, multicore support, drivers and hardware validation. The [modern desktop](../docs/Agent-Desktop-Plan.md) runs protected applications in QEMU and includes a terminal, editor, UNIX-style tools and an agent panel.

The guest can [compile applications](../docs/AD17-Build.md), [export packages](../docs/AD18-Packages.md) and [recover from failed updates](../docs/AD19-Update.md). Phase 13 integrates these features in QEMU. See the [architecture and decisions](../docs/RustPort-Plan.md) and [project guide](../AGENTS.md).

## Licence

The project's own code is in the public domain, like TempleOS itself. See [LICENSE](../LICENSE). The images and the SDK also contain third-party libraries and fonts under their own permissive licences and the MPL-2.0. See [THIRD-PARTY-LICENSES.txt](../THIRD-PARTY-LICENSES.txt).
