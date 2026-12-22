# AD17 route 4, step T6: the runtime in the guest

Status: implemented on 2026-12-11 (issue #323, step T6 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #61 and #62, decisions D19, D24, D25, I101 and I105). The guest builds `tools/fixtures/ad8/hello.rs` and `tools/apps/files.rs` with the SDK's `rustc.wasm` and `wild.wasm` under Wasmi, and both images install and run. `py -I tools/scripts/test_ad17_wasi.py` is the acceptance run.

## Project programs (AD26)

In Term, change to the project directory and type `wasi run hello.wasm world`.
The command loads a project file through the file service and calls its Preview 1
`_start`. The module sees `hello.wasm` as argument zero and `world` as argument one.
All following words, including `--then`, are arguments. The environment is empty.
Standard input, output and error use the shell streams, including redirection.
The shell receives the program's exit status, or 125 on a load error or trap.

The sole preopen is the project's root at `/`. This mode exposes direct files
only, with no SDK, temporary mounts or network. Files are limited to 4 MiB each.
Wasmi permits one linear memory up to 64 MiB and one table up to 262144 entries.
These limits apply at instantiation and on growth. The application's existing
process grant also bounds interpreter and file buffers. Ctrl+C cancels the
process. The kernel drops open write handles without committing their buffers.
Writes already closed remain visible.

Project programs use the [AD13](AD13-TLS.md) RTC and RDRAND policy. The first
monotonic read measures TSC ticks across two consecutive RTC second boundaries.
Later reads scale elapsed ticks to nanoseconds and clamp regressions. Calibration
can take two seconds and scheduling delays affect accuracy. A failed RTC read
returns `EIO`. A readable but frozen RTC can still return a wall time. It
prevents initial monotonic calibration, as do skipped or backward seconds.
After calibration, monotonic reads use only the TSC. An unavailable RDRAND
source, failed health check or exhausted retries returns `EIO`. CPU clocks
return `ENOTSUP`. Only the compiler invocation below keeps the fixed random
seed and raw ticks.

The WHPX fixture measures a new RTC second after calibration and requires a
monotonic delta of 900 to 1100 ms (10% tolerance). The same check rejects
identical timestamps. This tests scaling against a separate interval on the
same RTC. It cannot detect drift shared by both clocks. Two successful,
distinct 32-byte draws exercise the guest entropy path. Host tests inject
unavailable time and entropy through `Sys` and check for `EIO`. They do not
simulate a stuck hardware RTC, a missing CPU feature, repeated native RDRAND
values or exhausted hardware retries.

### Offline commands

The [AD26.1 survey](AD26-WASI-Survey.md) records what unmodified builds of seven tools do in this runtime.

The [WHPX scenario](Commands.md#ad17-guest-toolchain-and-sdk) seeds a disposable
project with these modules. A fresh developer image contains the runtime only.
The modules are neither installed packages nor part of the compiler volume.
The same modules also install as [module packages](AD18-Packages.md#module-packages),
which run by name from any project.
The [test](../tools/scripts/test_ad26_wasi.py) pins source URLs and SHA-256
digests. The [build recipe](../tools/fixtures/ad26/build.sh) uses wasi-sdk 34.

| Program | Input and licence | Scope |
|---|---|---|
| Lua 5.4.8 | Upstream source, MIT | `wasi run lua.wasm test.lua`. Wasmi lacks exception handling, so Lua throws trap, including protected calls and coroutine yields. Temporary files and system commands are unavailable. |
| QuickJS-ng 0.18.0 | Upstream `qjs-wasi.wasm`, MIT | `wasi run js.wasm test.js`. Script mode only. |
| jq 1.8.1 | Upstream release source, MIT with bundled notices in COPYING | `wasi run lua.wasm data.lua \| wasi run jq.wasm .answer`. No oniguruma or decnum. Malformed JSON reports a parse error on stderr and exits 5. |
| SQLite 3.50.4 | Upstream amalgamation, public domain | `wasi run sql.wasm db <init`. The [command adapter](../tools/fixtures/ad26/sql.c) accepts SQL on stdin, one complete batch per line up to 4095 bytes. |

The SQLite input limit excludes the optional final LF. The adapter checks
each batch before execution. A NUL or a 4096th byte returns status 6 and
discards changes from all batches in that invocation.

SQLite operates on a private deserialized image, with temporary storage in
memory. End input with all transactions closed to publish the invocation as
one unit. SQL COMMIT alone does not publish it. An error or cancellation before
publication leaves the previous image intact. Publication is the file service's
atomic handle close. A fresh process sees the complete replacement afterwards.
Readers can use the previous image while a transaction runs. Use a single writer.
The adapter compares the original image again before writing and refuses a stale
snapshot, but the service has no lock or atomic compare-and-swap between that
check and close. Concurrent writers, WAL, ATTACH and the sqlite3 shell's dot
commands are unsupported.

In the [offline run](screenshots/2026-12-14-002721-ad26-offline-terminal.png)
on 2026-12-14, the monotonic clock advanced 1,000,032,492 ns across one RTC
second. Lua printed 42 and QuickJS printed 49. jq extracted 42 from
Lua's output and returned 5 for malformed input. SQLite reopened a committed
42, showed 142 inside a transaction, then reopened 42 after Ctrl+C. File,
handle, channel, queued byte and window counts returned to baseline.
The transcript check rejects extra digits in jq and SQLite results. The host
snapshot test checks each invocation separately, including failed publication,
unfinished SQL, stale writes and a damaged image. With and without a final LF,
4095 bytes pass, while 4096 bytes and embedded NULs leave the original database
byte-for-byte intact.

## Compiler invocation

`tools/apps/wasi.rs` is an ordinary guest application, installed as `wasi`. It runs WebAssembly modules one after the other in one process:

```text
wasi [--map GUEST=SRC]... [--env NAME=VALUE]... MODULE ARG... [--then MODULE ARG...]...
```

A build is two modules, `rustc.wasm` writing a `staticlib` archive and `wild.wasm` linking it, as T1's `compile.sh` runs them. Because both run in the same process, the archive passes between them in memory. MODULE is a guest path, usually on the SDK volume, and each module gets its file name without `.wasm` as its first argument. The runtime's status is the first module status that is not 0, or the last one; 125 when a module cannot be loaded, is invalid or traps, and for a usage error.

The application links the `wasirt` crate (`wasirt/`), which holds the WASI layer and is built by cargo for `x86_64-unknown-none` like `tls`; the application itself is linked by plain `rustc` with `--cfg tos_heap` (I105). The crate depends on `wasmi` 2.0.5 with the features `validate`, `simd` and `portable-dispatch` (I105 says why not the tail-call dispatch), and `cargo tree -p wasirt -e normal` shows exactly the 8 crates D25 approved: `wasmi`, `wasmi_core`, `wasmi_ir`, `wasmi_collections`, `wasmparser`, `libm`, `spin` and `bitflags`. Nothing else is added, and the kernel depends on none of them.

## The file system

The guest sees one tree, `/`, preopened as descriptor 3. Each part of it comes from one of three places:

| Source | `--map` SRC | Reads | Writes |
|---|---|---|---|
| The SDK volume, drive `L` | `L:` or `L:/<dir>` | The tree and sizes come from the volume's `Manifest.TXT`, read once; a file is read by offset through `file_open(.., OPEN_SDK)` and `file_read_at`, 64 KiB per call | Refused (`EROFS`) |
| A project of the file service | `.` (the project of the current directory) or a project name | The whole file, `file_open` and `file_read` | Buffered in memory from the open; the file is replaced at close by `file_write` and `handle_close`, so the kernel's write right is checked at the open. A project is flat: no directories, no deeper path |
| Memory | Any path no `--map` covers, `/tmp` among them | | Files and directories of any depth, in the runtime's heap |

Since a project write goes through the kernel's write handle, a confined runtime's every reach outside its workspace is refused by the kernel, not by the runtime (AD16): a project other than its own is `E_RIGHTS`, which the runtime notes in the log and stderr as `wasirt: <path>: E_RIGHTS` and gives the module as `EACCES`. Every other kernel error but `E_NOENT` is noted the same way. Paths never climb above `/` (`ENOTCAPABLE`), and absolute paths relative to a descriptor are refused as WASI requires.

Temporary files stay in memory: `rustc` makes its temporary directory and the archive under `/tmp`, and Wild reads the archive from there, so nothing of a build but its output reaches drive C. A rename between memory and a project is `EXDEV`.

## The calls

The 27 `wasi_snapshot_preview1` calls T1 recorded ([AD17-Route-Probe.md](AD17-Route-Probe.md), "Imported calls"): the 26 of `wild.wasm` and `fd_fdstat_set_flags` of `rustc.wasm`. Notes on what is not obvious:

- `clock_time_get`: the real-time clock is call 34 `clock_time` in whole seconds; the monotonic and CPU clocks are the time stamp counter, uncalibrated (a recorded shortcut: the compiler's own timings are not used).
- `random_get`: a fixed-seed xorshift generator. The compiler uses it for temporary names and hash seeds, not for secrets, and builds stay reproducible.
- `path_readlink` is `EINVAL` for an existing path (there are no links) and `ENOENT` otherwise; `path_link` is `ENOTSUP`, so a caller copies instead.
- `fd_readdir` lists a directory in name order with the next entry's index as the cookie; a project's listing is `dir_list`'s files.
- `proc_exit` ends the module with its status; the runtime goes on to the next module.

Every other import, `playground::spawn` of `rustc.wasm` among them, is linked as a trap that names it: a call fails with `call outside the recorded set: <module>::<name>` in the log, and the runtime's status is 125. A module that imports such a function and never calls it still runs, as under T1's `unknown-imports-trap`. There is no thread call, no process spawn and no mapping of files: the runtime has one thread, the modules have no call that starts anything, and files are read into memory or by offset.

## The process

- **Confined without `LAUNCH_NET`.** The supervisor or a launcher starts the runtime with `LAUNCH_CONFINE` from `/<project>`. The SDK volume is read through `OPEN_SDK`, which a confined process may use (AD16): it is read-only and holds no project.
- **Memory.** The runtime is installed with `memory=1024` in its manifest. A build holds `rustc.wasm` (147 MB) while Wasmi parses it, then Wasmi's copy of the function bodies, the module's linear memory of up to 189 MiB, which grows by doubling, and the translated functions.
- **Heap.** `tos.rs`'s allocator maps every allocation as its own page, which millions of small allocations cannot afford. With `--cfg tos_heap` the SDK leaves the global allocator to the application, and the runtime keeps free lists of blocks of 16 bytes to 32 KiB, carved from 64 KiB regions, with larger allocations as their own regions. Blocks are reused, never given back.
- **Stack.** The runtime moves to an 8 MiB stack of its own before it runs anything, since a process's stack is 64 KiB. A shortcut: there is no guard page below it.

## Guest build times

Measured on 2026-12-11 in `test_ad17_wasi.py`'s debug kernel under QEMU with WHPX (`-cpu host`, `-m 2048`, one core) on the development machine (16 logical processors), with the runtime's own clock (call 34, whole seconds). Each module's time includes reading it from drive `L` and Wasmi's parsing and validation of it.

| Program | `rustc.wasm` | `wild.wasm` | Whole build, as the supervisor saw it | Host, same layer (`tests/host.rs`) |
|---|---|---|---|---|
| `hello.rs` | 22 s | under 1 s | 23 s | 5.7 s + 0.12 s |
| `files.rs` | 44 s | under 1 s | 44 s | 21.7 s + 0.16 s |

Both stay within the 120 seconds AD15 allows a build, so D25's choice stands. The guest is about two to four times slower than the host with the same interpreter loop; the remaining gap to T3's 12 s on the host is the portable dispatch (see I105): with Wasmi's tail-call dispatch the host builds `files.rs` in 14.0 s. Building the runtime's Wasmi with hardware floating point would allow tail calls in the guest too, but the target's soft-float ABI makes that a change of its own, not needed for the bound.

## Tests

- `cargo test -p wasirt`: two hand-assembled modules through Wasmi (one writes `hi` and exits 7; one calls `sock_accept` and fails with the name), the paths and mounts, the SDK refusing every change, memory files and directories, a project file reaching the project only at close, the `E_RIGHTS` note, and the manifest reader.
- `cargo test -p wasirt --release --test host -- --ignored`: on the host, the real `rustc.wasm` and `wild.wasm` from `target/sdk/stage` build `hello.rs` and `files.rs` through `wasirt` (5.7 and 21.7 s for `rustc`, 0.12 and 0.16 s for Wild on the development machine), both images pass `klib::elf::check_app`, the project holds only the sources and the image afterwards, and a confined build of another project's file fails with the `E_RIGHTS` note.
- `test_ad17_wasi.py`: the scenario below in one modern boot.

| Row | Scenario | Oracle |
|---|---|---|
| `ad17.hello` | The supervisor installs the runtime with a 1 GiB grant, puts the sources into `ws` and launches `wasi` confined to `ws`, without `LAUNCH_NET`, to build `/src/tools/fixtures/ad8/hello.rs` into `ws/App.ELF` | Both modules exit 0; the image installs from the project as `hello` (the install checks it with `klib::elf::check_app`), and `hello` writes its line and exits 5 |
| `ad17.files` | The same for `files.rs`, whose `#[path]` modules lie in a second mapped directory of `ws` and on the SDK volume | The image installs as `pwd`, and `pwd` from `/ws` writes `/ws` and exits 0 |
| `ad17.confine` | The runtime, confined to `ws`, maps the project `other` and asks `rustc.wasm` to compile its file | The compiler cannot read it and exits 1; the runtime notes `wasirt: other/x.rs: E_RIGHTS` |
| `ad17.unrecorded` | A module of `ws` that calls `wasi_snapshot_preview1::sock_accept` | Status 125 and `call outside the recorded set: wasi_snapshot_preview1::sock_accept` |
| `ad17.trace` | After all of these | The file service's top level and `ws` list exactly what they listed before the builds: no archive, object or temporary directory reached drive C |

The kernel's counts at the start and the end must be equal, and every process must have ended.

The same boot then runs T7's `build` rows, listed in [AD17-Build.md](AD17-Build.md).

## Limits

- One build at a time per runtime process, one thread. A second concurrent build is a second process.
- Project files are at most 4 MiB to write (`FILE_MAX`), and a project holds no subdirectories, so a source tree is mapped as several directories of one project, as `files.rs` is.
- A failed `file_write` at close keeps the kernel's write handle open, so the process's end drops it and the old file stays; the module sees the error from `fd_close`. After a trap, a project file the module still had open is not written either, and the runtime stops. Files a module leaves open at a normal exit are written.
- Each open SDK descriptor and each project file open to write holds one of the kernel's 16 open files until it is closed; past them an open fails with `ENOSPC` (the kernel's `E_LIMIT`). Both builds stay well below. A project file's size for `stat` is found by reading it, which costs a read per call of files at most 4 MiB.
- The SDK manifest's digests are not checked by the runtime; `SdkChk` (T5) checks them.
