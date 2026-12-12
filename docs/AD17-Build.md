# AD17 route 4, step T7: the local `build` command

Status: implemented on 2026-12-11 (issue #324, step T7 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #61, decision I108). A project is built in the guest from its sources with the SDK volume's compiler and linker, and the result installs through AD8's path unchanged. `py -I tools/scripts/test_ad17_wasi.py` runs it (the rows `ad17.sdkpath` to `ad17.buildcancel`). `py -I tools/scripts/test_ad17_local.py` is AD17's acceptance without a network device (T8, #325, "Acceptance" below).

## The command

`tools/apps/build.rs` is an ordinary guest application, installed as `build`. It needs the runtime of [AD17-WASI.md](AD17-WASI.md) installed as `wasi`.

```text
build <app> <release>          from the project's directory, /<project>
```

The crate root is the project's `main.rs`; its modules are files of the same project (`mod tos;` is the project's `tos.rs`, a copy of the SDK's). The application name and version follow AD8's manifest rule (`klib::app::manifest`); a name or version it refuses, or a current directory that is not a project, ends the command with exit 2 before anything is removed.

The command removes `App.ELF`, `App.TXT`, `Build.MAN`, `Build.SIG` and `Link.TMP` from the project first: a remote build's manifest and signature would describe another image, and a failed build leaves none of these files. It then launches `wasi` with `LAUNCH_CONFINE` from `/<project>` and without `LAUNCH_NET`, so the compiler and the linker reach only this project, the SDK volume and the runtime's memory, whoever started `build`. The runtime runs the two modules as T1's `compile.sh` does: `rustc.wasm` with the D15 flags, `-C opt-level=1`, `--error-format=short` and `--crate-type staticlib` writes `/tmp/App.a` in memory, then `wild.wasm` links it into `/<project>/Link.TMP`. After the link the command checks the image with AD8's own rules (the manifest's size and CRC-32 and `klib::elf::check_app`, which the install repeats), renames it to `App.ELF` in one transaction and then writes `App.TXT`: `name=`, `abi=1`, `version=`, `size=` and `crc=`, without a `memory=` line. A build ended during the link, even by a hard cancel that runs none of the command's code (the terminal's Ctrl+C, the agent's deadline), therefore never leaves a partial `App.ELF`, and `App.TXT` exists only beside a whole one; a partial `Link.TMP` it may leave is removed by the next build.

## What the user sees

Every line of the command's own starts `build ` on standard output and in the debug log. The first is the build location, as `rbuild` shows `Remote`:

```text
build Build location: Local - rustc.wasm and wild.wasm of the SDK drive L, project app, app Fixed 1
```

The runtime's output is relayed between that line and the last one as it arrives, line by line. rustc's short form puts every diagnostic on one line, and the command cuts the project's guest directory `/<project>/` from the start of a line, so a compile error reads

```text
main.rs:9:5: error[E0425]: cannot find function `missing` in this scope: not found in this scope
```

which is the `path:line:column: text` form the editor's Ctrl+G opens ([AD12-Editor.md](AD12-Editor.md), resolved against the project when the output is saved there, as `build Fixed 1 > build.txt` does) and which the agent's `diagnostics` tool reads as a record ([AD15-Agent.md](AD15-Agent.md)). The runtime's notes (`wasirt: rustc: exit 1 after 21 s`) are relayed too. At most 12 KiB of this output is relayed; what is past it, and any line the reader did not take, is counted in `build <n> more bytes of the compiler's output not shown`. A relayed line that starts with `build ` or `rbuild ` is shown indented by one space, so a multi-line `compile_error!` message cannot pass for one of the command's own lines, or set the agent panel's build location with a forged `rbuild Build location:` line. `wasirt/tests/relay.rs` tests this relay (`tools/apps/relay.rs`) on the host. The last line is one of:

| Line | Exit |
|---|---|
| `built: <project>/App.ELF <size> bytes; ready to review installation` | 0 |
| `failed: <module>: exit <n> after <s> s (runtime status <n>)`, from the runtime's last note | 1 |
| `failed timeout: the build passed 120 seconds` | 1 |
| `failed clock: the clock could not be read` | 1 |
| `failed check: the linked Link.TMP fails AD8's image checks`, `failed: the linker left no Link.TMP`, `failed: App.ELF could not be written`, `failed: App.TXT could not be written`, `failed: the runtime `wasi` could not be launched (<error>)` | 1 |
| `cancelled: nothing was built` | 3 |

A line `cancel` on standard input, or 120 seconds from the runtime's launch (AD15's bound for a build), ends the runtime with `process_cancel`. This bound is what stops a module that never ends: Wasmi runs without fuel. A clock that cannot be read, at the launch or later, ends the runtime the same way at once, reported as a clock failure; an ended runtime's output is then relayed until its streams close. Any failure, timeout or cancel removes `App.ELF` again.

## Installation

Installation stays the supervisor's (AD16): `app_install(project, 0)` reads the project's `App.ELF` and `App.TXT` with AD8's checks. A local build has no signature, so there is no `rbuild check` for it. The image came from a process confined to the project, but any process that may write the project could have written the same two files; what the user confirms is the project's content, which the ELF checks and the process boundary contain, as for every installed application. The `Build location: Local` line and the agent's record (`location local`) say which kind of build made the image.

## The agent

When the SDK volume is present (the agent can open `Manifest.TXT` with `OPEN_SDK` at its start), the agent's `build <app> <release>` launches `build` confined read-write to the workspace without `LAUNCH_NET`, and the record's location is `local`. Without the volume it uses `RBuild` and the build profile of `Agent.CFG` as before. A user `cancel` reaches `build` as a `cancel` line, as it reaches the adapter. Remote builds stay available: `rbuild` is unchanged and still labelled `Remote`.

## Tests

`test_ad17_wasi.py` installs `build` as image 2 beside the runtime and, after T6's rows, runs:

| Row | Scenario | Oracle |
|---|---|---|
| `ad17.sdkpath` | `file_open` with `OPEN_SDK` of `tos.rs`, `../tos.rs`, `sysroot/../tos.rs` and `*.rs`, and `OPEN_SDK|OPEN_WRITE` of `tos.rs` | The first opens; the others are `E_INVAL` |
| `ad17.builderr` | The project `app` with `tos.rs` and a `main.rs` that calls a missing function at line 9, column 5; `build Fixed 1` launched confined to `app` | Exit 1; the location line first, then `main.rs:9:5: error[E0425]: cannot find function `missing` in this scope: not found in this scope` (rustc's short form adds the label), `build failed: rustc: exit 1 ...`; neither `App.ELF` nor `App.TXT` in the project |
| `ad17.build` | The fixed `main.rs`; `build Fixed 1`, then `app_install(app, 0)` and a launch of `Fixed` | `build built: app/App.ELF ...`; the install returns 0; `Fixed` writes `built in the guest` and exits 7 |
| `ad17.buildcancel` | `build Fixed 1`, and `cancel` on its input 3 seconds later | Exit 3 within 15 seconds, `build cancelled: nothing was built` last, no `App.ELF` or `App.TXT` |

The kernel's counts at the end must still equal those at the start.

`test_ad15_ui.py` runs the agent's local route in a boot of its own between its two phase 11 boots, on the same drive C with the SDK image attached as namespace 2: the supervisor installs `wasi` and `build` and makes the workspace `Local`; the scripted model writes `main.rs` and asks for `build App 1` twice. The first build is cancelled from the panel (Ctrl+C), the agent's `cancel` line ends it as `cancelled`, and after `continue` the second succeeds. The oracle wants `location local` in both tool lines, the panel's Build line `Local - rustc.wasm and wild.wasm of the SDK drive L, project Local, app App 1`, `build built: Local/App.ELF`, no remote location or adapter line, and equal kernel counts. The screen dump of the panel after the build is kept as a screenshot.

## Acceptance

`test_ad17_local.py` (T8) boots the modern profile twice with `-nic none`, so the VM has no network device at all and no build host can take part, with drive C and the SDK image as two NVMe namespaces. Its supervisor (`tools/fixtures/ad17/local_sup.rs`) installs `wasi` with a 1 GiB grant, `build`, the shell, the terminal and the editor, and writes the project `app` with `tos.rs` and a `main.rs` that builds. The keys are typed into the desktop through the QEMU monitor:

| Step | What the user does | Oracle |
|---|---|---|
| No network | — | `tcp_connect` and `dns_resolve` fail (`ad17.nonet`); no network device in the log. The proof is QEMU's `-nic none`, which the test sets and refuses to combine with another network option in `TOS_QEMU_ARGS_BASE`: the kernel is built without `KERNEL_NET`, so the two calls would fail with a network device too |
| Edit | The launcher starts the terminal; `cd app`; `Edit main.rs:9` opens the editor at line 9; the user types `missing();` there, saves and leaves | The editor's `open`, `saved` and `bye` |
| Error | `build Fixed 1` | The location line, `main.rs:9:5: error[E0425]: cannot find function `missing` in this scope...` and `build failed: rustc: exit 1` in the terminal |
| Fix | `Edit main.rs:9:5` opens the diagnostic's location; the user deletes the line and saves | The editor's `open ... line 9 col 5` and `saved` |
| Build, install | `build Fixed 1`; the supervisor installs the project once `App.TXT` appears, as after a confirmation | `build built: app/App.ELF ...` in the terminal; the install returns 0 |
| Launch | The launcher starts `Fixed` | `built in the guest`, exit 7 |
| Cancel | `build Fixed 1`, Ctrl+C four seconds later, while rustc runs: the shell ends `build` with `process_cancel`, which runs none of its code, and the kernel ends the runtime with it | The runtime and then `build` cancelled, rustc never reports an end, no `App.ELF` or `App.TXT` in the project (`ad17.cancel`) |
| Floating point | The supervisor writes `tools/fixtures/ad17/float.rs` as the project's `main.rs`, runs `build Float 1`, installs `Float` and launches it: `%` on `f64` and `f32`, `u128 as f64`, `f64 as i128`, `floor`, `ceil`, `trunc`, `mul_add`, and floats passed to and returned from functions | `Float` writes `float ok` and exits 0 (`ad17.float`); a wrong result sets its bit in the status |
| Cancel during the link | The supervisor installs `tools/fixtures/ad17/spew.rs` as `wasi`, which writes a stand-in image to its last argument, the linker's output `Link.TMP`, and never ends; it runs `build Fixed 1` and ends it with `process_cancel` once `Link.TMP` exists | `build` cancelled (status -200), no `App.ELF` or `App.TXT`, only the stale `Link.TMP` (`ad17.link`), which the next build removes (`ad17.grant`) |
| Memory grant | The supervisor installs `wasi` with a 64 MiB grant and runs `build Fixed 1` | The runtime's mapping of `rustc.wasm` is refused, `build failed: /sdk/rustc.wasm: E_LIMIT (runtime status 125)`, no `App.ELF` or `Link.TMP` (`ad17.grant`) |
| Timeout, relay | The supervisor installs `spew.rs` as `wasi` again: after `Link.TMP`, 400 lines, then one line that never ends, written without end | Exit 1 after 120 to 129 seconds with `build failed timeout: the build passed 120 seconds` last, the first lines relayed, the 400th not, the count of bytes not shown, at most 12 KiB plus 512 bytes of output, no `App.ELF` or `Link.TMP` (`ad17.timeout`) |
| Reboot, launch | The second boot on the same drive C: the launcher starts `Fixed` | `built in the guest`, exit 7 |

The kernel's counts at the end of the first boot, when every process has ended, equal those at its start. The terminal's screen dumps after the failed and the successful build are kept in `docs/screenshots/` (`ad17-build`). The link takes about a second, too short to aim a key at, so the user's cancel lands in rustc; the stand-in runtime of `ad17.link` holds the link open instead. A failed rename of `Link.TMP` cannot be caused in QEMU; that path is not run. A clock that cannot be read cannot be caused in QEMU; that path is not run.

## Limits

- One crate root, `main.rs`, in one flat project; the remote build has the same shape. Dependencies beyond the SDK's `core` and `alloc` are not available.
- The 120-second bound is counted on the one-second clock; a build stopped there leaves nothing, but rustc's work is lost.
- The agent chooses the local build from the SDK volume alone: with the volume attached but `build` or `wasi` not installed, its build is `unavailable` and it does not fall back to the remote service.
