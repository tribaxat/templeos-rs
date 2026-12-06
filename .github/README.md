# templeos-rs

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS can run on UEFI-era x86-64 machines.

## Homage

This project is a homage to **Terry A. Davis** (1969–2018), who wrote all of TempleOS alone: the kernel, the HolyC compiler, the editor, the graphics library and every program that ships with it. The original source is the reference for everything here, and the goal is to keep his system running on modern hardware, not to replace it.

## Status

Work in progress. Nothing boots yet.

- `holyc/`: the HolyC compiler crate. So far it has a source reader and a lexer; all 507 HolyC source files from the TempleOS 5.03 ISO lex.
- `tools/scripts/`: host tools for the RedSea file system and for running HolyC programs on the original TempleOS in QEMU, which serves as the reference for correct behaviour.

Only the kernel and the compiler are rewritten. Everything above them stays as the original HolyC source, compiled at boot, as on the original system.

## Licence

Public domain, like TempleOS itself. See [LICENSE](../LICENSE).
