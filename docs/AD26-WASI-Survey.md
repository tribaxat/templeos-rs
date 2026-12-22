# AD26.1: WASI compatibility of seven third-party tools

Status: measured on 2026-12-22 (issue [#596](https://github.com/AMisljenovic/templeos-rs/issues/596)) on main at `553ae2e7`. This is a record of what the [project runtime](AD17-WASI.md#project-programs-ad26) does with each tool. It changes no runner code and adds no tool to an image or a package.

## Result

An unmodified build is upstream source, or a published module, that nobody patched for this project. Build options that the upstream project offers are allowed and listed.

| Tool | Unmodified WASI build | In the guest | First failing operation |
|---|---|---|---|
| Lua | Published by a third party, 5.4.6. Upstream publishes none and the 5.4.8 source does not build | Fails | Old interface: `wasi_unstable::fd_prestat_get` |
| QuickJS-ng | Published by upstream, 0.18.0 | Runs scripts and project files | Timer: `poll_oneoff` |
| jq | Built from the 1.8.1 source, with its regular expressions | Runs | None found in the three cases |
| SQLite | Built from the 3.50.4 source with one upstream option | Runs in memory only | Database file: `path_create_directory` for the lock |
| curl | None for Preview 1. A WASIX port of 8.4.0 is published | Does not load | Shared memory (threads) |
| Git | None found, and the 2.56.1 source does not build | Not run | Build: `syslog.h` is missing |
| BusyBox | None. A patched port of 1.38.0 is published, and the 1.37.0 source does not build | Port does not load | Exception handling in the module |

No unmodified Preview 1 build of curl, Git or BusyBox was found. The ports of curl and BusyBox need features that the runtime lacks: threads and WASIX calls for curl, and exception handling and host functions for BusyBox. Git has no port to run. Lua, QuickJS-ng and SQLite have runtime failures. The [adapted Lua](#lua) runs a project script in QEMU.

The published modules were looked up on 2026-12-22 in each project's releases, GitHub repository search and the Wasmer registry. A build published elsewhere may have been missed.

## Commands

The commands need the `templeos-build` WSL distribution with wasi-sdk 34, as [the AD26 scenario](Commands.md#ad17-guest-toolchain-and-sdk) does. Run that scenario first, because the survey reuses its adapted `lua.wasm`.

```sh
py -I tools/scripts/test_ad26_wasi.py --fetch
py -I tools/scripts/test_ad26_wasi.py
py -I tools/scripts/ad26_survey.py --fetch
py -I tools/scripts/ad26_survey.py --build
py -I tools/scripts/ad26_survey.py --imports
py -I tools/scripts/ad26_survey.py
```

[ad26_survey.py](../tools/scripts/ad26_survey.py) pins every URL and SHA-256 digest. [survey.sh](../tools/fixtures/ad26/survey.sh) holds the source builds. The last command installs a disposable drive and boots twice under WHPX without a network card. A supervisor launches `wasi run <module> <arguments>` in the project `demo`, and the script compares the status and output with the cases recorded in it. Downloads and modules stay in `target/ad26-survey` and are not committed.

Both runs passed on 2026-12-22, and the guest's file, handle, channel and window counts returned to their start values. The AD26 scenario also typed `wasi run lua.wasm test.lua` into Term and read `Lua 42`.

As a control, wasmtime 50.0.2 ran some of the same modules on the host with `wasmtime run --dir .::/ -W exceptions=y`. A module that works there and fails in the guest shows a gap in our runtime.

## Inputs

| File | Version | Licence | SHA-256 |
|---|---|---|---|
| Lua source | 5.4.8 | MIT | `4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae` |
| `@antonz/lua-wasi` package | 5.4.6 | MIT | `2b69ee6e70c4e1ed4c7b30488a7464e11303b2f54941dc54bd5d02ff1ce54a49` |
| QuickJS-ng `qjs-wasi.wasm` | 0.18.0 | MIT | `2c218412cb8b17e46ee91bea7556ec38f5b9b6bd6312fddd3ceeed14aa71eaaa` |
| jq source | 1.8.1 | MIT, bundled notices in `COPYING` | `2be64e7129cecb11d5906290eba10af694fb9e3e7f9fc208a311dc33ca837eb0` |
| Wasmer `jq` package | 1.6 | None stated by the package. jq itself is MIT | `e514ad96b54ae0fc8819ff9637f632196ec6d66e07c63b7f6b83d1f1a412a497` |
| SQLite amalgamation | 3.50.4 | Public domain | `1d3049dd0f830a025a53105fc79fd2ab9431aea99e137809d064d8ee8356b032` |
| SQLite's own `sqlite-wasm` | 3.50.4 | Public domain | `36f8ad58338ddfa09080ff921a1fe3566e33e5a88b97b650495a7f4a1c1497df` |
| `@antonz/sqlite-wasi` package | 3.44.2 | MIT build, public-domain SQLite | `bebbd95468fe448d8e072bc5cea065ca655b060438e4f487989bffb478ea2bed` |
| `breeze833/sqlite-wasi` package | 3.54.1 | MIT build, public-domain SQLite | `9d1c4268984c54d45201d0eccb5877edd6221a9c7a5ca36773b87e09b7a398e3` |
| curl source | 8.24.0 | curl licence | `fc2186817a3966cc99567da5d7284bcd5ed0538d654a634f666ebeeeebe4b174` |
| Wasmer `curl` package (WASIX port) | 8.4.0 | None stated by the package. curl uses the curl licence | `fdf0f2916f48a65d6e2bcf2bcdaa72e819d4027a6628b85185803f26fcdd8765` |
| Git source | 2.56.1 | GPL-2.0 | `f0b0bf89264b9bd2e1c640363e7529643989da76281600473c50745cd34a607f` |
| BusyBox source | 1.37.0 | GPL-2.0 | `3311dff32e746499f4df0d5df04d7eb396382d7e108bb9250e7b519b837043a4` |
| `breeze833/busybox-wasi` module (patched port) | 1.38.0-build1 | GPL-2.0 | `65692c9a623f5707bc72fbbc7f5ca3d46e1a87df7cab2561c49fa981790f73cc` |

The Git and curl source digests were computed from the download. The Git digest also matches kernel.org's checksum list, and the BusyBox digest matches the checksum file beside the download.

The modules that the survey builds, with wasi-sdk 34:

| Module | SHA-256 |
|---|---|
| `src-jq_src.wasm` | `53262d3d04420bf97f39bca9891b31077e2a10d3465f3451c5ca73f72115cf8a` |
| `src-sqlite_nosystem.wasm` | `0e57da6e000102d126219cc230c323e2fc89049b99886b6cc742409b5e7e5378` |
| `src-lua_shim.wasm` | `d5f22fba9972a0c1363e2946cdc9eee896b80effed45c8d81a4d4926f4541222` |
| `lua.wasm` of the AD26 scenario | `246d6e00941c59f3982d0a4ae78dfe21913ed52cfcc6cc601c7f52ace6a23c28` |

## Imports

The runtime implements 27 Preview 1 calls. `--imports` lists all imports of each module. The table names them in two columns, those among the 27 and those outside. An import that the module never calls does no harm, because it is linked as a trap.

| Module | Among the 27 | Outside |
|---|---|---|
| Lua, `@antonz` | None | From `wasi_unstable` (19): `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_renumber`, `fd_seek`, `fd_write`, `path_open`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit` |
| Lua, `src-lua_shim` | 18: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_seek`, `fd_write`, `path_open`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit` | 1: `fd_renumber` |
| Lua, AD26 port `lua.wasm` | 18: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_seek`, `fd_write`, `path_open`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit` | 1: `fd_renumber` |
| QuickJS-ng | 21: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_open`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit` | 2: `path_filestat_set_times`, `poll_oneoff` |
| jq, `src-jq_src` | 18: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_seek`, `fd_write`, `path_filestat_get`, `path_open`, `path_readlink`, `proc_exit` | None |
| jq, Wasmer | None | From `wasi_unstable` (17): `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_seek`, `fd_write`, `path_filestat_get`, `path_open`, `proc_exit` |
| SQLite, `src-sqlite_nosystem` | 23: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_filestat_set_size`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_open`, `path_readlink`, `path_remove_directory`, `path_unlink_file`, `proc_exit` | 4: `fd_sync`, `path_filestat_set_times`, `path_symlink`, `poll_oneoff` |
| SQLite, `breeze833` | 23: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_filestat_set_size`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_open`, `path_readlink`, `path_remove_directory`, `path_unlink_file`, `proc_exit` | 4: `fd_sync`, `path_filestat_set_times`, `path_symlink`, `poll_oneoff` |
| SQLite, `@antonz` | None | From `wasi_unstable` (20): `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_seek`, `fd_sync`, `fd_write`, `path_filestat_get`, `path_open`, `path_unlink_file`, `poll_oneoff`, `proc_exit` |
| SQLite, `sqlite-wasm` | 7: `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_read`, `fd_seek`, `fd_write` | 1: `fd_sync`. From `env` (27): `__syscall_chmod`, `__syscall_faccessat`, `__syscall_fchmod`, `__syscall_fchown32`, `__syscall_fcntl64`, `__syscall_fstat64`, `__syscall_ftruncate64`, `__syscall_getcwd`, `__syscall_ioctl`, `__syscall_lstat64`, `__syscall_mkdirat`, `__syscall_newfstatat`, `__syscall_openat`, `__syscall_readlinkat`, `__syscall_rmdir`, `__syscall_stat64`, `__syscall_unlinkat`, `__syscall_utimensat`, `_emscripten_get_now_is_monotonic`, `_localtime_js`, `_mmap_js`, `_munmap_js`, `_tzset_js`, `emscripten_date_now`, `emscripten_get_now`, `emscripten_resize_heap`, `memory` (memory) |
| curl, WASIX port | 23: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_filestat_set_size`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_open`, `path_rename`, `path_unlink_file`, `proc_exit`, `sched_yield` | 5: `fd_renumber`, `path_filestat_set_times`, `poll_oneoff`, `sock_recv`, `sock_send`. From `env` (1): `memory` (memory). From `wasix_32v1` (24): `callback_signal`, `fd_dup`, `fd_pipe`, `futex_wait`, `futex_wake_all`, `futex_wake`, `proc_id`, `resolve`, `sock_accept_v2`, `sock_addr_local`, `sock_addr_peer`, `sock_bind`, `sock_connect`, `sock_listen`, `sock_open`, `sock_recv_from`, `sock_send_to`, `sock_set_opt_flag`, `sock_set_opt_size`, `sock_set_opt_time`, `thread_exit`, `thread_signal`, `tty_get`, `tty_set` |
| BusyBox, patched port | 24: `args_get`, `args_sizes_get`, `clock_time_get`, `environ_get`, `environ_sizes_get`, `fd_close`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_filestat_get`, `fd_prestat_dir_name`, `fd_prestat_get`, `fd_read`, `fd_readdir`, `fd_seek`, `fd_write`, `path_create_directory`, `path_filestat_get`, `path_link`, `path_open`, `path_readlink`, `path_remove_directory`, `path_rename`, `path_unlink_file`, `proc_exit` | 6: `fd_pread`, `path_filestat_set_times`, `path_symlink`, `poll_oneoff`, `sock_accept`, `sock_shutdown`. From `env` (15): `__host_builtin_lookup`, `__host_builtin_name`, `__host_builtin_run`, `__host_dup2`, `__host_dup`, `__host_interrupt`, `__host_pipe`, `__host_sock_bind`, `__host_sock_connect`, `__host_sock_listen`, `__host_sock_open`, `__host_sock_resolve`, `__host_trace`, `__host_winch`, `__host_winsize` |

Git has no module, because its build fails, so it has no imports to record.

## Results by tool

### Lua

- **Unmodified source.** `make lua` of the 5.4.8 makefile stops at `signal.h`, which wasi-libc offers only as an emulation. With the emulation and setjmp options of wasi-sdk it stops at `L_tmpnam` in `loslib.c`. wasi-libc has no `tmpnam`, `tmpfile` or `system`.
- **Unmodified published module.** `@antonz/lua-wasi` traps at `wasi_unstable::fd_prestat_get` before it reads the script. Its interface predates Preview 1. wasmtime 50 refuses it too.
- **Adapter, `src-lua_shim`.** The sources are unmodified, and [shim.c](../tools/fixtures/ad26/shim.c) supplies the three missing calls. The guest refuses the module: `exceptions proposal not enabled`. wasi-sdk's setjmp needs WebAssembly exception handling, which Wasmi 2.0.5 lacks. Under wasmtime the module runs, and `pcall` catches an error.
- **Port, the AD26 `lua.wasm`.** The [AD26 recipe](../tools/fixtures/ad26/build.sh) edits three source files and replaces Lua's throw with a trap. In QEMU it runs a project script that writes a file, reads it back and prints `from Lua 5.4 42`. A script that calls `pcall` on an error traps, and the status is 125.

### QuickJS-ng

The upstream module runs a script and, with `--std`, writes and reads a project file. `os.setTimeout` traps at `poll_oneoff`. `os.mkdir` returns `EPERM` (63), because a project has no subdirectories. Both work under wasmtime.

### jq

`./configure --host=wasm32-wasi --with-oniguruma=builtin` and `make` build the unmodified release source. The module reads a project file, extracts a value, evaluates a regular expression and returns status 5 for malformed input. The recipe of the AD26 scenario omits oniguruma, which this build shows is unnecessary. The Wasmer package of jq 1.6 uses `wasi_unstable` and traps at `fd_prestat_get`.

### SQLite

`shell.c` and `sqlite3.c` compile unmodified, but the link lacks `system`. The upstream option `SQLITE_NOHAVE_SYSTEM` removes that call. The result answers a query on `:memory:`. Under wasmtime it also creates a database file and reads it back in a second process. In the guest a database file meets three separate gaps:

1. Under WASI SQLite's default is the `unix-dotfile` lock, which creates a directory beside the database. The runtime refuses it with `EPERM`, and the shell reports `access permission denied`. The `breeze833` module fails in the same way.
2. With `-vfs unix-none` there is no lock. A new database then fails with extended code 1802, `SQLITE_IOERR_FSTAT`. SQLite creates the database, keeps it open and looks it up by path for the journal's mode. A project file that is still open for its first write has no directory entry until it is closed, so the lookup fails.
3. With the journal in memory as well, the write reaches `fd_sync`, which traps.

With `-vfs unix-none`, `journal_mode=memory` and `synchronous=off` the shell creates a database, and later processes read it and add a row. This has no lock and no protection against a crash during a commit, so it is a diagnosis and not a recommended setting. The [AD26 command adapter](AD17-WASI.md#offline-commands) remains the tested way to keep data.

The `:memory:` queries succeed but leave lines such as `wasirt: demo/:memory:: E_INVAL` on standard error, and `breeze833` also leaves one for its SQL text. The shell looks its arguments up as paths, and the runtime notes each name that the file service rejects. Data cases 2 to 4 of the survey show them. AD26.2 ([#597](https://github.com/AMisljenovic/templeos-rs/issues/597)) has to account for this when it checks a tool's standard error.

SQLite's own `sqlite-wasm` is a library for JavaScript. It imports its memory and Emscripten's functions and is not a WASI command.

### curl

- **Source, Preview 1.** `configure` stops with `cannot find connect function in libraries`. Preview 1 has no call that opens a connection.
- **Source, Preview 2.** `configure` succeeds with wasi-sdk's `wasm32-wasip2` library, and the compile stops in `hostip.c`, which includes `setjmp.h`. A finished build would be a component, which the runtime does not load.
- **WASIX port.** The guest refuses the module because it needs a shared memory. It also needs the `wasix_32v1` calls above. wasmtime does not load it either.

### Git

`make git` with every optional library switched off stops at `syslog.h` in `compat/posix.h`. Later obstacles were not measured. `enbop/git-wasip2` is a library around Gitoxide for Preview 2, not a build of Git.

### BusyBox

A configuration with only `cat`, `echo`, `grep` and `wc` stops at `netdb.h` in `include/libbb.h`, which every applet includes. The patched port uses the older form of WebAssembly exception handling. The guest refuses the module before any applet starts, and wasmtime 50 refuses it with `legacy_exceptions feature required`.

## What this means for the next steps

These are findings for their owners, not changes made here.

| Gap | Affects | Step |
|---|---|---|
| `fd_sync` | SQLite | AD26.2 ([#597](https://github.com/AMisljenovic/templeos-rs/issues/597)) |
| A created project file is invisible to a path lookup until it is closed | SQLite | AD26.2 |
| `poll_oneoff` for timers | QuickJS-ng | AD26.2 |
| Directories in a project | SQLite's default lock, `os.mkdir`, Git | AD26.4 ([#599](https://github.com/AMisljenovic/templeos-rs/issues/599)) |
| WebAssembly exception handling | Unedited Lua sources, the BusyBox port | Needs an interpreter with that proposal. No step owns it yet |
| Sockets | curl | AD26.5 ([#600](https://github.com/AMisljenovic/templeos-rs/issues/600)) |
| Missing headers and calls in wasi-libc | Git, BusyBox | AD26.4 and AD26.9 ([#604](https://github.com/AMisljenovic/templeos-rs/issues/604)) |

The `wasi_unstable` name affects only old published modules, for which newer builds exist or can be made.

## Availability and limits

- **Fresh image.** No tool is present. A developer image holds the runtime only.
- **Packages.** None of the seven was installed as a package. That is AD26.3 ([#598](https://github.com/AMisljenovic/templeos-rs/issues/598)). The survey writes the modules into a project of a disposable drive.
- The cases are small. They find the first failure and do not certify a tool. Large inputs, cancellation, concurrent use and speed were not measured here.
- The runs used QEMU with WHPX and the debug kernel. No hardware was tested.
