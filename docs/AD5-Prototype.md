# AD5 prototype: host control, candidate builds, and the selected image run in the kernel

Status: evidence for issue #36 (AD5). The host control and candidate B ran on 2026-12-08 against `main` at `3425bb1`; candidate A was added on 2026-12-09. They measure routes from the feasibility analysis in [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md), merged with PR #84. The user selected candidate A, Rust for `x86_64-unknown-none` as static PIE ELF, on 2026-12-09 (D15). On 2026-12-09 the candidate A image ran in the kernel under QEMU ("Run in the kernel" below): it drew text, read a key and a file, and exited. The kernel-entry ABI is not selected here; AD6 owns it.

What this evidence is and is not:

- The application logic ran on the development host as a Windows executable (the host control), and the candidate A image ran in the kernel under QEMU with WHPX, in a debug build with `KERNEL_AD5=qemu` only. The reference machine ran nothing; the original has no such programs.
- The candidate B image (`x86_64-unknown-uefi`, PE32+) was built and inspected statically. It has never been loaded or booted, and no loader for it exists in the kernel.
- The service table `Svc` in `tools/prototypes/ad5/app.rs` is an experimental adapter for this measurement. It is not a settled interface. The kernel's experimental runner (`kernel/src/ad5.rs`, I51) is its only consumer; AD6 defines the kernel entry and AD7 the loader, and neither may treat this table as a contract.
- Issue #35 (AD4) is merged (PR #193). The kernel run uses none of the unmerged process or loader contracts of #37 or #38 (PRs #134 and #136).
- The candidate B image was never loaded. The candidate A image runs in ring 0 in the kernel's address space without isolation: the run proves the toolchain, the format and the four services, not protection.

## Files

| File | Role |
|---|---|
| `tools/prototypes/ad5/app.rs` | The application, `#![no_std]`, no allocator, no dependencies. Reads `Proto.TXT` into a 256-byte stack buffer, draws its first line (at most 80 bytes, bytes outside 0x20 to 0x7E become `?`) and `press a key`, waits for one key, draws `key 0x....` and returns a status: 0 done, 1 no file, 2 rejected table, 3 no key |
| `tools/prototypes/ad5/host.rs` | Host control: provides `Svc` with `std` on Windows. `write_text` prints `text x y: ...` and rejects cells outside 80x60. `read_file` accepts names of 1 to 37 bytes of letters, digits, `.` and `_` under the given root, reads at most `cap` bytes of the file and copies them. `next_key` reads one byte of standard input, -1 at end of input. `exit` ends the process with the status |
| `tools/prototypes/ad5/uefi.rs` | Candidate B: `#![no_std]`, `#![no_main]`, a looping `#[panic_handler]`, and the entry `proto_main(svc)` that rejects NULL and calls `svc.exit(run(svc))` |
| `tools/prototypes/ad5/elf.rs` | Candidate A: the same entry wrapper for `x86_64-unknown-none`; `extern "C"` is System V there |
| `klib/src/elf.rs` | The D15 image checker and relocator, with host tests: a synthetic image loads and relocates, 24 bad variants are rejected, and every truncation is rejected, and 1,120 single-byte mutations end in an error or a load, never a panic |
| `kernel/src/ad5.rs` | The experimental runner, compiled in but reachable only in a debug `KERNEL_AD5=qemu` build (I51) |
| `tools/scripts/test_ad5.py` | Runs `run.py`, then boots the runner on three RAM disk images and checks the serial oracle and the screen |
| `tools/prototypes/ad5/run.py` | Builds all three, runs the host cases, checks that the map names `proto_main` and the entry point, writes the `dumpbin` reports, and exits 1 if any build, case, map check or `dumpbin` run fails. A missing `dumpbin` is reported as a skip, not a failure |

Outputs go to `target/ad5/` (ignored by git). The prototype builds call `rustc` directly; no crate was added to the workspace and `kernel/exports.txt` is unchanged.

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
4. Done: the loader and the four services in a development ring-0 build, the run in QEMU with serial log and screenshot, and the loader's rejection cases ("Run in the kernel" below). Not done: a fault in the application resolved from its map. Fault containment is AD6 and AD7 work.
5. Done: the selection is D15, recorded in full in "Selection record" below.

## Candidate A image (selected), static inspection

Built on 2026-12-09 with the same `rustc 1.100.1` after `rustup target add x86_64-unknown-none`. `tools/prototypes/ad5/elf.rs` is the entry wrapper, the same as `uefi.rs`; `app.rs` built unchanged. Both `rustc` lines use `--target x86_64-unknown-none -C code-model=small -C relocation-model=pie`; the image adds `-C link-arg=--entry=proto_main -C link-arg=--no-dynamic-linker -C link-arg=-pie -C link-arg=-Map=...`. `run.py` checks the image itself, since no `readelf` is installed. Its `check_elf` applies the loader rules a candidate A loader would: ELF64 little-endian identification, header and table sizes, every table and segment inside the file, then the runtime metadata through `PT_DYNAMIC` only, ignoring section headers. It rejects `PT_INTERP`, `DT_NEEDED`, `DT_TEXTREL`, REL, RELR and PLT relocation tables, and any RELA entry that is not `R_X86_64_RELATIVE`. It then builds eight bad variants of the image in memory and requires each to be rejected: bad magic, ELFCLASS32, big-endian, a truncated section-header table, `DT_NEEDED` and an `R_X86_64_64` relocation each without section headers, a `DT_REL` table, and `PT_INTERP`. All eight were rejected on 2026-12-09. The good image gave:

- ELF type 3 (`ET_DYN`), machine 0x3E, entry 0x1540, which the map names as `proto_main` and which lies in an executable `PT_LOAD` segment.
- Three `PT_LOAD` segments with 4,881 bytes of file content; the file is 726,456 bytes because it keeps DWARF from `-g`.
- No `PT_INTERP` and no `DT_NEEDED`. Nine relocations, all `R_X86_64_RELATIVE`, so a loader needs to apply only base plus addend.
- The explicit `code-model=small` linked without error; the target's default `kernel` model was not tried.
- `extern "C"` on this target is System V, so the prototype's `Svc` table would not match a Microsoft x64 caller. That does not matter for the selection: AD6 defines the kernel entry for protected processes, and the table is a prototype transport only.

The image built on 2026-12-09 for the kernel run has entry 0x1570, three `PT_LOAD` segments with 4,937 bytes of file content and nine `R_X86_64_RELATIVE` relocations; the file is 726,672 bytes. The small change from the figures above comes from a rebuild with the same toolchain; the source is unchanged.

## Run in the kernel

`kernel/src/ad5.rs` is compiled into every kernel but runs only in a debug build with `KERNEL_AD5=qemu` (`ad5::enabled`, the pattern of `KERNEL_NVME` and `KERNEL_USB`). Then Adam spawns the task `AD5` in place of `StartOS.HC`, after the boot checks and the compiler's start. The task:

1. reads `/Proto.ELF` from the RAM disk, checks it with `klib::elf::check` and asks Adam's code heap for its size, aligned to 4096;
2. lays it out and relocates it with `klib::elf::load` at that address, frees the file copy and logs `ad5 loaded <size> bytes at <base>, entry <address>, <n> relocations`;
3. clears the raw console, makes itself the keyboard focus task (no window manager runs, so Adam's loop delivers the keys), emits the guest event `ready ad5` and calls `proto_main(&SVC)` in the System V convention inside a try;
4. logs `ad5 exit <status>` once `exit` has thrown `AD5Exit` to that try, or `ad5 threw <code>` for any other exception (a throw, or a divide fault, which the kernel turns into `DivZero`), frees the image and halts, which ends a QEMU run with the debug-exit device.

A load error logs `ad5 load: <reason>` and halts without running anything. Any other CPU exception in the application, such as a page fault or a general protection fault, has its `rip` outside the kernel image, so `cpu.rs` treats it as HolyC code and enters the HolyC debugger; with no desktop in this build that debugger has no screen to use, so the run stops there without an `ad5` line. The services follow `host.rs`: `write_text` draws at most the rest of the row on the raw console and logs `ad5 text <x> <y>: <text>`, bytes outside 0x20 to 0x7E as `?`, and returns -1 for a NULL text or a cell outside 80x60; `read_file` reads a root-directory file of 1 to 37 letters, digits, `.` and `_` that starts with a letter or digit (-2 otherwise, -1 when missing) and copies at most `cap` bytes; `next_key` waits for a key and returns its character, 0 for a key without one, never a negative value; `exit` stores the status and throws.

```sh
py -I tools/scripts/test_ad5.py
```

Run on 2026-12-09 on the development host under `-accel whpx` (QEMU 11.1.0, OVMF of that QEMU), with `rustc 1.100.1`, at commit `459ccef` of this branch, based on `main` at `6480b4d` (the first run at `f7c8725`, before the review fixes, gave the same lines):

| Case | RAM disk overlay | Keys | Serial oracle | Run |
|---|---|---|---|---|
| normal | `Proto.ELF`, `Proto.TXT` = `Hello AD5\nsecond line\n` | `a` after `ready ad5` | `ad5 text 0 0: Hello AD5`, `ad5 text 0 1: press a key`, `ad5 text 0 2: key 0x0061`, `ad5 exit 0`; no `ad5 load:` | `target/runs/20261209-204823-16412-0`, passed |
| missing-file | `Proto.ELF` only | none | `ad5 text 0 0: no file`, `ad5 exit 1` | `target/runs/20261209-204911-16412-0`, passed |
| bad-image | `Proto.ELF` with byte 0 set to 0, `Proto.TXT` | none | `ad5 load: not an ELF file`; no `ad5 text`, no `ad5 exit` | `target/runs/20261209-204927-16412-0`, passed |

The normal run loaded 16,384 bytes at `0x7d5cd000` with entry `0x7d5ce570`, nine relocations. Its screen dump (`target/ad5/boot/normal.ppm`, 1280x800, 591 white pixels) shows the three lines at the top left of the centred 640x480 console and nothing else. The normal case keeps the machine running until the 40-second timeout so the screen can be saved; the other two end through the debug-exit device. Run directories are pruned after 20 later runs; the figures here are the record.

Rejections a loader must make are covered on the host by `klib::elf`'s tests (truncated file, wrong class, byte order, type or machine, segment outside the file, `filesz` over `memsz`, an image over 16 MiB, `PT_INTERP`, `PT_TLS`, an entry outside the file data of an executable segment, overlapping or unordered `PT_LOAD` segments, initialisers or finalisers (`DT_INIT`, `DT_FINI` and their arrays, which nothing would run), `DT_NEEDED`, `DT_REL`, `DF_TEXTREL`, a non-RELATIVE relocation, a relocation outside the image, `DT_RELAENT` other than 24, a destination too small or not 4096-aligned) and in the kernel by the bad-image case. A wrong interface version is rejected by the application itself, shown by the host control's bad-version case.

Sizes: `klib/src/elf.rs` has 215 lines before its tests, `kernel/src/ad5.rs` 176 lines; the image needs 16 KiB of memory.

Not shown: a panic in the application (its handler loops, and with cooperative scheduling that hangs the machine), a fault resolved from the application's map, input beyond one key, and any isolation.

## Selection record

D15 in section 10 of `RustPort-Plan.md` is the selection. This is what it means for applications, as measured by the prototype:

- Language and toolchain: Rust, edition 2024, built with the stable `rustc 1.100.1` and its `rust-lld`. No crate.
- Target: `x86_64-unknown-none` with `-C code-model=small -C relocation-model=pie`; the target's default `kernel` code model assumes the top 2 GB and is not used.
- Runtime: `#![no_std]`, `#![no_main]`; `core` only in the prototype. Real applications use `alloc` with a global allocator backed by the kernel interface; that interface is AD6 and AD7 work, and no allocator was measured. `std` is not available and not required.
- Panic: the target's `abort` strategy and an application `#[panic_handler]`; no unwinding. The application interface should give the handler a way to report and exit; the prototype's handler only loops.
- Executable: static PIE ELF, `ET_DYN`, linked with `--no-dynamic-linker -pie` and an explicit entry; loaded under the rules of `klib::elf`: program headers only, ascending non-overlapping `PT_LOAD` segments, no `PT_INTERP`, `PT_TLS`, `DT_NEEDED` or initialisers, `R_X86_64_RELATIVE` only, at most 16 MiB, segment alignment at most 4096 and a power of two.
- Interface versioning: the first word of the table the kernel passes is a version and the second its size. An application rejects a version it does not know or a table shorter than it needs; additions keep the version and only extend the table. The prototype's table is version 1 and experimental; AD6 sets the real entry, calling convention and first version. At the boundary the prototype uses System V and passes no floating-point values.
- Dependency policy: `core` and `alloc`, plus at most one in-tree interface crate once AD6 defines one. Any other crate needs the project's approval, and an approved crate is recorded with its version and licence.
- Licensing: the image contains only toolchain code, `core` and `compiler_builtins` (see "What this tells the candidate evaluation"); no third-party crate.
- Debugging: the link map names the entry; the runner logs the load address, so a fault address minus the base should be an offset in the map. That route is untested: no fault was provoked, and a page or protection fault enters the HolyC debugger instead of a dump. DWARF stays in the unstripped file.
- Unicode and accessibility: ASCII on an 8x8 font only; non-ASCII bytes become `?`. Input is keyboard only, and state is reported on serial as well as on screen. AD11 and AD12 own text and accessibility.
- Native compiler later: AD17 has to bring `rustc`, LLVM and LLD into the guest; nothing of that exists, and it is the largest port of the candidates (the accepted risk of D15).

## Validation of this slice

Run: the command above (all builds, cases, the map check and three `dumpbin` runs passed, `failed checks: 0`); the same script with `dumpbin` pointed at a missing input file by a temporary, uncommitted edit, which reported `LNK1181` and exit 1181 for each of the three runs and exited 1 (an unknown `dumpbin` option is not a usable failure test: `dumpbin` ignores it and exits 0); `dumpbin /dependents` on the host binary; `rustfmt --edition 2024 --check`; and `git diff --check`. Files are LF. Not run: `cargo` gates (no workspace crate changed), any kernel gate, any VM.

For the kernel run, at `459ccef` under `-accel whpx`: `test_ad5.py` (3 of 3 cases), `test_kernel.py` (all 15 set-ups), `test_kernel_ref.py` (52 facts equal), `test_kernel_diff.py` (45 programs), `cargo test`, `cargo fmt`, both `cargo clippy` lines and the release kernel build passed. At `f7c8725`, before the review fixes, `test_kernel.py` failed once in its `-accel whpx` set-up: the first line typed into the new terminal printed no `42` while the second printed `392`. That set-up does not reach the AD5 code, and the full run at `459ccef` passed; the cause was not investigated. A review of the commit found no memory-safety issue in `klib::elf`; its low findings (overlapping segments, an entry in zero fill, initialisers, names starting with a dot) were fixed.
