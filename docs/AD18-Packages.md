# AD18: application packages, revisions and the previous version

The [host SDK and image builder](Distribution.md) also produce binary-only packages with this format. They omit the optional build record and source members.

Status: issue [#63](https://github.com/AMisljenovic/templeos-rs/issues/63) (AD18), decisions D27 and I116 in section 10 of [RustPort-Plan.md](RustPort-Plan.md). Implemented and run in QEMU by `py -I tools/scripts/test_ad18_packages.py`: the build record, the install check, revisions, the previous version (call 51 `app_previous`), and the export as one `.XFILE` package (D27), made in the guest by call 52 `app_export`, installed from one file, and rebuilt from its sources in a blank VM to the same bytes. GUI34 adds an optional icon, and installing a package by opening it in the file manager is GUI32's.

The services extend AD8's ([AD8-Install.md](AD8-Install.md)): the same directories, the same manifest and the same one-call transactions (I59).

## The build record

A local build (`build <app> <release>`, [AD17-Build.md](AD17-Build.md)) leaves `Build.REC` in the project beside `App.ELF` and `App.TXT`. It writes `App.TXT` and `Build.REC` in one `files_write`, so a project never holds one without the other. The format is `klib::pkg`, at most 8 KiB, exactly these lines in this order:

```text
build 1
app Tally 2
target x86_64-unknown-none
abi 1
flags wasi --map /tally=. --map /sdk=L: /sdk/rustc.wasm --edition 2024 ... -o /tally/Link.TMP
rustc <sha256> <size>
wild <sha256> <size>
dep sysroot/lib/rustlib/x86_64-unknown-none/lib/liballoc.rlib <sha256> <size>
...
src greet.txt <size> <crc32>
src main.rs <size> <crc32>
src note.rs <size> <crc32>
src tos.rs <size> <crc32>
image <size> <crc32>
```

| Line | Records |
|---|---|
| `app` | The application and version, as in the manifest |
| `target`, `abi` | The target of D15 and the ABI note version the loader admits (I62) |
| `flags` | The runtime's whole command line, the compiler's and the linker's flags included. The image holds source paths (`/tally/tos.rs` in panic locations, [AD17-SDK.md](AD17-SDK.md) "Host and guest builds"), so the project's name is part of what the build depends on |
| `rustc`, `wild` | The toolchain's identity: the SHA-256 and size of `rustc.wasm` and `wild.wasm`, copied from the SDK drive's `Manifest.TXT` |
| `dep` | The dependencies: every file of the SDK's sysroot (`core`, `alloc` and `compiler_builtins`, as `.rlib` and `.rmeta`) with its SHA-256 and size, in path order |
| `src` | The sources: every file of the project the compiler read, from rustc's dep-info (`--emit dep-info`, written to `Deps.TMP` and removed), so modules, `#[path]` files and `include_bytes!` or `include_str!` data are all bound; each with its size and CRC-32 as it was when the build started, in name order. A source must follow AD8's name rule and may not be a file a build or an install writes (`App.ELF`, `App.TXT`, `Build.REC`, `Build.MAN`, `Build.SIG`, `Link.TMP`, `Deps.TMP`, `*.XFILE`) |
| `image` | The install contents: the image's size and CRC-32, which the manifest repeats |

`build` reads every file of the project before it starts the compiler, and records the ones the dep-info names with those sizes and CRC-32s. A file edited while the build runs leaves a record that names the old content, and the install then refuses the image. A file that cannot be read at the start (over 4 MiB, which only a disk written outside the file service can hold, or a read error) is left out of that snapshot, and fails the build only if the compiler read it. A dep-info that names no file of the project fails the build with `` failed record: rustc's dep-info lists no file of the project (no `/<project>/<name>:` line) ``. Other files of the project (notes, a saved build log) are not part of the build, so `build X 1 > build.txt` does not stale its own record. A build that cannot read the SDK's manifest or the project's files fails before the compiler starts, and `build` checks its record with the install's parser before it reports `built`.

The install checks the `app`, `src` and `image` lines against the manifest, the project and the image. `target`, `abi`, `flags`, `rustc`, `wild` and `dep` are statements of the build, checked for their form only: the image's ABI note is checked by `elf::check_app` as before, and the rest is what a rebuild needs to repeat the build.

## Install, update and removal

`app_install(project, 0)` with a `Build.REC` in the project checks the record, after AD8's manifest and image checks and the version rule:

* it must parse (`klib::pkg::record`, strict: an unknown, repeated, misordered or missing line, a bad digest, a carriage return or more than 8 KiB is `E_INVAL`);
* its `app` line must name the manifest's application and version, and its `image` line the image's size and CRC-32;
* every `src` line must name a file of the project with that size and CRC-32. A source edited or removed after the build is `E_INVAL`; a file the build did not read is ignored.

Then the install makes a checkpoint of the project (AD8's `checkpoint`), the revision. The checkpoint holds the sources, `Build.REC`, `App.TXT` and `App.ELF` as they were installed. The source record `Source.TXT` gains a fourth line, `revision <n>`, and `Build.REC` is kept beside the installed image. A project a checkpoint cannot copy (over 32 files or 6 MiB, or with a file the service cannot read) is `E_LIMIT`. Nothing is written before every check has passed, the room for both the checkpoint and the installed files included, so a refused install makes no checkpoint. A regular file in the place of the application's directory or of `C:/Modern/Apps` is `E_EXIST` (#827). The product session stages both copies in a single journal transaction and returns `E_LIMIT` if they cannot fit. It checks the absolute approval deadline after flushing the payload and before publishing the commit header. On expiry it discards the staged blocks and reloads drive C's allocation state. Other callers commit the checkpoint separately before installation. A crash between the two, or a device error in the second, leaves the checkpoint and the old version installed; the next install takes the next number, so that revision is skipped. `test_ad18_packages.py` cuts an install there.

An install without `Build.REC` (an image of `/Modern/Run.TXT`, or a project's `App.ELF` from the remote build of AD14, whose record is its signed `Build.MAN`) is installed as before. Its source record has no revision.

An update is an install of a higher version. In the same transaction as the new files, the installed version's files are renamed to the previous version's names, which replaces the previous version kept before:

| Installed | Previous |
|---|---|
| `App.ELF` | `Prev.ELF` |
| `App.TXT` | `Prev.TXT` |
| `Source.TXT` | `Prev.SRC` |
| `Build.REC` | `Prev.REC` |

`app_remove` removes the application's directory with both versions, as in AD8.

## Return to the previous version

| No. | Call | Meaning |
|---|---|---|
| 51 | `app_previous(name, len)` | Supervisor only (`E_RIGHTS`). The installed version and the previous one swap places in one transaction, so a second call returns to the newer one; returns the version now installed. `E_NOENT` without a previous version or application, `E_INVAL` for a bad name or a previous version whose manifest no longer matches its image or names another application, `E_EXIST` when a name the swap writes is a directory or `Swap.TMP` exists (which compatibility code can make) |

Before the swap, the previous version's manifest is checked against its image and, when it has one, its build record's `app` and `image` lines too, so a launch would not refuse it. `Prev.SRC` is the kernel's own source record and is swapped as it is.

After a return, the installed version is the lower one, so an install of the newer version is admitted again. It keeps the version it replaces as the previous one. The SDK's `tos.rs` has no wrapper for call 51 yet; the next restage of the SDK adds it (the supervisor fixture calls `tos::sc(51, ...)`).

## The package

D27 makes the export one file with the extension `.XFILE` (`klib::xfile`, at most 4 MiB, a file of the file service):

```text
XFILE 1
member App.TXT <size>          then exactly <size> bytes: the manifest
member App.ELF <size>          the image, the static PIE ELF of D15
member Icon.RAW 5120           optional 16 and 32 pixel RGBA rasters
member Build.REC <size>        the build record, for an application installed with one
member src/<name> <size>       the record's sources, in ascending name order
sha256 <64 hex digits>         over every byte before this line
```

The [manifest](AD8-Install.md#the-manifest) selects `Icon.RAW`. Installation ignores a missing or wrong-length raster and never substitutes a staging file for a missing member. The package framing and digest remain mandatory. The journal moves the installed icon to `Prev.RAW` with its version. Rollback swaps the pair, and export reads the installed copy independently of the source checkpoint.

A package without `Build.REC` holds no sources. The kernel checks the record against the explicit `src/` members before assembling the revision. A dedicated icon cannot satisfy a missing source. If the build reads `Icon.RAW`, both exporters write it once as `src/Icon.RAW`. A manifest selecting that file also uses it for artwork when its length is valid. The 32-file checkpoint permits 29 sources, or 28 with a separate icon. An icon member and a source named `Icon.RAW` cannot coexist. The host checker bounds the package at 4 MiB and stops before copying a 33rd member.

The checkpoint and install budgets each include a replacement run one block longer than the deepest existing directory on the respective history and application paths. This conservative bound allows for a full directory even when deleted entries are present. The same disk call reserves the larger of the checkpoint and installation budgets and holds the reservation through checkpoint publication. If the two paths share their deepest existing ancestor, the ordinary install budget includes one further block because the checkpoint may grow that directory first. For example, creating `History` can lengthen `Modern` before `Apps` is created. Guarded installs reserve both budgets together. Before moving the active version the kernel reserves the installed payload, bitmap and directory updates. Rollback reserves up to two directory blocks per file pair before the first rename. A short journal returns `E_LIMIT` with the old application and revision history intact. For either operation a cut before the durable header keeps the old version. After publication, recovery replays the selected version including its icon.

| No. | Call | Meaning |
|---|---|---|
| 52 | `app_export(name, len, to, tlen)` | Supervisor only (`E_RIGHTS`). Writes the installed application `name` as a package to the file service path `to` in one transaction, and returns its length. It checks the manifest and the image as a launch does. For an application with a build record, it takes the sources from the revision the source record names and checks them against the record. `E_NOENT` when the application is not installed or the revision is gone, `E_INVAL` when its files no longer match, `E_LIMIT` for a package over 4 MiB, and `file_open`'s errors for `to`. In the fixed session the same transaction checks that the destination is absent and returns `E_EXIST` if present. |
| 19 | `app_install(path, len, INSTALL_PACKAGE)` | `INSTALL_PACKAGE` is `1 << 62`. The first argument is the path `<project>/<file>` of a package. Its digest and format are checked, and its manifest, image, record and sources take the place of the project's in every check above. The revision checkpoint holds the package's members, and the source record names `image package` |

So an application travels as one file and installs from it, with the same checks, revision and previous version as a build in the guest. The package carries the sources and the record, so building its sources in the project the record's `flags` name, with the SDK its digests name, gives the same `App.ELF` and `Build.REC`.

`py -I tools/scripts/app_export.py export <disk.img> <app> <out.XFILE>` writes the package from a disk image on the host. It reads drive C with the independent RedSea reader of `redsea_extract.py`, applies the same checks, and gives the bytes `app_export` gives for the same disk. `app_export.py check <file.XFILE>` checks a package's digest and format and lists its members.

## Module packages

AD26.3 ([#598](https://github.com/AMisljenovic/templeos-rs/issues/598), I136) packages a WASI module as an application. The manifest's `abi` line names the kind of image:

| `abi` | Package member | Image | Started as |
|---|---|---|---|
| `1` | `App.ELF` | The native static PIE of D15, checked by `elf::check_app` | Itself |
| `wasi <n>` | `App.WASM` | A core WebAssembly module, version 1. The install checks its 8-byte header, size and CRC-32. Wasmi validates the rest at each start | The installed application `wasi`, version `n` or later; `n` is at least 2 |

```text
XFILE 1
member App.TXT <size>          name=lua, abi=wasi 2, version, size, crc, memory=256
member App.WASM <size>         the module
sha256 <64 hex digits>
```

The invariant is that a module never reaches the native loader and a native image never reaches the runtime. The member's name must agree with the manifest, and the image with both. `E_INVAL` refuses a module under `abi=1`, an ELF under `abi=wasi`, a module in a member named `App.ELF`, a component, a module package with a build record, a module named `wasi`, a module with an `opens=` line, `abi=wasi 1`, and a loose project install (`app_install` with index 0) of a module. A kernel from before AD26.3 refuses the new `abi` line. Native packages keep their bytes and checks.

Everything after the check is shared with native applications: the version rule, the one previous version, `app_previous`, `app_remove`, `app_export` and the journal transactions. The installed module takes the image's place, the file `App.ELF` of the application's directory, so an update may also change an application's kind. A tool's data lies in the project it runs in, which none of these calls touches.

`app_launch` and `app_spawn` of a module start the installed runtime under the module's name, with the module's arguments, current directory, confinement and memory grant. The start block's fourth handle is a read handle on the module, opened by the same call that checked it. A replacement while the runtime reads it is `E_IO`, never a mix. Without a runtime of the needed version the launch is `E_INVAL`, and the kernel logs `module refused: <name> needs wasi <n> or later installed`. Installing the module does not need the runtime.

From a shell in a project, `lua test.lua` then behaves as `wasi run lua.wasm test.lua` does ([AD17-WASI.md](AD17-WASI.md#project-programs-ad26)), and the module need not lie in the project. The host makes a package from a module with the exported kit:

```text
python -I build.py lua.wasm lua.XFILE --version 1 --memory 256 --runtime 2
```

The grant bounds the whole process: the interpreter, its copy of the module and the linear memory. The default of 16 MiB is too small for the tools measured here, which use 256.

A fresh developer image contains the runtime only. No image contains a module package: the supervisor installs one from a file, as any other package.

`py -I tools/scripts/test_ad26_packages.py` runs this on a blank disk, with `-nic none` and no compiler volume:

| Boot | Checks |
|---|---|
| `first` | `ad26.runtime`: `tool` 1 installs before the runtime and its launch is `E_INVAL`, also with runtime 1; runtime 2 then installs as a native package and update. `ad26.launch`: `tool` runs and appends to a project file. `ad26.refuse`: the four mismatched images, `abi=wasi 1` and a module with `opens=` are `E_INVAL`, version 1 again is `E_EXIST`, a module that needs runtime 3 installs and does not start, and `tool` 1 still runs. `ad26.upgrade`: version 2 runs, confined to the project. `ad26.previous`: version 1 runs again. `ad26.export`: the export equals the installed package byte for byte. `ad26.tools`: Lua, QuickJS, jq and SQLite run from their packages |
| `again` | `ad26.restart`: after a restart version 1 still runs, version 2 returns, and SQLite reads the row the first boot wrote. `ad26.remove`: after removal the launch and `app_previous` are `E_NOENT`, and the project's files are intact |

Recorded result: on 2026-12-22 under QEMU with WHPX (`-cpu host`), all 9 rows passed in both boots, with equal kernel counts at the start and end of each.

### On an installed Eve

`py -I tools/scripts/test_ad26_eve.py` ([#839](https://github.com/AMisljenovic/templeos-rs/issues/839)) runs the packages on a disk that Eve's own installer wrote. It builds a developer medium whose session also provisions `tool` 1, `lua`, `js`, `jq` and `sql`, installs it from the live session onto a blank 512 MiB image, and boots that image alone with `-nic none`. Commands are typed into Term in the project `Demo`. After each boot the host reads drive C, compares the project with its state after `tools` and opens the SQLite file.

| Boot | Checks |
|---|---|
| `tools` | First boot installs all packages. Lua and QuickJS run scripts, Lua pipes JSON into jq, and jq ends with status 5 on invalid JSON. SQLite commits a row, a second transaction is cancelled with Ctrl+C, and a fresh process reads only the committed row. `tool` prints version 1 |
| `control` | On a copy of the disk, a session built with the image builder's flags finds the hook's trigger file, leaves it in place, and `tool` 1 still runs |
| `upgrade` | `tool` 2 installs and runs. `previous tool` in the agent panel makes version 1 active |
| `rollback` | After the restart `tool` prints version 1, and the project's files and the SQLite row are intact |
| `remove` | `tool` is refused with status 127, provisioning does not install it again, and the project's files and the row are intact |

No shipped command updates or removes a package yet ([#572](https://github.com/AMisljenovic/templeos-rs/issues/572)). The session of the test medium is therefore built with `--cfg session_modules`: the file `Hook/do` makes its next boot install `tool` 2 or remove `tool`. The scenario requires that the control, the image builder's session and the live session do not contain the hook. A module has no source revision, so the panel reports `version 1 active; source restore failed: no valid revision` after a successful return.

Recorded result: on 2026-12-22 under QEMU with WHPX (`-cpu host`), the installation and all five boots passed.

## Scenario and evidence

`test_ad18_packages.py` installs onto a blank 512 MiB image (`target/ad18pkg/disk.img`) with compatibility boots and copies it to `blank.img`. It then boots the modern profile with `-nic none` and the SDK image as NVMe namespace 2. The supervisor is `tools/fixtures/ad18/sup.rs`, the application is `Tally` from the project `tally`, built in the guest with `build`.

| Boot | Checks |
|---|---|
| `first` | `ad18.record`: `build Tally 1` writes a record with the expected head, toolchain, dependency, source and image lines. `ad18.install`: the install returns 0, the source record ends `revision 1`, and `Tally` runs; its own call 51 is `E_RIGHTS`. `ad18.remove`: removal, then `app_previous` and a launch are `E_NOENT`, and version 1 installs again as revision 2. `ad18.reject`: version 2 (a second module `note.rs`, which includes the text file `greet.txt`) is built; the install is `E_INVAL` with `main.rs` edited after the build, with `greet.txt` edited, and with the record's version, an extra line and its image CRC changed; the next checkpoint is then 3, so no refused install made one. `ad18.update`: with a file `notes.txt` the compiler never read added, version 2 installs as revision 4 and runs. `ad18.previous`: `app_previous` returns 1, version 1 runs with revision 2, a second call returns 2 and version 2 runs; `E_NOENT` for `build` (never updated) and an unknown application, `E_INVAL` for `a/b`, `E_EXIST` for installing version 2 again. `ad18.export`: `app_export` writes `tally/Tally.XFILE` with the record and `src/greet.txt`; installing it is `E_EXIST` (version 2 is installed), a copy with one byte changed is `E_INVAL`, a package path outside a project is `E_INVAL`, and exporting an unknown application is `E_NOENT`. Version 3 is then built and left in the project |
| host | `app_export.py export` of the same disk gives `tally/Tally.XFILE` byte for byte: the manifest, the image, the record and `src/greet.txt`, `src/main.rs`, `src/note.rs`, `src/tos.rs` |
| `cut` | A `KERNEL_JOURNAL_FAULT=commit` kernel: `app_previous` stops after the commit header's flush; the host reads a committed journal header |
| `check 1` | The replay returned to version 1, which runs (`ad18.recover`) |
| `cut` | A `KERNEL_JOURNAL_FAULT=data` kernel: `app_previous` stops before the commit point; the host reads a clear header |
| `check 1` | Version 1 still runs (`ad18.recover`) |
| `cut` | A `KERNEL_JOURNAL_FAULT=commit` kernel: the install of version 3 stops after its first commit, the revision checkpoint |
| `installed` | Version 1 still runs; the install of version 3 then succeeds as revision 6, the cut install's checkpoint 5 being kept (`ad18.cutinstall`) |
| `import` | On `blank.img`, a supervisor built with the package and its sources writes them into the project `tally` in one `files_write`, installs `tally/Tally.XFILE` with `INSTALL_PACKAGE` (version 2 runs, and the source record ends `image package`, `revision 1`) and builds `Tally 2` from the sources (`ad18.import`); the host reads the project's `App.ELF` and `Build.REC` and requires the package's bytes |

Every normal boot also needs the kernel's counts equal at its start and end, every process ended, and no halt, panic or fault dump. `cargo test -p klib --lib -- pkg xfile` tests the record's and the package's formats, every cut of both, every changed byte of a package, the bounds and the install check.

## Limitations

* A module package needs a project's top directory as its current directory. Opened from the launcher or from Files, which give none, or run in a subfolder of a project, it ends with status 125. A module's manifest therefore names no file endings.
* The kernel checks only a module's header. A damaged or unsupported module installs and its launch ends with status 125.
* Images since AD26.3 ship runtime version 2, the first that runs packages. A system installed before keeps version 1, since nothing updates it by itself, and refuses to start modules until the package `wasi.XFILE` of version 2 is installed. No shipped supervisor command installs it yet: only the first boot of the session calls `INSTALL_PACKAGE`, for applications that are absent. The same holds for module packages, which only a test supervisor installs today.
* Sources are bound by size and CRC-32, as AD8 binds the image. A stronger digest would add no protection inside the guest: the record lies in the same project as the sources, so any process that can change a source can rewrite the record to match. The check detects a change after the build, not a forger. Transport is covered by the package's SHA-256 (D27). `build` is a plain guest application with no digest crate, which is why its record uses the CRC-32 that AD8's manifest already uses. The toolchain and dependencies are bound by the SDK manifest's SHA-256 values, copied.
* One previous version is kept. Older versions live on as checkpoints of the project, from which they can be rebuilt; there is no call that installs from a checkpoint.
* A package reaches another VM as a file; this system has no transfer of its own besides the file service, so the scenario's supervisor writes it there. GUI34 includes the installed artwork in that file.
* A package carries the sources and the record of one revision, not the project's history; the checkpoints stay on drive C.
* A package adds member headers and a digest line to the image, so an application whose image lies within a few hundred bytes of the 4 MiB install bound installs but does not export (`E_LIMIT`).
* The project of a package's path receives the revision checkpoint of the package's members, whatever it held before; the supervisor chooses that path.
* A package exported into a project is one of its files: every later checkpoint copies it, and it counts against the 32 files and 6 MiB a checkpoint holds. Export to a project of its own, or remove the package once it has left the VM. Checkpoints do not skip it, because a restore replaces all of the project's files and would delete it.
* Outside the fixed product session, the checkpoint and installation use separate transactions.
* Projects and checkpoints keep AD8's bounds and its lack of pruning.
