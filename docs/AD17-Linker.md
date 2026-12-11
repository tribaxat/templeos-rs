# AD17 route 4, step T2: the guest linker

Status: measured on 2026-12-11 (issue #319, step T2 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #61, decision D19). Recommendation: **Wild built for `wasm32-wasip1` without its default features**, as decision I88 records. Shipping Wild in the guest SDK adds a third-party program to the guest, which is the user's decision under CLAUDE.md decision 2; nothing here assumes it. If the user declines, the in-house static-PIE linker estimated below is the alternative. Nothing in the kernel or in `klib` changed; the scripts are in `tools/prototypes/ad17/`.

## Question and answer

Which linker turns the archive `rustc.wasm` writes into an image `klib::elf::check_app` accepts: the Wild linker hosted as WebAssembly, as T1 used it, or a static-PIE linker written in this project and limited to what this target's `rustc` emits?

Wild. With every guest image their tests build linked by Wild, the QEMU tests of every application in `tools/apps` pass (table under "Tests"). A link takes about 10 ms and about 10 MiB of linear memory, so the linker does not matter beside the compiler's 190 MiB and 1.5 s. Built without its default features, Wild carries no C code of its own: the `zstd` feature is what pulls in `zstd-sys`, and the images are byte-identical without it. An in-house linker is feasible because the input is closed (one pinned compiler and one prebuilt sysroot emit four relocation types and no section groups), but it is about 700 lines of new Rust plus tests, against none.

## Wild

### Builds compared

| Build | `wild.wasm` bytes | Precompiled by Wasmtime | C code inside | SHA-256 |
|---|---|---|---|---|
| T1's, default features (`fork`, `plugins`, `wasm`, `zstd`) | 11,585,108 | 26,764,608 | the zstd library (via `zstd-sys` 2.1.2, compiled by wasi-sdk's clang; 266 distinct `ZSTD_`, `HUF_` and `FSE_` function names in the module's name section) and wasi-libc | `950b2513186348e6f069fe13f78be155b592fa9e64626d01eb5b15bb61c89b92` |
| `--no-default-features` (`wild_nozstd.sh`) | 9,551,125 | 21,889,008 | wasi-libc only (none of those names) | `35bcb446e904aebddac53cead31a5c022ed4224fc42047573cde234e4d2e08c4` |

`zstd` is a default feature of both `wild-linker` and `libwild`; with it off, `libwild` compiles `bail!("wild was compiled without zstd support")` in place of the two places that use it, compressing debug sections and decompressing zstd-compressed input sections. Neither occurs here: debug information is stripped and nothing compresses sections. The `wasm` feature (WebAssembly output), `fork` and `plugins` (linker plugins through `libloading`, for LTO) are not needed either. The minimal build was made with no C compiler named (`CC_wasm32_wasip1` unset), so a crate that needed C would have failed to build; `cargo tree` still shows `ruzstd` 0.9.1, a pure-Rust zstd decoder that another dependency pulls in. wasi-libc (Apache-2.0 WITH LLVM-exception, parts MIT from musl) is linked into every `wasm32-wasip1` program by `rustc` itself, `rustc.wasm` included, so it is not a cost of Wild.

Both builds link `files.rs` and `shell.rs` to byte-identical images, and every QEMU run below used the minimal build.

### Imports

The same 26 functions in both builds, all `wasi_snapshot_preview1`: the 25 T1 listed for both modules plus `fd_filestat_set_size`. Each module defines one memory with no maximum, starting at 22 pages (1.4 MiB) for the full build and 21 for the minimal one. The calls Wild actually makes while linking (T1's trace) are 18, all of which `rustc.wasm` also needs except `fd_filestat_set_size`, so Wild adds one call to what the guest runtime must provide.

### Time and memory

Linking the staticlib `rustc.wasm` made of each application (by the compiler before patch 0004), precompiled modules, three runs each (`linker.sh`). Peak linear memory is found as in T1, by bisecting Wasmtime's `-W max-memory-size` in 64 KiB pages, here with the cap on the link alone.

| Input | Archive bytes | Image bytes | Wall time | Peak linear memory (full / minimal) | Host peak RSS (full / minimal) |
|---|---|---|---|---|---|
| `files.rs` | 6,644,342 | 287,384 | 0.01 s each | 144 / 143 pages = 9.0 / 8.9 MiB | 36.7 / 45.3 MiB |
| `shell.rs` | 7,119,222 | 561,552 | 0.01 s each | 157 / 156 pages = 9.8 / 9.8 MiB | 37.7 / 46.6 MiB |

The host figure is Wasmtime's whole process, the compiled module included. Under the interpreters T3 measured on the host, the link stays short: 0.10 to 0.12 s under Wasmi and 0.06 to 0.12 s under Pulley ([AD17-Runtime.md](AD17-Runtime.md)).

### Size of the dependency

Wild is about 93,000 lines of Rust in its own crates (`libwild` alone 87,000, of which `wasm.rs` 9,100 and `macho.rs` 3,700 serve other targets) and pulls in several dozen crates from crates.io; the licences are those T1 listed for `wild.wasm`, minus `zstd`, `zstd-safe` and `zstd-sys` in the minimal build. It runs only under the wasm runtime T3 chooses, as `rustc.wasm` does. Its revision is pinned by `setup.sh` (`fd79578abb968275788428a6c639d967d974128f`) with CogWasm's two patches.

## In-house static-PIE linker (estimate, not built)

### What it would have to handle

Read with `relocs.sh` from the archives of `files.rs` and `shell.rs` (401 and 404 members: the application's Cranelift objects, the rest from the LLVM-built `core`, `alloc` and `compiler_builtins` of the sysroot):

| Feature | Found | Needed by the linker |
|---|---|---|
| Relocation types | `R_X86_64_GOTPCREL` 5,323, `R_X86_64_PC32` 4,103, `R_X86_64_PLT32` 2,948, `R_X86_64_64` 890 (`shell.rs`; Cranelift objects 1,604 / 1,314 / 1,888 / 393 of them) | Four types. `PLT32` resolves like `PC32` (no shared objects). `GOTPCREL` needs a GOT slot per symbol (Wild made 25 for `files.rs`) or a rewrite of `mov` to `lea`. `R_X86_64_64` becomes an `R_X86_64_RELATIVE` entry and must lie in a writable segment |
| Section groups (COMDAT) | none | none |
| Sections | `.text.*`, `.rodata.*` (831 mergeable string or constant sections), `.data.*`, `.data.rel.ro.*`, `.eh_frame`, `.note.templeos.abi`, `.comment`, `.llvmbc`, `.llvmcmd`; in these Cranelift-compiled archives no `.bss` before patch 0004 (see below), no TLS, no `.init_array` | Garbage collection by reachability from `_start` and the retained note; mergeable sections can be concatenated without merging; `.llvmbc`, `.llvmcmd`, `.comment` dropped. `.eh_frame` can be dropped (`panic=abort`, nothing unwinds) |
| Symbols | global and weak definitions (288 weak functions), undefined globals | One global table, weak loses to global, lazy loading of members through the archive's symbol index |
| Output | 4 `PT_LOAD` (R, RX, RW relro, RW), `PT_DYNAMIC` with only `DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, `PT_NOTE`, `PT_GNU_STACK`; 222 (`files.rs`) and 475 (`shell.rs`) `R_X86_64_RELATIVE` entries | Exactly `klib::elf::check_app`'s rules; no section headers are needed by the loader |

### Size and effort

| Part | Lines of Rust (estimate) |
|---|---|
| `ar` reader (GNU symbol index and long names) | 50 |
| ELF64 relocatable reader with bounds checks (sections, symbols, relocations) | 150 |
| Symbol table, archive member loading, weak and undefined handling with named errors | 100 |
| Section garbage collection | 50 |
| Layout: sections into three access classes, page-separated segments, GOT, `.bss` | 120 |
| Relocation (four types, overflow checks, `RELATIVE` entries) | 80 |
| Writer: ELF header, program headers, dynamic table, relocation table, ABI note | 100 |
| Arguments, errors, `main` | 50 |
| Total | about 700, plus about 300 of host tests (each relocation type, GC, an image through `check_app`) |

It would be a `no_std` + `alloc` module, testable on the host like the rest of `klib`, and could run as a native guest application with no wasm runtime. Its memory is the archive (7.1 MB for `shell.rs`) plus the output and tables, near the 16 MiB process bound, so it would read archive members by offset rather than whole. Its input is closed only while the compiler and the sysroot are pinned: a new compiler can emit a relocation or section the linker refuses (with a named error), and each such change is work. A relaxation of `GOTPCRELX` (which LLVM emits by default but this sysroot does not) would be a first addition. An archive the host `rustc` builds, such as `--native`'s `Agent.ELF.a` (572 members), also carries `R_X86_64_32` (42,335, all in `.debug_info`, `.debug_frame` and `.debug_aranges` relocation sections) and 34 `.bss` (`NOBITS`) sections, so a linker that also takes such archives must skip debug sections and lay out `NOBITS` sections; the estimate covers both.

## Tests

Every QEMU test that builds an application of `tools/apps` ran with every guest image it builds (fixtures included) linked by the minimal `wild.wasm`, on 2026-12-11 under `-accel whpx -cpu host`, the tests' default:

| Test | Applications of `tools/apps` | Compiler | Result |
|---|---|---|---|
| `test_ad9_shell.py` | `shell.rs` | `rustc.wasm` | ok (after patch 0004 and the `big.rs` margin, below) |
| `test_ad10_files.py` | `shell.rs`, `files.rs` | `rustc.wasm` | ok |
| `test_ad10_text.py` | `shell.rs`, `text.rs` | `rustc.wasm` | ok |
| `test_ad12_editor.py` | `edit.rs` | `rustc.wasm` | ok, at both display set-ups |
| `test_ad12_terminal.py` | `shell.rs`, `term.rs`, `text.rs` | `rustc.wasm` | ok |
| `test_ad14_build.py` | `rbuild.rs` | host `rustc`, `--native` | ok |
| `test_ad15_agent.py` | `agent.rs`, `rbuild.rs` | host `rustc`, `--native` | ok; `Agent.ELF` 994,624 bytes and `RBuild.ELF` 942,064, under the test's 1 MiB bound |
| `test_ad15_ui.py` | `agentpanel.rs`, `agent.rs`, `rbuild.rs` | host `rustc`, `--native` | ok; `Panel.ELF` 62,368 bytes |
| `test_ad7_loader.py` (T1's, no application) | none | `rustc.wasm` | ok |

So all eight applications are covered. `--native` builds the crate with the test's own `rustc` (stable, LLVM) as a staticlib on Windows and links it with `wild.wasm`; it is used for the tests that build `agent.rs` and `rbuild.rs`, which need the `tls` crate. `agentpanel.rs` needs no `tls` but is built only by `test_ad15_ui.py`, so it was linked from the host `rustc`'s archive as well, not compiled by `rustc.wasm`.

Under `TOS_QEMU_ARGS="-accel whpx"` without `-cpu host`, `test_ad7_loader.py` fails (#332) with its host-built images as well: the kernel panics with "memory allocation of 20 bytes failed" right after `modern CPU: SMEP 0 SMAP 0 NX 1 syscall 1`. `test_ad10_files.py`, `test_ad12_editor.py` and `test_ad12_terminal.py` ran under that setting and passed. The cause was the CPU check, not the images: QEMU's default model under WHPX lacks SMEP and SMAP, and the refusal built its reason with `format!` before the heap existed. The refusal no longer allocates, and the three tests that read `TOS_QEMU_ARGS` add `-cpu host` to a WHPX value without `-cpu` (#332); the other tests read `TOS_QEMU_ARGS_BASE`, whose default has `-cpu host`.

The fixture `tools/fixtures/ad9/big.rs` must pass the loader and then be refused at launch because its stack takes it over a process's 16 MiB. Its zeroed array left 32 KiB of the loader's 16 MiB bound for the rest of the image, which fits LLVM's output but not Cranelift's: with patch 0004 the `.bss` began at 0x9c28 and the image's memory ended 7,216 bytes past 16 MiB, so the install refused it as invalid (`E_INVAL`). The array now leaves 48 KiB; the 64 KiB stack still takes it over, and `test_ad9_shell.py` passes both with the host toolchain and with `rustc.wasm` and Wild.

`--native` builds the crate with the test's own `rustc` (stable, LLVM) as a staticlib on Windows and links it with `wild.wasm`; it covers `agent.rs` and `rbuild.rs`, which need the `tls` crate. `compile.sh` compiles one crate, and the `tls` crate is a cargo build of rustls and the RustCrypto crates with build scripts, so building it with `rustc.wasm` was not tried; whether the guest compiler can build it is a question for T5, not for the linker.

## Compiler fix found by T2: zeroed statics (patch 0004)

`test_ad9_shell.py` failed first because the AD8 install refused `Big.ELF` with `E_LIMIT`. The fixture `tools/fixtures/ad9/big.rs` holds a zeroed `static mut` of 16 MiB less 32 KiB, which LLVM puts in `.bss`. `rustc_codegen_cranelift` defined every allocation as bytes, so `cranelift-object` put it in `.data` and the image file was 16,788,456 bytes. Wild copied what it was given; the linker was not at fault. Patch `0004-cg_clif-put-writable-all-zero-statics-in-.bss.patch` (SHA-256 `757dafa778bc4329268909fd8a457f41113bd3a4bb5590b8a0bc2882cf85f14c`) defines a writable allocation that is all zero, holds no pointer and names no section as zero-initialised data, which `cranelift-object` already places in `.bss`. Rebuilding `rustc.wasm` with it took 1 minute 48 seconds (`build.sh`); the new `rustc.wasm` is 147,100,296 bytes (SHA-256 `87bcce32812a26023d3e5a784481ef9bbc5e2e2ae669a000a3e14d9af5e4a23d`).

## Commands

From Windows, in this repository, after T1's `setup.sh`, `build.sh` and `probe.sh` (see [AD17-Route-Probe.md](AD17-Route-Probe.md)); [Commands.md](Commands.md) lists them all:

```sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/wild_nozstd.sh  # wild.wasm without default features
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/linker.sh       # the measurements above
py -I tools/prototypes/ad17/probe.py ad9_shell              # any QEMU test, images by rustc.wasm and wild.wasm
py -I tools/prototypes/ad17/probe.py --native ad15_agent    # images by the host rustc and wild.wasm
```

`WILD=/work/probe/wild-min.cwasm` (set on Windows; `probe.py` passes it to WSL) selects the minimal build, which `linker.sh` precompiles.

## What T5 to T9 inherit

- **The guest SDK holds `wild.wasm` (9.6 MB)** if the user approves Wild; T5's volume grows by that, and its manifest pins its SHA-256.
- **The runtime needs one call more than `rustc` does**, `fd_filestat_set_size`.
- **The `build` command (T7) runs two programs**, `rustc.wasm` then `wild.wasm`, with the arguments `compile.sh` passes.
- **Patch 0004 is part of the pinned compiler.** A large zeroed `static mut` no longer inflates images.
