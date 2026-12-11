# AD17 route 4, step T3: how the compiler's wasm runs

Status: measured on 2026-12-11 (issue #320, step T3 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #61, decision D19). The user chooses the runtime from these numbers; nothing enters the guest and no dependency is added to this repository before that choice. Choosing Wasmi would add 8 third-party crates (`wasmi`, `wasmi_core`, `wasmi_ir`, `wasmi_collections`, `wasmparser`, `libm`, `spin` and `bitflags`), which decision 2 of `CLAUDE.md` does not cover, so it also needs the user's explicit approval of these dependencies. The native translation adds no crate, but it brings C code into a guest application. Nothing in the kernel, in `klib` or in any Cargo file changed. The scripts are in `tools/prototypes/ad17/`.

## Question and answer

T1 ([AD17-Route-Probe.md](AD17-Route-Probe.md)) built `rustc.wasm` and `wild.wasm` and ran them under Wasmtime, which translates wasm to native code as it loads it. The guest has no such runtime. D19 leaves two ways open: an interpreter that is a `no_std` guest application, or a translation of the wasm to native code, made once on the build host, that yields an ordinary static PIE. Which one is fast enough, how large is it, and what must the guest provide?

Both work. Every build below produced output byte-identical to Wasmtime's, for `tools/apps/files.rs` and `tools/apps/shell.rs`. Both ways stay far within the 120 seconds AD15 allows a build: on the development machine the slowest, Wasmtime's Pulley interpreter, builds `files.rs` in 23 seconds. Wasmi builds it in 12 seconds and the native translation in about 1.2 seconds, the same as Wasmtime with its own native code.

**Recommendation: the Wasmi interpreter.** This is a recommendation for the user's decision, not an approval: Wasmi's 8 crates need the user's approval as new dependencies. It is a small pure-Rust `no_std` crate family under MIT or Apache-2.0, it validates the module and checks every memory access, and it runs the `rustc.wasm` T1 already builds, so the build host needs no C toolchain and the guest receives no 140 MB image. Its 12 seconds per build uses a tenth of AD15's budget. The native translation is ten times faster and needs no interpreter. However, it adds w2c2, SIMDe and a C compiler to the SDK pipeline, a C library subset and a WASI layer in C or Rust inside the image, and a loader limit about nine times larger. It also runs without bounds checks. It remains the way to take if guest build times later matter more than these costs. Pulley is not recommended: it was slower than Wasmi, its precompiled module is 254 MB and tied to one Wasmtime version, and its dependency tree is larger.

## The ways measured

| Way | What runs in the guest | What the build host does | Measured as |
|---|---|---|---|
| Wasmtime (T1's baseline, not a candidate) | Wasmtime with Cranelift, which the guest cannot host | Nothing | `wasmtime run` with the precompiled `rustc.cwasm` |
| Interpreter: Wasmi | A guest application with the `wasmi` crate and a WASI layer, reading `rustc.wasm` and `wild.wasm` as data | Nothing beyond T1 | `wasmi-run` (`tools/prototypes/ad17/wasmi_run.rs`): Wasmi 2.0.5 with `wasmi_wasi` 2.0.5 on Linux, lazy translation (Wasmi's default) |
| Interpreter: Pulley | A guest application with Wasmtime's runtime and its Pulley interpreter, no Cranelift, reading Pulley bytecode | `wasmtime compile --target pulley64` once per module | `wasmtime run --target pulley64` (Wasmtime 50.0.2) |
| Native translation | `rustc` and `wild` as ordinary static PIEs, each with a WASI layer linked in | w2c2 translates each module to C once and a C compiler builds it | w2c2 at `b0df88f5f877aed16eae32b1699c55cd0b4d2027`, gcc 15.2.0 `-O2`, `static-pie`, w2c2's POSIX WASI library and `tools/prototypes/ad17/w2c2_main.c` |

Every run maps one directory, T1's `/work/probe/root`, to `/` and passes the D15 flags as `compile.sh` does (`rustc` builds a `staticlib`, then Wild links it). The host runs of the interpreters and the translation use Linux's WASI implementations: `wasi-common` under Wasmi and w2c2's `wasi` library. The guest's own WASI layer is T6.

Candidates not measured: wasm3 (MIT) and WAMR (Apache-2.0 WITH LLVM-exception) are interpreters written in C, which D15 does not foresee for a guest application. tinywasm (MIT OR Apache-2.0) is another `no_std` Rust interpreter; it was not measured. wasm2c from WABT (Apache-2.0) translates like w2c2 but ships no WASI implementation, so it would have needed a hand-written one for this host measurement. w2c2 includes one.

## Compile time

Development machine: 16 logical processors, 32 GB, Windows 11 with WSL2 (kernel 6.18.33.2), distribution `templeos-build`. Wall time of each step, three builds each; `rustc` is single-threaded throughout. The inputs are T1's `rustc.wasm` as rebuilt with T2's patch 0004 (147,100,296 bytes, SHA-256 `87bcce32812a26023d3e5a784481ef9bbc5e2e2ae669a000a3e14d9af5e4a23d`) and `wild.wasm` (SHA-256 `950b2513186348e6f069fe13f78be155b592fa9e64626d01eb5b15bb61c89b92`).

| Way | `files.rs`: `rustc` | `files.rs`: Wild | `shell.rs`: `rustc` | `shell.rs`: Wild |
|---|---|---|---|---|
| Wasmtime (baseline) | 1.19, 1.19, 1.19 s | 0.01 s | 1.59, 1.53, 1.63 s | 0.01 s |
| Native translation | 1.26, 1.15, 1.25 s | 0.00 to 0.01 s | 1.77, 1.45, 1.64 s | 0.01 s |
| Wasmi | 12.80, 12.32, 11.77 s | 0.10 to 0.11 s | 16.84, 17.13, 16.18 s | 0.11 to 0.12 s |
| Pulley | 23.37, 22.72, 23.24 s | 0.06 to 0.07 s | 33.90, 34.32, 34.08 s | 0.09 to 0.12 s |

The images (`files.rs` 293,112 bytes, SHA-256 `892f3c236c06445ad4bdbbc11c5fbd06c6f71a907da90066b5033f4d3a68ddac`; `shell.rs` 571,968 bytes, SHA-256 `2db564432928e34441c43b63c2cb4533e83a7af09fd250d577d9431451f1fc1b`) are byte-identical across all four ways.

These are host times. In the guest the same code runs under QEMU with WHPX, single-threaded in a protected process, and its file calls go through the file service instead of Linux. Neither interpreter's margin depends on a close match: Wasmi would still finish `shell.rs`, the larger of the two, within 120 seconds at six times its host time. T6 measures the guest.

## Peak memory

| Way | Resident set, `files.rs` `rustc` | Resident set, `shell.rs` `rustc` | Wild |
|---|---|---|---|
| Wasmtime (baseline) | 311 MiB | 311 MiB | 36 to 37 MiB |
| Native translation | 271 MiB | 271 MiB | 21 MiB |
| Wasmi | 392 MiB | 392 MiB | 36 to 38 MiB |
| Pulley | 295 MiB | 295 MiB | 47 MiB |

Linear memory is the same in every way, since it is the program's own: 3,025 pages (189 MiB) for `files.rs` (T1) and 3,025 pages for `shell.rs`, found by bisecting Wasmtime's memory cap. The rest of each resident set is the runtime and the code it runs. For Wasmi this is the 147 MB `rustc.wasm` held in memory, plus Wasmi's translation of the functions the build calls. For the native translation it is the part of the 132 MB image that the build touches. `rustc.wasm` keeps its 32 MiB shadow stack in linear memory. The translated `rustc` built `files.rs` with every native stack limit tried down to 128 KiB, so the native stack is not a constraint.

The resident sets are the first estimate of a memory grant: about 400 MiB for Wasmi and 280 MiB for the native translation, plus the guest's file service buffers. Since X2 (#321) the supervisor can grant that at launch.

## Image size

| Way | Guest application | Data it reads | Fits `klib::elf` today? |
|---|---|---|---|
| Wasmi | 2,849,696 bytes at `-C opt-level=3` (code 1.78 MB), 3,563,840 at `opt-level=1`, both without a WASI layer. A one-off build without the `simd` feature at `opt-level=3`, which `runtime.sh size` does not make, gave 1,507,000 bytes (code 1.07 MB); at `opt-level=1` without `simd` it gave 2,292,232 bytes | `rustc.wasm` 147.1 MB and `wild.wasm` 11.6 MB | Yes (the 16 MiB `MAX_SIZE`) |
| Pulley | 827,456 bytes at `opt-level=3`, 1,028,936 at `opt-level=1`, both without a WASI layer | `rustc` bytecode 253,929,112 bytes and `wild` bytecode 21,380,176 bytes, valid only for Wasmtime 50.0.2 | Yes |
| Native translation | `rustc` 139,542,608 bytes (`.text` 121.1 MB, `.data` 11.1 MB; 1,340 `R_X86_64_RELATIVE` entries), `wild` 14,626,344 bytes (`.text` 13.9 MB); these Linux builds include glibc's static parts and w2c2's WASI library, and keep their symbols | The linear memory's initial data is inside the image | `rustc` no: 132 MB in memory against `MAX_SIZE` 16 MiB; `wild` yes |

The interpreter sizes come from `tools/prototypes/ad17/wasmi_size.rs` and `wasmtime_size.rs`, built by `runtime.sh size` as static PIEs for `x86_64-unknown-none` with the D15 flags and stable 1.99.1. Each parses, instantiates and calls a module, so the whole interpreter is linked in. They are never run. Wasmi is built with `default-features = false, features = ["validate", "simd"]`; `rustc.wasm` uses SIMD128, and Wasmi refused it without `simd` ("SIMD support is not enabled"). Wasmtime is built with `default-features = false, features = ["runtime", "pulley"]` and `Config::target("pulley64")`; without that call an x86-64 build expects native code and links no interpreter loop. Its two no_std platform functions (`wasmtime_tls_get` and `wasmtime_tls_set`) are stubbed. The guest's WASI layer adds to either; T1 listed the 23 calls it needs.

The data files exceed X1's 4 MiB file bound, as T1 already found for the SDK volume (T5): the runtime reads them by offset or from a volume outside the file service. The native `rustc` image needs `MAX_SIZE` raised to about 140 MiB, and the loader would hold the whole image in the process's memory.

## Build host cost of the native translation

| Step | `rustc.wasm` | `wild.wasm` |
|---|---|---|
| w2c2 translation (`-t 4 -f 1000`) | 1.83 s, 187 MiB; 742,138,952 bytes of C in 230 files | 0.27 s; 76,423,669 bytes of C in 11 files |
| gcc `-O2`, four jobs | 845 s wall, 3,199 s of CPU, largest job 1.5 GiB | 123 s wall, 429 s of CPU, largest job 0.8 GiB |
| Link | 1.56 s | 0.10 s |

The build host needs a C99 compiler (gcc 15.2.0 here), w2c2 (MIT, Bastian Mueller) and SIMDe (MIT, header-only, at `a4c71b1e3898044c2acebabf58919216bf373781`). w2c2 maps `rustc.wasm`'s SIMD128 instructions onto SIMDe, which only two of the 230 files use. The translation must be redone for every new `rustc.wasm`, about 15 minutes with four jobs. Pulley's precompilation takes 16.2 s and 2.7 GiB for `rustc.wasm` and 1.6 s for `wild.wasm`.

A guest build of the translation was not made. It would compile the same C for `x86_64-unknown-none` with `-ffreestanding -fPIE`, replacing w2c2's POSIX WASI library with the guest's WASI layer and glibc with a small C library: `calloc`, `realloc` and `free` (w2c2 grows linear memory with `realloc`), `memcpy`, `memmove`, `memset`, the `math.h` functions the generated code calls, and `abort` for traps. That C library and WASI layer are new code that the user would have to approve as C in a guest application, or would have to be written in Rust behind a C interface. The translated code is compiled without w2c2's runtime checks (`W2C2_RUNTIME_CHECKS=0`, its default), so a bug in the compiler can write anywhere in its own process; process isolation contains it, but it is not reported as a wasm trap as under the interpreters.

## What the guest must provide

Every way needs the same WASI calls, since the modules are the same: the 21 that `rustc.wasm` called and the 18 that `wild.wasm` called in T1, 23 distinct, plus a stub for `playground::spawn` (`w2c2_main.c` and `wasmi_run.rs` define one that aborts; it is never called). The native translation calls them as C functions named after the import (`i22_wasiX5FsnapshotX5Fpreview17_fdX5Fread` and so on; the generated `rustc.h` declares 26 distinct `wasi_snapshot_preview1` imports, more than the 21 that the build calls); the interpreters call them through their host-function tables (`wasmi::Linker::func_wrap`, `wasmtime::Linker`). Memory: one linear memory of up to 189 MiB for these programs (w2c2 grows it with `realloc`), plus the grants above. No threads, no signals and no child processes in any way.

## Licences

| Candidate | Crates or sources | Licences |
|---|---|---|
| Wasmi 2.0.5 (`no_std`) | `wasmi`, `wasmi_core`, `wasmi_ir`, `wasmi_collections`, `wasmparser` 0.228.0, `libm` 0.2.16, `spin` 0.9.9, `bitflags` 2.13.2 | MIT OR Apache-2.0, except `libm` and `spin` (MIT) and `wasmparser` (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) |
| Wasmtime 50.0.2 with Pulley (`no_std`) | 38 crates, among them `wasmtime`, `wasmtime-environ`, `pulley-interpreter`, `cranelift-entity`, `cranelift-bitset`, `cranelift-bforest`, `target-lexicon`, `gimli`, `object`, `postcard`, `serde`, `hashbrown`, `foldhash` | Apache-2.0 WITH LLVM-exception for the Wasmtime and Cranelift crates; MIT OR Apache-2.0 for most others; `foldhash` Zlib, `memchr` Unlicense OR MIT, `unicode-ident` (MIT OR Apache-2.0) AND Unicode-3.0. Its build script compiles a small C helper with `cc` |
| Native translation | w2c2 (translator and, on the host only, its WASI library), SIMDe; nothing from them enters the image except w2c2's header code compiled into it | MIT; MIT |

The lists come from `cargo tree -e normal` for `x86_64-unknown-none`, including the proc-macro crates used only at build time.

## Commands

From Windows, in this repository, after T1's `setup.sh`, `build.sh` and `probe.sh`; [Commands.md](Commands.md) lists them all:

```sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh setup      # w2c2, SIMDe, wasmi-run
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh translate  # Pulley bytecode, w2c2 + gcc (about 17 minutes)
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh measure    # the tables above (about 6 minutes)
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh size       # interpreter image sizes (a few minutes)
```

Everything they fetch or build stays in `/work/t3` inside the distribution: w2c2 and SIMDe cloned into empty directories at pinned revisions, the crates from crates.io at exact versions. Every gcc and cargo step runs at most four jobs.

## What T5 to T9 inherit

- **The choice is the user's** (D19). With Wasmi, T5's SDK volume holds `rustc.wasm` and `wild.wasm` as T1 measured them, and T6 writes the guest application around `wasmi` and the WASI layer. With the native translation, T5 holds the two PIEs instead, `klib::elf::MAX_SIZE` rises, and T6 adds the C library subset.
- **SIMD.** `rustc.wasm` uses SIMD128. A runtime without it refuses the module, so Wasmi needs its `simd` feature, which adds two thirds to its code (1.07 to 1.78 MB). Building `rustc.wasm` without `simd128` would remove the need, but was not tried.
- **Guest speed is unmeasured.** The margin to 120 seconds is large for both interpreters, but T6 measures the real figure.
