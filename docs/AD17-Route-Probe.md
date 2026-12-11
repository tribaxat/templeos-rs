# AD17 route 4, step T1: host probe of a wasm-hosted compiler

Status: done on 2026-12-11 (issue #304, step T1 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #61 and #62, decision D19). Verdict: **go**. No stop condition of T1 was met. Nothing in the kernel or in `klib` changed; the probe's scripts are in `tools/prototypes/ad17/`.

## Question and answer

Can a `rustc` built for `wasm32-wasip1`, with Cranelift as its code generator, compile this project's guest applications for `x86_64-unknown-none` with the D15 flags, and what does it need from the system under it?

Yes. A `rustc` from nightly-2026-10-19 with 27 patches (24 from two community projects, 3 written for this probe), built for `wasm32-wasip1`, builds `tools/fixtures/ad8/hello.rs` and `tools/apps/files.rs` for `x86_64-unknown-none` under Wasmtime with one directory mapped to `/`. The Wild linker, also built for `wasm32-wasip1`, links the result. Both images pass `klib::elf::check_app`. `test_ad7_loader.py` and `test_ad10_files.py` pass with every guest image they build made by this pipeline (seven images, including `files.rs` and `shell.rs`).

| Stop condition of T1 | Result |
|---|---|
| Cannot emit `x86_64-unknown-none` | It does, after three small patches to `rustc_codegen_cranelift` (below) |
| Needs threads or a process spawn that cannot be removed | Neither: no thread import, and no spawn call is made. One unused import remains (below) |
| Peaks above about 1.5 GiB | 177 MiB of linear memory for `hello.rs`, 189 MiB for `files.rs` |

## What was built

Everything third-party was downloaded, built and run inside a new WSL2 distribution, `templeos-build`. Only the checked images were copied to Windows, to run the QEMU tests. One exception: the distribution's own 418 MB `.wsl` image was downloaded on Windows, checked against its SHA-256, never run there, and used only as the input of `wsl --import`.

The distribution needs the packages `build-essential curl git python3 time xz-utils` (`setup.sh` installs them). cmake and ninja are not needed, because bootstrap downloads the CI build of LLVM (`download-ci-llvm`) and its stage0 compiler, the beta of 2026-09-29 from `static.rust-lang.org`, pinned by the checkout's `src/stage0`. (This run also installed cmake, ninja-build, pkg-config and libssl-dev, which were not used.) Only nightly-2026-10-19 is needed from rustup; it builds `wild.wasm`. The distribution also holds stable 1.99.1, which rustup installed for Wild's `rust-toolchain.toml` when Wild was built natively for a comparison; the scripts do not use it.

| Part | Source and revision | Licence |
|---|---|---|
| Distribution | Ubuntu 26.04.1 LTS, `https://releases.ubuntu.com/26.04/ubuntu-26.04.1-wsl-amd64.wsl`, SHA-256 `48d56724b5c8e60f24893e83e73bbb58c60b3ca22fba3da977075420acd54104` (matches the release's `SHA256SUMS`). Imported with `wsl --import templeos-build <wsl-dir>\disk <file> --version 2`, `<wsl-dir>` being a directory of the user's choice; `/etc/wsl.conf` sets `appendWindowsPath=false`, so no Windows program is on its `PATH` | Ubuntu's |
| Compiler source | `rust-lang/rust` `b6eeb93c992027a03e1fd120b6652546396b142c` (nightly-2026-10-19, `rustc 1.101.0-nightly (b6eeb93c9 2026-10-18)`) | MIT or Apache-2.0 |
| Patch series 1 | `ryancbuckley/rust-playground-inbrowser` `f5298630dda0f2dc2b44f6ae1b54add7a77d8316`, all 23 patches of `patches/rust` (bjorn3's work to build `rustc` for wasm, rebased, plus the playground's). SHA-256 of the 23 files' `sha256sum` listing: `50d6aefb72d7401cceed5227aae7b338ddc86c428d2435bfb205a07cf4785992` | Apache-2.0 (repository); each patch under the licence of `rust-lang/rust` |
| Patch series 2 | `TeamNodeCraft/CogWasm` `b28b22f9e09bf3aa5f562c06633a7916ec91a219`: `compiler/patches/rust/0001-wasm-run-compiler-and-codegen-on-calling-thread.patch` (SHA-256 `0c6f3b9633c991ac5fdb5eb1e4e818b03237f1cd334d6efc7a1f2ecc49bd4ba1`) for `rustc`, and both patches of `compiler/patches/wild` for Wild (hashes under "Patches of this probe") | MIT or Apache-2.0; patches under the licence of the patched project |
| Patch series 3 | This probe: `tools/prototypes/ad17/patches/rust/0001` to `0003`; T2 added `0004` ([AD17-Linker.md](AD17-Linker.md)) | They modify `rustc_codegen_cranelift` (MIT OR Apache-2.0) and are offered under those terms (`patches/README.md`). No third-party source or binary is committed to this repository |
| Linker | `wild-linker/wild` `fd79578abb968275788428a6c639d967d974128f` (the revision CogWasm pins) | MIT or Apache-2.0 |
| WASI C library and clang for building `rustc` itself | `wasi-sdk-34.0-x86_64-linux.tar.gz` from the `wasi-sdk-34` GitHub release, SHA-256 `b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4` | Apache-2.0 WITH LLVM-exception |
| Host wasm runtime (probe only) | Wasmtime `wasmtime-v50.0.2-x86_64-linux.tar.xz` from the `v50.0.2` GitHub release, SHA-256 `5db0ca8e838ab95a51ba9acdf11f42888bcd0092dda45a86129ae540c4fa952c` | Apache-2.0 WITH LLVM-exception |
| Bootstrap toolchain for Wild | `rustup-init.sh` from `sh.rustup.rs`, SHA-256 `d890e2fef6fa991b19cde2e608199bc1dca4e37f41f884edf8849ff693048de6`; nightly-2026-10-19. The rustup binary the script downloads was not hashed (accepted for the probe); rustup checks the toolchain archives against the channel's SHA-256 manifest | MIT or Apache-2.0 |

What the projects really do, checked by reading their patches and scripts rather than their descriptions: the playground series makes `rustc` build for `wasm32-wasip1(-threads)`, links `rustc_codegen_cranelift` statically (a wasm `rustc` cannot load a backend library), stops loading dylibs, exits without unwinding on fatal errors and routes the link step to a host import `playground::spawn`; most of its remaining patches serve wasm output and wasm procedural macros, which this probe does not use. Its patch 0006 removes Cranelift's native backends from a wasm-hosted compiler, which this probe's patch 0002 undoes for x86-64. CogWasm's `rustc` patch runs the compiler and its code generation on the calling thread, which plain `wasm32-wasip1` needs because it has no threads. CogWasm's Wild patches give Wild a single-thread pool on `wasm32-wasip1` and drop all-zero wasm data segments. Neither project builds for a native target from a wasm host; that was the open question.

### Patches of this probe

| Patch | SHA-256 | What and why |
|---|---|---|
| `0001-cg_clif-assemble-asm-wrappers-in-process-on-WASI.patch` | `18d57d127ba5de8d1c94768e24fee53be2daad21ca281953c446f80c0687b717` | Cranelift cannot compile `asm!`. `rustc_codegen_cranelift` writes each `asm!` as a small assembly wrapper and assembles it by spawning `rustc` with the LLVM backend, which a WASI host cannot do. The patch adds `wasi_as.rs`, an encoder for exactly the wrapper's directives and instructions (push, pop, `mov` between 64-bit registers and `[base+disp]`, `ret`, `ud2`) and a few template instructions (`syscall`, `hlt`, `pause`, `int3`, `nop`, `cli`, `sti`). Any other line is a compile error that names it. On WASI every `global_asm!` goes through it as well, not only `asm!`. `tools/prototypes/ad17/asm_diff.py` assembles every accepted form (push and pop of all 16 registers, `mov` between all register pairs, `mov` to and from `[base+disp]` for every base, register and eight displacements, the 9 plain instructions: 4,393 instructions) with it and with GNU `as`: the `.text` bytes are identical. The objects differ in section alignment and empty sections. The script also checks that ten forms outside the subset are refused |
| `0002-cg_clif-keep-the-x86-64-backend-in-a-wasm-hosted-com.patch` | `23cd821539c3e1eba65c2dbec2a6b97b7032c9cb4bdf541ff91025d260b78169` | Enables Cranelift's `x86` feature on a wasm host as well |
| `0003-cg_clif-emit-statics-in-.note.-sections-as-SHT_NOTE.patch` | `eb26d7776087872c14fb849e2fb56b55faeb1d7bc7c8cdf527af7e0a3f12ef1d` | Cranelift put `tos::ABI_NOTE` (`#[link_section = ".note.templeos.abi"]`) in a `PROGBITS` section, so the linker made no `PT_NOTE` and `check_app` refused the image with "no ABI note". LLVM types such sections `SHT_NOTE`; the patch does the same. It affects native Cranelift builds too |

The two Wild patches are CogWasm's `0001-wasm-omit-zero-data-segments.patch` (`8589abdaa56d59f092dcaeb6dab2cad85cb6923cac630e88f52c837f759ed88c`) and `0002-wasip1-single-thread-pool.patch` (`6e9c98909f21ea3d13285b4a2aef45bc36188255951b3aea97efd2d5a3e9de33`).

## Commands

From Windows, in this repository (each script documents itself):

```sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/setup.sh   # sources, patches, tools
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/build.sh   # rustc.wasm + sysroot, wild.wasm
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/probe.sh   # the measurements below
wsl -d templeos-build -u root -- python3 -I /mnt/c/<worktree>/tools/prototypes/ad17/asm_diff.py
py -I tools/prototypes/ad17/probe.py check   # klib::elf::check_app on Hello.ELF and Files.ELF
py -I tools/prototypes/ad17/probe.py ad7_loader   # test_ad7_loader.py, every guest image by rustc.wasm
py -I tools/prototypes/ad17/probe.py ad10_files   # test_ad10_files.py, likewise
```

`build.sh` runs `./x.py install` with `tools/prototypes/ad17/bootstrap.toml`: host `wasm32-wasip1` with Cranelift as its only backend, targets `wasm32-wasip1` and `x86_64-unknown-none`, a 32 MiB stack linked into `rustc.wasm`, four jobs. The `x.py` step took 20 minutes 7 seconds and at most 2.4 GB of memory on the development machine, and `wild.wasm` 2 minutes 20 seconds more, about 23 minutes in all. The native stage-1 compiler that builds `rustc.wasm` uses LLVM (downloaded by bootstrap); `rustc.wasm` contains Cranelift only. `core`, `alloc` and `compiler_builtins` for `x86_64-unknown-none` are prebuilt by that stage-1 compiler, as `x.py dist` would ship them.

Each application is built in two steps under Wasmtime, which is given the one directory `/work/probe/root` as `/` (the sysroot, the sources and the outputs):

```sh
wasmtime run --allow-precompiled -W unknown-imports-trap=y --dir /work/probe/root::/ rustc.cwasm \
  --edition 2024 --target x86_64-unknown-none -C code-model=small -C relocation-model=pie \
  -C panic=abort -C opt-level=1 -C strip=debuginfo \
  --sysroot /sysroot --crate-type staticlib -o /out/Files.ELF.a /src/tools/apps/files.rs
wasmtime run --allow-precompiled --dir /work/probe/root::/ wild.cwasm \
  -m elf_x86_64 -u _start /out/Files.ELF.a --as-needed -Bstatic --eh-frame-hdr -z noexecstack \
  -o /out/Files.ELF --gc-sections -pie -z relro -z now --strip-debug --entry=_start --no-dynamic-linker
```

The flags are D15's, as `test_ad10_files.py` passes them. The crate is built as a `staticlib` because `rustc` cannot start a linker under WASI; an archive is written in process. The Wild arguments are the ones `rustc --print link-args` shows for `rust-lld` with the same flags, plus `-m elf_x86_64` (Wild has no default target on a wasm host) and `-u _start` (to pull the entry from the archive). `probe.py ad7_loader` (or any other QEMU test, [AD17-Linker.md](AD17-Linker.md)) runs the unchanged test script with each `rustc` call for `x86_64-unknown-none` redirected to `compile.sh`, which runs these two steps with the test's own flags, source and `AD7_BAD`.

## Measurements

Development machine: 16 logical processors, 32 GB, Windows 11 with WSL2. `rustc` is single-threaded here. Times are wall times of the whole Wasmtime process.

### Imported calls

`rustc.wasm` imports 27 functions, `wild.wasm` 26, all from `wasi_snapshot_preview1` except one:

- Both: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_filestat_get`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_link`, `path_open`, `path_readlink`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit`, `random_get`, `sched_yield`.
- `rustc.wasm` only: `fd_fdstat_set_flags`, and `playground::spawn`, the link hook of the playground's patch 0003. A `staticlib` build never calls it, so Wasmtime is told to define unknown imports as traps. A guest runtime can do the same, or the patch can be dropped.
- `wild.wasm` only: `fd_filestat_set_size`.

No `thread-spawn` import, no socket call, no `poll_oneoff`. Neither module imports its memory; each defines one memory with no maximum (`rustc.wasm` starts at 681 pages, 42.6 MiB).

Calls actually made while building `files.rs` (from Wasmtime's `wasmtime_wasi=trace` log; the traced build is byte-identical to an untraced one):

| `rustc.wasm` | count | `wild.wasm` | count |
|---|---|---|---|
| `clock_time_get` | 1,869 | `path_filestat_get` | 3 |
| `fd_write` | 844 | `fd_filestat_get` | 3 |
| `path_readlink` | 66, all failing (no links) | `args_get`, `args_sizes_get` | 3 each |
| `fd_read` | 53 | `path_open`, `fd_read`, `fd_close`, `fd_fdstat_get`, `fd_prestat_get` | 2 each |
| `fd_fdstat_get` | 50 | `random_get`, `proc_exit`, `path_unlink_file`, `fd_write`, `fd_seek`, `fd_prestat_dir_name`, `fd_filestat_set_size`, `environ_sizes_get`, `clock_time_get` | 1 each |
| `path_open` | 41 | | |
| `fd_close` | 40 | | |
| `fd_filestat_get` | 31 | | |
| `path_filestat_get` | 30 | | |
| `fd_seek` | 28 | | |
| `path_unlink_file` | 7 | | |
| `fd_readdir` | 4 | | |
| `path_create_directory`, `path_remove_directory` | 3 each | | |
| `args_get`, `args_sizes_get`, `fd_prestat_get` | 2 each | | |
| `random_get`, `path_rename`, `fd_prestat_dir_name`, `environ_sizes_get` | 1 each | | |

So a guest runtime needs 21 distinct calls for `rustc` and 18 for Wild, 23 together: files by path with directories, rename and unlink (`rustc` makes and removes a temporary directory for the archive), a clock, random bytes, arguments and the environment. `rustc` imports but did not call `sched_yield`, `path_link`, `fd_fdstat_set_flags`, `environ_get` and `proc_exit` (it returns from `main`) in this build.

### Threads and child processes

None. `rustc` ran its compiler and code generation on the calling thread (CogWasm's patch), the archive was written in process, and `asm!` was assembled in process (patch 0001). Wild ran on its single-thread pool. The only child-process path, `playground::spawn`, is never called.

### Peak linear memory

Found by bisecting Wasmtime's `-W max-memory-size` in 64 KiB pages until the build failed; both steps run under the same cap. The figure is the largest linear memory either module grew to.

| Program | Peak linear memory |
|---|---|
| `hello.rs` | 2,832 pages = 177 MiB |
| `files.rs` | 3,025 pages = 189 MiB |

Native `rustc` with LLVM peaked at 74 and 108 MiB working set for the same programs (decomposition document, "Measurements"). The difference is mostly the 42.6 MiB `rustc.wasm` starts with and the archive of `core`, `alloc` and `compiler_builtins` that a `staticlib` build reads and writes. The host process (Wasmtime, the compiled module and the memory together) peaked at 331 MiB resident for `hello.rs` and 344 MiB for `files.rs`; Wild at 50 MiB.

### Wall time

Three builds each, with modules precompiled to native code by Wasmtime (`wasmtime compile`: 20.3 s once for `rustc.wasm`, 1.6 s for `wild.wasm`):

| Program | `rustc.wasm` | `wild.wasm` |
|---|---|---|
| `hello.rs` | 0.37, 0.48, 0.72 s | 0.01 s each |
| `files.rs` | 1.47, 1.95, 1.32 s | 0.01 to 0.02 s |

These are times for code translated ahead of time to native x86-64 by Cranelift. T3 measured the interpreters and a translation to C for the guest ([AD17-Runtime.md](AD17-Runtime.md)).

### File sizes

| File | Bytes |
|---|---|
| `rustc.wasm` | 147,098,401 (SHA-256 `11af0c5a76b236c23311cb63ae9f2d4ac77c2ed45b77e40b111c4119bc3fa92f`) |
| `wild.wasm` | 11,585,108 (SHA-256 `950b2513186348e6f069fe13f78be155b592fa9e64626d01eb5b15bb61c89b92`) |
| `rustc.cwasm` (Wasmtime's native translation) | 316,742,848 |
| `wild.cwasm` | 26,764,608 |
| Sysroot for `x86_64-unknown-none`, total | 85,648,415 |
| of which `libcore-e4067c7d4d46c3f5.rmeta` / `.rlib` | 68,475,596 / 1,535,666 |
| `liballoc-bc8bb4d64d31944e.rmeta` / `.rlib` | 8,569,511 / 443,338 |
| `libcompiler_builtins-1ed0f4b45619967d.rmeta` / `.rlib` | 2,365,110 / 4,259,194 |
| `Hello.ELF.a` (intermediate archive) | 5,817,368 |
| `Files.ELF.a` | 6,644,342 |
| `Hello.ELF` | 46,424 (SHA-256 `443c7412fef217a729c3c76a107946d30705ea0be4a4a734d8c764dde135594f`) |
| `Files.ELF` | 287,384 (SHA-256 `d4349a49a5b80938ee91f104f566366e6dae4bae89673f57d4211e6c5d2d2f82`) |

So an SDK volume (T5) for this route holds about 244 MB: the compiler, the linker and the sysroot. The `.rmeta` files cannot be dropped: T5 found that these `.rlib` files hold only a metadata stub ([AD17-SDK.md](AD17-SDK.md)). X1 (#301, pull request 317) raises the file bound to 4 MiB, far below the 147 MB `rustc.wasm` and the 244 MB volume, so the SDK files need reads by offset of files that size, or a volume read outside the file service.

Licences of what the two modules contain, for T5:

- `rustc.wasm`: the compiler (MIT OR Apache-2.0); Cranelift 0.137.1 (Apache-2.0 WITH LLVM-exception); clif-to-wasm 0.3.0 (Apache-2.0 WITH LLVM-exception), linked in by the playground series although this probe does not use it, as is wasmi 1.1.0 for wasm procedural macros (MIT OR Apache-2.0); wasi-libc from wasi-sdk 34 (Apache-2.0 WITH LLVM-exception, with MIT-licensed parts from musl); and the compiler's crates.io dependencies, which the rust repository's `tidy` check limits to the permissive licences listed in `src/tools/tidy/src/deps.rs` (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode and combinations of them).
- `wild.wasm`: Wild (MIT OR Apache-2.0), wasi-libc as above, and crates that are mostly MIT OR Apache-2.0, among them `colored` 3.1.1 (MPL-2.0), `zstd` 0.14.3, `zstd-safe` 8.2.0 and `zstd-sys` 2.1.2 (BSD-3-Clause), `serde-keyvalue` 0.1.0 (BSD-3-Clause) and `ryu` 1.0.23 (Apache-2.0 OR BSL-1.0). `zstd-sys` compiles the zstd C library into `wild.wasm` with wasi-sdk's clang; Building Wild without its default features leaves it out ([AD17-Linker.md](AD17-Linker.md)). The list comes from `cargo metadata` for `wasm32-wasip1`, so it may name a crate that is not linked.

The images are larger than LLVM's (4,296 and 71,520 bytes for the same programs). In a native comparison of `files.rs` linked by Wild (rustup's Cranelift preview component of the same nightly, the same D15 flags with `-C opt-level=1 -C strip=debuginfo`), Cranelift's `.text` was 117,133 bytes against LLVM's 52,734, and Cranelift added 22,036 bytes of `.eh_frame`; Wild's layout adds padding of its own (LLVM's `hello.rs` objects give 4,288 bytes with `rust-lld` and 8,400 with Wild). Both are far below AD8's 1 MiB image bound. `Files.ELF` is above the 64 KiB file limit, as LLVM's already is; X1 lifts that limit.

### Checks and tests

- `klib::elf::check_app` (`py -I tools/prototypes/ad17/probe.py check`, built from `tools/prototypes/ad17/check.rs`): `Hello.ELF` and `Files.ELF` accepted, four `PT_LOAD` segments each (read-only, executable, two writable) and the ABI note. Without patch 0003 it refused Cranelift's images with "no ABI note".
- `test_ad7_loader.py` with `Loader.ELF`, `Peer.ELF` and `App.ELF` from `rustc.wasm`: `test_ad7_loader: ok` (S11, S13, peer, every malformed copy refused with its reason, counts equal).
- `test_ad10_files.py` with `Ad10Sup.ELF`, `Shell.ELF`, `Files.ELF` and `Tool.ELF` from `rustc.wasm`: `test_ad10_files: ok` (the shell's whole script, the installed file commands, `shell exit 0`, counts equal).

Both QEMU tests ran on 2026-12-11 under `-accel whpx -cpu host`, the tests' default.

## What T2 to T9 inherit

- **Inline assembly is limited.** Patch 0001 covers the SDK's one `asm!` (`syscall` in `tools/sdk/tos.rs`, and the same one in `tools/fixtures/ad6/common.rs`) and the wrapper code around it, and on WASI it handles every `global_asm!` too. The encoder is a closed subset: a form outside it is a compile error that names the line, but a wrong encoding of an accepted form would be silent, which is why `asm_diff.py` compares every accepted form with GNU `as`. Code outside the subset fails to compile; `tools/fixtures/ad6/culprit.rs:42-68` is an example (8-bit registers, `call`, `div`, `in`, `pushfq`, memory immediates, labels). A general x86-64 assembler in the guest would be a separate item.
- **Soft-float warning.** `x86_64-unknown-none` is a soft-float target and Cranelift ignores that: `rustc` warns "target feature `soft-float` must be enabled to ensure that the ABI of the current target can be implemented correctly" and says it will become a hard error. Cranelift's code may use SSE registers. The kernel saves and restores the SSE state at every ring-3 entry (`kernel/src/cpu/ring3.rs`, `fxsave64`), so the programs run correctly, but a float passed between Cranelift code and the LLVM-built `core` would use different conventions. Before the warning becomes an error, the pinned compiler must either keep accepting it or Cranelift must gain a soft-float mode; the pinned nightly makes this a T5 choice, not an immediate risk. T5 kept the pinned compiler and recorded which float operations must not reach the sysroot; #459 then made the compiler pass floats in integer registers on this target, which removed both the warning and the restriction ([AD17-SDK.md](AD17-SDK.md), "Soft float").
- **One unused import.** `playground::spawn` should be removed from the pinned compiler or stubbed by the guest runtime.
- **The linker step is separate.** The guest's `build` command (T7) runs `rustc` and then Wild, as `compile.sh` does.
- **Wild works for this target.** T2 compared it with an in-house static-PIE linker and recommends Wild without its default features ([AD17-Linker.md](AD17-Linker.md)).
- **Memory.** About 190 MiB of linear memory for `files.rs` is above the default 16 MiB process bound. Since X2 (#321, I90) the frame pool is sized from the memory map (about 1,450 MiB under `-m 2048`) and the supervisor can grant more at launch; the grant must cover that plus the runtime's own needs: the 147 MB `rustc.wasm` (or its translation) and whatever of the 85.6 MB sysroot the runtime keeps in memory. On the host, Wasmtime with the precompiled module and the memory together was 331 to 344 MiB resident, which is the better first estimate of a grant.

## Build environment

The distribution `templeos-build` is at `<wsl-dir>\disk\ext4.vhdx`, 22.2 GB after the probe; the build directory `/work` inside it holds 14 GB (12 GB of it the `rust` checkout with its build). No administrator rights or restart were needed. The user's other distributions were not touched. `setup.sh` can be rerun; if a patch failed to apply, it refuses the partly patched checkout until `/work/rust` is deleted.
