# AD5 prototype: host control, candidate B and candidate A build evidence

Status: evidence for issue #36 (AD5). The host control and candidate B ran on 2026-12-08 against `main` at `3425bb1`; candidate A was added on 2026-12-09. They measure routes from the feasibility analysis in [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md), merged with PR #84. The user selected candidate A, Rust for `x86_64-unknown-none` as static PIE ELF, on 2026-12-09 (D15). The kernel-entry ABI is not selected here; AD6 owns it.

What this evidence is and is not:

- The application logic ran on the development host only, as a Windows executable (candidate host control). No VM, QEMU, reference machine or guest ran anything.
- The candidate B image (`x86_64-unknown-uefi`, PE32+) was built and inspected statically. It has never been loaded or booted, and no loader for it exists in the kernel.
- The service table `Svc` in `tools/prototypes/ad5/app.rs` is an experimental local adapter for this measurement. It is not a settled interface. No loader, kernel code or other consumer may depend on it before a reviewed AD5 selection.
- Issue #35 (AD4) still gates prototype implementation in the guest, integrated acceptance and AD5 completion. Its host-only recovery PR does not complete it. This slice uses none of the unmerged process contracts of #37 or #38.
- The candidate A image (`x86_64-unknown-none`, static PIE ELF) was built and its headers checked after the user approved the target on 2026-12-09. It has never been loaded or run either.

## Files

| File | Role |
|---|---|
| `tools/prototypes/ad5/app.rs` | The application, `#![no_std]`, no allocator, no dependencies. Reads `Proto.TXT` into a 256-byte stack buffer, draws its first line (at most 80 bytes, bytes outside 0x20 to 0x7E become `?`) and `press a key`, waits for one key, draws `key 0x....` and returns a status: 0 done, 1 no file, 2 rejected table, 3 no key |
| `tools/prototypes/ad5/host.rs` | Host control: provides `Svc` with `std` on Windows. `write_text` prints `text x y: ...` and rejects cells outside 80x60. `read_file` accepts names of 1 to 37 bytes of letters, digits, `.` and `_` under the given root, reads at most `cap` bytes of the file and copies them. `next_key` reads one byte of standard input, -1 at end of input. `exit` ends the process with the status |
| `tools/prototypes/ad5/uefi.rs` | Candidate B: `#![no_std]`, `#![no_main]`, a looping `#[panic_handler]`, and the entry `proto_main(svc)` that rejects NULL and calls `svc.exit(run(svc))` |
| `tools/prototypes/ad5/run.py` | Builds both, runs the host cases, checks that the map names `proto_main` and the entry point, writes the `dumpbin` reports, and exits 1 if any build, case, map check or `dumpbin` run fails. A missing `dumpbin` is reported as a skip, not a failure |

Outputs go to `target/ad5/` (ignored by git). Nothing in the Cargo workspace, kernel, exports or shared plans changed; the builds call `rustc` directly.

## Command and results

```sh
py -I tools/prototypes/ad5/run.py
```

Run on the development host (Windows 11, `rustc 1.100.1 (20ddd0171 2026-11-25)`, MSVC Build Tools 14.44.35207 `link.exe` for the host binary, `rust-lld` for the UEFI image). The script ran these `rustc` lines, each with `--edition 2024 -O -g`; times are one run's wall clock:

| Build | Arguments | Result |
|---|---|---|
| app (host) | `--crate-type rlib --crate-name app` | exit 0, 174 ms |
| host control | `--extern app=target/ad5/host/libapp.rlib -o target/ad5/host/proto_host.exe host.rs` | exit 0, 393 ms |
| app (UEFI) | `--target x86_64-unknown-uefi --crate-type rlib --crate-name app` | exit 0, 122 ms |
| UEFI image | `--target x86_64-unknown-uefi --extern app=... -C link-arg=/entry:proto_main -C link-arg=/MAP:target/ad5/uefi/proto.map -o target/ad5/uefi/proto.efi uefi.rs` | exit 0, 165 ms |

Host cases, all passed. Standard output lines and exit status are compared exactly; for no-args, standard output must also be empty and standard error exactly the usage line:

| Case | Input | Exit | Shown |
|---|---|---|---|
| normal | `Hello AD5\nsecond line\n`, key `a` | 0 | `Hello AD5`, `press a key`, `key 0x0061` |
| missing-file | no `Proto.TXT` | 1 | `no file` |
| no-key | `Hi\n`, empty standard input | 3 | `Hi`, `press a key`, `no key` |
| bad-version | table version 2 | 2 | nothing |
| long-line | 200 `x`, no newline | 0 | first 80 `x` |
| non-ascii | UTF-8 `café`, a tab, `ok` | 0 | `caf???ok` (two bytes of `é` and the tab) |
| over-buffer | `big\n` plus 1,000 bytes | 0 | `big`; the host adapter reads only the first 256 bytes, the application's buffer size |
| empty-file | 0 bytes, key CR | 0 | an empty line, `key 0x000d` |
| no-args | no root argument | 64 | usage on standard error |

Not exercised: the host adapter's own rejections of a bad name, NULL pointers and an out-of-range cell, because the application never sends them. A panic in the application was not provoked.

## Candidate B image, static inspection

From `dumpbin /headers`, `/imports` and `/relocations` (MSVC Build Tools) and the `lld-link` map:

- Size: `proto.efi` 6,656 bytes; debug information is in the separate `proto.pdb` (421,888 bytes), referenced by an RSDS CodeView record.
- Machine x64, subsystem 10 (EFI Application), entry `proto_main` at RVA 0x1010; the map names `proto_main` at `0001:00000010`, address `0x140001010`, so a fault address can be resolved from the map without the PDB.
- Image base `0x140000000`, the `lld-link` default, with Dynamic base, High Entropy VA and NX set. Kernel decision I23 records why that base is unusable for the kernel; an application loader would have to relocate every image.
- Sections: `.text` 0xCBD bytes, `.rdata` 0x26A, `.eh_fram` 0x40, `.reloc` 0x18. The image keeps unwind data although the panic strategy is `abort`.
- Imports: none. Relocations: two `DIR64` entries, one in `.rdata` and one in `.eh_fram` whose target is 0. A loader must apply `DIR64` and accept or reject that null-target entry deliberately.

The host control, by contrast, depends on `KERNEL32.dll`, `ntdll.dll`, `VCRUNTIME140.dll` and seven `api-ms-win-*` DLLs (`dumpbin /dependents`), is 169,984 bytes with a PDB of about 1.6 MB, and says nothing about guest size.

## What this tells the candidate evaluation

- Runtime: the application needs only `core`; no `alloc`, no `std`, no allocator and no unwinding. A no_std application with a 256-byte buffer is enough for this behaviour; real applications will need an allocator, which this did not measure.
- Panic: candidate B uses the target's `abort` strategy and an application-supplied handler; the host control uses `std`'s. The same `app.rs` built for both without change.
- Calling convention: on both Windows and UEFI targets `extern "C"` is Microsoft x64, so the table worked unchanged on the host. Candidate A's `extern "C"` would be System V; this run gives no evidence for it.
- Licensing: no crate was added. Runtime code in the UEFI image comes from the Rust toolchain's `core` (MIT OR Apache-2.0) and `compiler_builtins`, whose manifest states `MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0)` because it includes code derived from LLVM's compiler-rt ([its Cargo.toml](https://github.com/rust-lang/compiler-builtins/blob/main/compiler-builtins/Cargo.toml), read on 2026-12-08 at the current `main`, version 0.1.160; the version in this toolchain was not checked, since its source is not installed). The build tools, `rustc`/LLVM and LLD (Apache-2.0 WITH LLVM-exception), produce the image but are not part of it.
- Debugging: map and PDB give symbol and source mapping on the host. No guest debugger or fault-dump path was tried.
- Unicode: none; the shortcut in `app.rs` turns non-ASCII bytes into `?`.
- Native compiler later: unchanged from the feasibility analysis; this build used the host's `rustc`, LLVM and LLD.

## Remaining before AD5 can complete

1. #35 accepted and merged; then the base is updated.
2. Review of this evidence. The feasibility analysis is merged (PR #84, `3425bb1`); its deferred low findings F1 to F3 remain with the #36 owner.
3. Done: the user selected candidate A on 2026-12-09 and approved the target (D15 in section 10 of `RustPort-Plan.md`). Its build evidence is in "Candidate A image" below.
4. A kernel loader and the four services in a development ring-0 build, the prototype run in QEMU with its serial log and screenshot, the loader's rejection cases, and a fault resolved from the map. None of this exists.
5. Done: the selection is D15.

## Candidate A image (selected), static inspection

Built on 2026-12-09 with the same `rustc 1.100.1` after `rustup target add x86_64-unknown-none`. `tools/prototypes/ad5/elf.rs` is the entry wrapper, the same as `uefi.rs`; `app.rs` built unchanged. Both `rustc` lines use `--target x86_64-unknown-none -C code-model=small -C relocation-model=pie`; the image adds `-C link-arg=--entry=proto_main -C link-arg=--no-dynamic-linker -C link-arg=-pie -C link-arg=-Map=...`. `run.py` checks the image itself, since no `readelf` is installed. Its `check_elf` applies the loader rules a candidate A loader would: ELF64 little-endian identification, header and table sizes, every table and segment inside the file, then the runtime metadata through `PT_DYNAMIC` only, ignoring section headers. It rejects `PT_INTERP`, `DT_NEEDED`, `DT_TEXTREL`, REL, RELR and PLT relocation tables, and any RELA entry that is not `R_X86_64_RELATIVE`. It then builds eight bad variants of the image in memory and requires each to be rejected: bad magic, ELFCLASS32, big-endian, a truncated section-header table, `DT_NEEDED` and an `R_X86_64_64` relocation each without section headers, a `DT_REL` table, and `PT_INTERP`. All eight were rejected on 2026-12-09. The good image gave:

- ELF type 3 (`ET_DYN`), machine 0x3E, entry 0x1540, which the map names as `proto_main` and which lies in an executable `PT_LOAD` segment.
- Three `PT_LOAD` segments with 4,881 bytes of file content; the file is 726,456 bytes because it keeps DWARF from `-g`.
- No `PT_INTERP` and no `DT_NEEDED`. Nine relocations, all `R_X86_64_RELATIVE`, so a loader needs to apply only base plus addend.
- The explicit `code-model=small` linked without error; the target's default `kernel` model was not tried.
- `extern "C"` on this target is System V, so the prototype's `Svc` table would not match a Microsoft x64 caller. That does not matter for the selection: AD6 defines the kernel entry for protected processes, and the table is a prototype transport only.

The image has never been loaded or run. Nothing in the kernel can load it yet (step 4).

## Validation of this slice

Run: the command above (all builds, cases, the map check and three `dumpbin` runs passed, `failed checks: 0`); the same script with `dumpbin` pointed at a missing input file by a temporary, uncommitted edit, which reported `LNK1181` and exit 1181 for each of the three runs and exited 1 (an unknown `dumpbin` option is not a usable failure test: `dumpbin` ignores it and exits 0); `dumpbin /dependents` on the host binary; `rustfmt --edition 2024 --check`; and `git diff --check`. Files are LF. Not run: `cargo` gates (no workspace crate changed), any kernel gate, any VM.
