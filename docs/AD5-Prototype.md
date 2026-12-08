# AD5 prototype: host control and candidate B build evidence

Status: an independent preparation slice for issue #36 (AD5), run on 2026-12-08 against `main` at `14d1ea5`. It measures one already-installed route from the feasibility analysis in draft PR #84 (`docs/AD5-Application-Feasibility.md`, unreviewed). It selects no production language, executable format or ABI.

What this evidence is and is not:

- The application logic ran on the development host only, as a Windows executable (candidate host control). No VM, QEMU, reference machine or guest ran anything.
- The candidate B image (`x86_64-unknown-uefi`, PE32+) was built and inspected statically. It has never been loaded or booted, and no loader for it exists in the kernel.
- The service table `Svc` in `tools/prototypes/ad5/app.rs` is an experimental local adapter for this measurement. It is not a settled interface. No loader, kernel code or other consumer may depend on it before a reviewed AD5 selection.
- Issue #35 (AD4) still gates prototype implementation in the guest, integrated acceptance and AD5 completion. Its host-only recovery PR does not complete it. This slice uses none of the unmerged process contracts of #37 or #38.
- Candidate A needs the `x86_64-unknown-none` target, whose `core` and `alloc` are not installed (`rustup show` lists only `x86_64-pc-windows-msvc` and `x86_64-unknown-uefi`). Adding it needs approval that has not been given, so candidate A was not built.

## Files

| File | Role |
|---|---|
| `tools/prototypes/ad5/app.rs` | The application, `#![no_std]`, no allocator, no dependencies. Reads `Proto.TXT` into a 256-byte stack buffer, draws its first line (at most 80 bytes, bytes outside 0x20 to 0x7E become `?`) and `press a key`, waits for one key, draws `key 0x....` and returns a status: 0 done, 1 no file, 2 rejected table, 3 no key |
| `tools/prototypes/ad5/host.rs` | Host control: provides `Svc` with `std` on Windows. `write_text` prints `text x y: ...` and rejects cells outside 80x60. `read_file` accepts names of 1 to 37 bytes of letters, digits, `.` and `_` under the given root and copies at most `cap` bytes. `next_key` reads one byte of standard input, -1 at end of input. `exit` ends the process with the status |
| `tools/prototypes/ad5/uefi.rs` | Candidate B: `#![no_std]`, `#![no_main]`, a looping `#[panic_handler]`, and the entry `proto_main(svc)` that rejects NULL and calls `svc.exit(run(svc))` |
| `tools/prototypes/ad5/run.py` | Builds both, runs the host cases, writes the map and `dumpbin` reports, exits 1 on any failure |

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

Host cases, all passed (output lines and exit status compared exactly):

| Case | Input | Exit | Shown |
|---|---|---|---|
| normal | `Hello AD5\nsecond line\n`, key `a` | 0 | `Hello AD5`, `press a key`, `key 0x0061` |
| missing-file | no `Proto.TXT` | 1 | `no file` |
| no-key | `Hi\n`, empty standard input | 3 | `Hi`, `press a key`, `no key` |
| bad-version | table version 2 | 2 | nothing |
| long-line | 200 `x`, no newline | 0 | first 80 `x` |
| non-ascii | UTF-8 `café`, a tab, `ok` | 0 | `caf???ok` (two bytes of `é` and the tab) |
| over-buffer | `big\n` plus 1,000 bytes | 0 | `big`; the read stops at the 256-byte buffer |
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

The host control, by contrast, depends on `KERNEL32.dll`, `ntdll.dll`, `VCRUNTIME140.dll` and seven `api-ms-win-*` DLLs (`dumpbin /dependents`), is 169,472 bytes with a 1,601,536-byte PDB, and says nothing about guest size.

## What this tells the candidate evaluation

- Runtime: the application needs only `core`; no `alloc`, no `std`, no allocator and no unwinding. A no_std application with a 256-byte buffer is enough for this behaviour; real applications will need an allocator, which this did not measure.
- Panic: candidate B uses the target's `abort` strategy and an application-supplied handler; the host control uses `std`'s. The same `app.rs` built for both without change.
- Calling convention: on both Windows and UEFI targets `extern "C"` is Microsoft x64, so the table worked unchanged on the host. Candidate A's `extern "C"` would be System V; this run gives no evidence for it.
- Licensing: only the Rust toolchain's `core` and `compiler_builtins` (MIT OR Apache-2.0) and LLD (Apache-2.0 WITH LLVM-exception) are in the UEFI image; no crate was added.
- Debugging: map and PDB give symbol and source mapping on the host. No guest debugger or fault-dump path was tried.
- Unicode: none; the shortcut in `app.rs` turns non-ASCII bytes into `?`.
- Native compiler later: unchanged from the feasibility analysis; this build used the host's `rustc`, LLVM and LLD.

## Remaining before AD5 can complete

1. #35 accepted and merged; then the base is updated.
2. Review of the feasibility analysis (PR #84) and of this evidence.
3. A decision on adding `x86_64-unknown-none` (candidate A), or on another route, before a production target is chosen.
4. A kernel loader and the four services in a development ring-0 build, the prototype run in QEMU with its serial log and screenshot, the loader's rejection cases, and a fault resolved from the map. None of this exists.
5. The selection recorded in section 10 of `RustPort-Plan.md`.

## Validation of this slice

Run: the command above (all builds and cases passed, `failed cases: 0`), `dumpbin /dependents` on the host binary, and `git diff --check`. Files are LF. Not run: `cargo` gates (no workspace crate changed), any kernel gate, any VM.
