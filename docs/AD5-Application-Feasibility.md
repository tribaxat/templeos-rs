# AD5 application stack: feasibility preparation

Status: preparation for issue #36 (AD5), written on 2026-12-08 against `main` at `900b52e`. This document evaluates a small set of candidates and specifies the smallest prototype. It does not select a language, executable format or ABI. That selection needs the prototype's evidence and is recorded later in section 10 of [RustPort-Plan.md](RustPort-Plan.md), as [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) requires.

Gates that stay in force:

- Issue #35 (AD4, development-loop recovery) is a prerequisite. Implementation of the prototype, its integrated acceptance and the completion of AD5 wait until the AD4 acceptance PR is merged into `main`.
- No SDK, guest application runtime, loader or application ABI exists today. Every command below marked "proposed" has never been run.
- Adding a Rust target, a crate or any toolchain needs project approval (decision 2 and "Ask before installing toolchains" in `CLAUDE.md`). Nothing was installed or downloaded for this document.
- Protection (user mode, address spaces, syscalls as a security boundary) belongs to AD6. This document lists only what an application stack needs from it; it does not inventory protection requirements. The prototype below is a development-only ring-0 prototype, which AD6 allows and which proves no isolation.

## What exists now

Facts checked in the current tree and on the development host on 2026-12-08:

| Area | Current state | Evidence |
|---|---|---|
| Rust toolchain | `rustc 1.100.1 (20ddd0171 2026-11-25)`, LLVM 23.1.5, host `x86_64-pc-windows-msvc`, stable only | `rustc -Vv` |
| Installed standard libraries | `x86_64-pc-windows-msvc` and `x86_64-unknown-uefi` only. `x86_64-unknown-none` is in `rustc --print target-list` but its `core`/`alloc` are not installed | `rustup show` |
| Linkers | `rust-lld` (LLD 23.1.5) with the `gnu` (ELF) and `link` (PE/COFF) flavours, shipped with the toolchain. No C compiler, Zig, NASM or system `ld` on `PATH` | `rust-lld -flavor gnu --version`, `which` |
| Kernel executable | A PE32+ UEFI application linked by `lld-link` at base `0x10000000` | `kernel/build.rs`, I23 |
| Kernel dependencies | `uefi 0.41.0` and `uefi-raw 0.17.0` (MIT OR Apache-2.0), `x86_64 0.15.5` (MIT/Apache-2.0) | crate manifests in the cargo registry |
| Program loading | Only HolyC source, compiled in the guest by the `holyc` crate into the code heap. `Load` of a `.BIN` module is unbound (I30) | `kernel/src/api/cmp.rs:502` |
| Address space and privilege | One identity map with 2 MB pages; everything runs in ring 0 | `kernel/src/paging.rs:1`, charter |
| Scheduling | Cooperative tasks on one core | `kernel/src/task.rs:1` |
| Text output | 640x480, 16 colours, 8x8 font with 256 glyphs, scaled onto GOP | `kernel/src/console.rs:1`, `kernel/src/font.rs:1` |
| Input | PS/2 keyboard and mouse through task messages; USB input is phase 7 work | `kernel/src/kbd.rs:1`, `kernel/src/ms.rs` |
| Files | RAM disk drive B, read by name; lost at power-off (I32) | `kernel/src/ramdisk.rs:81` |
| Debugging | Fault dumps on serial, `target/kernel.map`, `KERNEL_TRACE`, and the HolyC debugger (HolyC code only, I34) | `CLAUDE.md` "Commands" |

The target properties below were printed with `RUSTC_BOOTSTRAP=1 rustc -Z unstable-options --print target-spec-json --target <t>`. That is a read-only diagnostic on the stable compiler; it is not a build mode to adopt.

| Property | `x86_64-unknown-none` | `x86_64-unknown-uefi` |
|---|---|---|
| Format and linker | ELF, `rust-lld`, `gnu-lld` flavour | PE32+, `rust-lld`, `msvc-lld` flavour, entry `efi_main` |
| Position independence | `position-independent-executables` and `static-position-independent-executables` are true | PE base relocations (`/fixed:no` is the `lld-link` default) |
| Code model | `kernel` (symbols in the top 2 GB) | default (small) |
| Floating point | `rustc-abi: softfloat`; MMX and SSE to AVX2 disabled | `rustc-abi: softfloat`; MMX and SSE disabled |
| Red zone | disabled | disabled |
| Panic | `abort` | `abort` |
| `extern "C"` | System V AMD64 | Microsoft x64 |
| Threads | not stated | `singlethread: true` |

Official documentation for these targets: the rustc book pages [x86_64-unknown-none](https://doc.rust-lang.org/rustc/platform-support/x86_64-unknown-none.html) and [*-unknown-uefi](https://doc.rust-lang.org/rustc/platform-support/unknown-uefi.html). Both are tier 2. The first states that there is no `std`, that `alloc` needs a user-supplied allocator, that it produces ELF and that `extern "C"` is System V without a red zone. The second states that `std` support is "incomplete and extremely new", relies on boot services, and that binaries are statically linked PE32+.

## Candidates

The set is limited to what the project's existing tools can produce or what already runs in the guest.

### A. Rust, `no_std` + `alloc`, `x86_64-unknown-none`, static PIE ELF

- Target and libraries: `x86_64-unknown-none`, `#![no_std]`, `#![no_main]`, `alloc` with a global allocator that asks the kernel for pages through the application interface. `std` is not available and not required.
- Panic: `panic = "abort"` (the target default). The application's `#[panic_handler]` reports the message through the interface and calls exit with a nonzero status. No unwinding, so no landing pads or unwind tables are needed.
- Executable: static PIE ELF with no interpreter (`--no-dynamic-linker`). The loader applies `R_X86_64_RELATIVE` relocations only and rejects any other dynamic relocation type, a `PT_INTERP` segment or `DT_NEEDED` entries.
- Code model: the target default is `kernel`, which assumes addresses in the top 2 GB. The kernel's identity map places nothing there, so the prototype must pass `-C code-model=small` explicitly. This was found from the target specification and is not yet verified by a link.
- ABI implications: System V `extern "C"`, which neither the HolyC convention (all arguments on the stack, callee pops) nor the kernel's Microsoft x64 convention matches. The application interface therefore needs its own explicit calling convention at the boundary. The soft-float Rust ABI passes `f32`/`f64` in general registers; the first interface version should carry no floating-point arguments.
- Dependencies and licensing: the Rust standard library components `core`, `alloc` and `compiler_builtins` (MIT OR Apache-2.0) and LLD (Apache-2.0 WITH LLVM-exception). No crate is needed. Adding the target is a toolchain download and needs approval.
- Debugging: ELF symbols and DWARF are standard; a symbol map can be produced by `rust-lld -flavor gnu --Map`. QEMU's gdb stub could debug the guest, but no project script uses it today, and it is not proposed as a dependency here.
- Native compiler later: requires porting `rustc` (which needs `std`, threads, processes and a file system on the host OS) together with LLVM (C++ runtime) and LLD into the guest. This is the largest port of the three candidates, and no part of it exists. A Rust target for the modern profile with its own `std` would need a new rustc target and nightly `build-std` until it is upstream.

### B. Rust, `no_std` + `alloc`, `x86_64-unknown-uefi`, PE32+ with a custom entry

- Target and libraries: the already installed `x86_64-unknown-uefi` standard library, used without the `uefi` crate and without boot services. The entry is renamed with `/entry:` and the subsystem left as is. Same `no_std`, allocator and panic arrangement as A.
- Executable: PE32+ with base relocations, which `lld-link` produces by default; the loader applies `IMAGE_REL_BASED_DIR64` only.
- ABI implications: Microsoft x64 `extern "C"`, the convention the kernel itself is compiled with. `singlethread: true` lets the compiler lower atomics for one thread; a later multithreaded application could not rely on that target. The target describes a firmware environment, and `Agent-Desktop-Plan.md` states that the UEFI kernel target alone is not an application SDK.
- Dependencies and licensing: the same as A, with nothing to download, so a prototype could be built today without approval of a new target.
- Debugging: PDB or a map file from `lld-link`; DWARF is not the default for this target.
- Native compiler later: the same rustc/LLVM port as A.
- Role: useful only to measure the loader and interface without a toolchain download. It is not a candidate for the long-term application target, because the target's documented environment (firmware, boot services, single thread) is not the modern profile.

### C. HolyC through the guest's own compiler

- What exists: the `holyc` crate compiles HolyC inside the guest today, and Adam, `Apps/` and `Demo/` are compiled at boot or when loaded. This is the only candidate with a native compiler already in the guest.
- What is missing: an ahead-of-time output. The compiler writes into the shared code heap, resolves symbols against the kernel's hash tables and assumes ring 0, the identity map and the HolyC convention. An application binary would need a relocatable output (the original `.BIN`/`TOSB` format, which the port does not load, or one of the formats of A and B), a runtime library that reaches the kernel through the application interface instead of direct calls, and a separation from the compatibility profile's global symbol table.
- Unicode: HolyC strings are 8-bit bytes in the TempleOS character set. UTF-8 would be a library convention, not a language feature.
- Licensing: the original TempleOS is public domain and the project is public domain (`LICENSE`); no third-party code.
- Debugging: the existing HolyC debugger and line tables (I33, I34), which run in the faulting task's ring-0 context and would need rework for a separate process.
- Native compiler later: the compiler is already native; the work is the AOT emitter and runtime. Decision 12 keeps unrestricted legacy HolyC out of protected modern processes, so this candidate is a new modern-profile HolyC dialect target, not the compatibility environment.

### Considered and set aside

- Rust with `std` for a new OS: needs a custom target and nightly `build-std`, which conflicts with the stable-toolchain setup and adds work outside AD5.
- C or C++: no compiler is installed; adding one is a new toolchain and gives no advantage the prototype needs over A.
- WebAssembly: the `wasm32` targets exist in rustc, but the guest would need an interpreter or JIT and a host interface; that is a second runtime to own before the first application runs.

## Cross-cutting requirements

These hold whichever candidate the prototype supports.

- Unicode: the current text path is 8x8 glyphs for 256 code points. The prototype draws ASCII only and records that limit. AD11 owns the font service, fallback and shaping; a Rust application can decode UTF-8 with `core` alone, but decoding is not rendering.
- Accessibility: none exists in either profile today. The prototype is keyboard-only and reports its state as text on serial as well as on screen, so automated tests do not depend on pixels. Focus indication, scaling and assistive output belong to AD11 and AD12.
- Debugging: the prototype must print its source revision and the interface version it was built for, and the kernel must log the load address, so `rust-lld --Map` output (or a map from candidate B) can resolve a faulting `rip` the same way `target/kernel.map` does for the kernel.
- Dependency policy proposal: an application uses `core` and `alloc` plus one in-tree interface crate. Any crate beyond those needs the existing approval process, and a crate a prototype uses is recorded with its version and licence.

## Size: measured versus assumed

- Measured: `kernel.efi` of a debug build in the main checkout is 1,658,368 bytes (built 2026-12-07 23:45; its revision was not recorded). It includes the HolyC compiler, so it says nothing about the size of an application; it shows only that the existing PE toolchain works.
- Measured: `holyc/src` has 10,756 lines and the kernel's `src` and `src/api` about 13,600, which bounds the code a HolyC AOT path would build on.
- Not measured: the size of any `no_std` application binary for A or B, the size of an allocator, and the size of a loader. No figure for these is claimed. The prototype's report records the stripped and unstripped size of each built binary and the loader's line count.

## Smallest prototype

One program, `proto`, built on the host and loaded by the guest:

1. Read `Proto.TXT` from the boot drive (drive B, RAM disk).
2. Draw its first line, at most 80 bytes, at a fixed text position, and draw `press a key`.
3. Wait for one key message and draw its scan code.
4. Exit with status 0, or with status 1 if the file is missing.

The kernel side, in a development-only ring-0 build:

- A loader for the one chosen format that checks the header, machine type, segment bounds, entry inside an executable segment and the relocation types listed above, and rejects anything else with a logged reason.
- Four services, reached through a table whose first fields are an interface version and the table's size: `write_text(x, y, ptr, len)`, `read_file(name_ptr, name_len, buf, cap) -> len or error`, `next_key() -> code`, and `exit(status)`. Every pointer and length is checked against the application's mapping before use, as HolyC pointers are today.
- One log line per service call and one for the exit status, so the run is judged from `serial.log`.

The service table passed at entry is a prototype transport only. AD6 decides how protected processes enter the kernel; keeping the four functions behind one small in-tree interface crate lets that transport change without touching the application.

### Commands

Exist and were run for this document (read-only):

```sh
rustc -Vv
rustup show
rustc --print target-list
rustc --print cfg --target x86_64-unknown-none
rustc --print cfg --target x86_64-unknown-uefi
RUSTC_BOOTSTRAP=1 rustc -Z unstable-options --print target-spec-json --target x86_64-unknown-none
RUSTC_BOOTSTRAP=1 rustc -Z unstable-options --print target-spec-json --target x86_64-unknown-uefi
rust-lld -flavor gnu --help
rust-lld -flavor link /?
```

`rust-lld -flavor gnu --help` lists `--pie`, `--no-dynamic-linker`, `--entry` and `--Map`. `rust-lld -flavor link /?` lists `/entry`, `/subsystem`, `/fixed` and `/dynamicbase` but not `/MAP`; `/MAP:` is accepted all the same, since `kernel/build.rs` passes it to write `target/kernel.map`.

Exist but were not run for this document:

```sh
cargo build --target x86_64-unknown-uefi
py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
```

Proposed, never run; the crate names are placeholders and no such crates exist:

```sh
# candidate A, after approval of the target download
rustup target add x86_64-unknown-none
cargo build -p proto --target x86_64-unknown-none --release
# with RUSTFLAGS="-C code-model=small -C link-arg=--no-dynamic-linker -C link-arg=--Map=target/proto.map"
# candidate B, no download
cargo build -p proto --target x86_64-unknown-uefi --release
# with RUSTFLAGS="-C link-arg=/entry:proto_main -C link-arg=/MAP:target/proto.map"
# guest run, once the loader exists: proto.elf or proto.efi and Proto.TXT laid into the RAM disk image
py -I tools/scripts/mkimage.py <out.img> <tree> <overlay with proto and Proto.TXT>
```

`run_kernel.py` has no option to start a separate program today; the guest-run step therefore needs either a `Test.HC` that calls a new kernel function or a new run option, which is implementation work for #36 after #35.

### Prototype evidence the selection needs

- The four steps logged in a recorded run under `target/runs/<id>/`, with screenshot, for each candidate actually built.
- Loader rejections for a truncated file, a wrong machine type, an unsupported relocation, an entry outside the image and a wrong interface version.
- Binary sizes and loader line count, measured.
- A fault in the application (null dereference) logged with an address that the application's map resolves. Containment of that fault is AD6/AD7 work; the ring-0 prototype is allowed to stop the run.

## What the selection must record later

In section 10 of `RustPort-Plan.md`, after the prototype: the language and toolchain version; the target, `std`/`alloc` use and panic strategy; the executable format and accepted relocations; the code model; the interface versioning rule (version field, compatible additions, rejection of unknown versions); the calling convention at the boundary; the dependency policy above or its replacement; and the native-compiler route for AD17 with its first measured obstacle. Until then this document is the only AD5 record.

## Validation of this document and limits

- Read: `CLAUDE.md`, issue #36, `Agent-Desktop-Plan.md` (AD5, AD6, AD17), section 10 of `RustPort-Plan.md`, and the kernel files cited above. There is no `.codegraph/` index in this checkout.
- Official documentation consulted on 2026-12-08: the two rustc book pages linked above.
- Not done: no build, no boot, no VM, no measurement of application sizes, no test of any proposed command. No reading of issue #37's unpublished drafts.
- Checked: links resolve to files in this tree, the file is LF without trailing whitespace (`git diff --check`).
