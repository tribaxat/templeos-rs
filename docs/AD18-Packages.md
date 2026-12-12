# AD18: application packages, revisions and the previous version

Status: part 1 of issue [#63](https://github.com/AMisljenovic/templeos-rs/issues/63) (AD18), decision I116 in section 10 of [RustPort-Plan.md](RustPort-Plan.md). Implemented and run in QEMU by `py -I tools/scripts/test_ad18_packages.py`. Part 1 delivers the build record, the install check, revisions, the previous version with call 51 `app_previous`, and an export read from the disk on the host. Part 2 is still to come. It adds D27's export: one `.XFILE` package file made in the guest (manifest, image, digest, and the icon once GUI34 exists) that also installs as one file. AD18 is not done until part 2 is merged.

The services extend AD8's ([AD8-Install.md](AD8-Install.md)): the same directories, the same manifest and the same one-call transactions (I59).

## The build record

A local build (`build <app> <version>`, [AD17-Build.md](AD17-Build.md)) leaves `Build.REC` in the project beside `App.ELF` and `App.TXT`. It writes `App.TXT` and `Build.REC` in one `files_write`, so a project never holds one without the other. The format is `klib::pkg`, at most 8 KiB, exactly these lines in this order:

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

`build` reads every file of the project before it starts the compiler, and records the ones the dep-info names with those sizes and CRC-32s. A file edited while the build runs leaves a record that names the old content, and the install then refuses the image. A file the compiler read that was not readable at the start fails the build. Other files of the project (notes, a saved build log) are not part of the build, so `build X 1 > build.txt` does not stale its own record. A build that cannot read the SDK's manifest or the project's files fails before the compiler starts, and `build` checks its record with the install's parser before it reports `built`.

The install checks the `app`, `src` and `image` lines against the manifest, the project and the image. `target`, `abi`, `flags`, `rustc`, `wild` and `dep` are statements of the build, checked for their form only: the image's ABI note is checked by `elf::check_app` as before, and the rest is what a rebuild needs to repeat the build.

## Install, update and removal

`app_install(project, 0)` with a `Build.REC` in the project checks the record, after AD8's manifest and image checks and the version rule:

* it must parse (`klib::pkg::record`, strict: an unknown, repeated, misordered or missing line, a bad digest, a carriage return or more than 8 KiB is `E_INVAL`);
* its `app` line must name the manifest's application and version, and its `image` line the image's size and CRC-32;
* every `src` line must name a file of the project with that size and CRC-32. A source edited or removed after the build is `E_INVAL`; a file the build did not read is ignored.

Then the install makes a checkpoint of the project (AD8's `checkpoint`), the revision. The checkpoint holds the sources, `Build.REC`, `App.TXT` and `App.ELF` as they were installed. The source record `Source.TXT` gains a fourth line, `revision <n>`, and `Build.REC` is kept beside the installed image. A project a checkpoint cannot copy (over 32 files or 6 MiB, or with a file the service cannot read) is `E_LIMIT`. Nothing is written before every check has passed, the room for both the checkpoint and the installed files included, so a refused install makes no checkpoint. The checkpoint is a transaction of its own before the install's. A crash between the two, or a device error in the second, leaves the checkpoint and the old version installed; the next install takes the next number, so that revision is skipped. `test_ad18_packages.py` cuts an install there.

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

## Export

`py -I tools/scripts/app_export.py <disk.img> <app> <out.tar>` reads drive C of a disk image on the host with the independent RedSea reader of `redsea_extract.py`. It follows the installed application's source record to its revision and checks every source of the record against the checkpoint by size and CRC-32. It also checks that the checkpoint's `Build.REC` and `App.ELF` equal the installed ones, and that the image matches the record. It then writes one tar file with the same bytes for the same disk:

| Member | Content |
|---|---|
| `Build.REC`, `Source.TXT`, `App.TXT`, `App.ELF` | The installed application |
| `src/<name>` | The sources of the revision |
| `history/<n>/<file>` | Every checkpoint of the project |

Building `src/` as the project the record's `flags` name, with the SDK its digests name, gives the same `App.ELF` and the same `Build.REC`. The scenario below proves this in a blank VM. Part 2 replaces the tar with D27's `.XFILE` made in the guest.

## Scenario and evidence

`test_ad18_packages.py` installs onto a blank 512 MiB image (`target/ad18pkg/disk.img`) with compatibility boots and copies it to `blank.img`. It then boots the modern profile with `-nic none` and the SDK image as NVMe namespace 2. The supervisor is `tools/fixtures/ad18/sup.rs`, the application is `Tally` from the project `tally`, built in the guest with `build`.

| Boot | Checks |
|---|---|
| `first` | `ad18.record`: `build Tally 1` writes a record with the expected head, toolchain, dependency, source and image lines. `ad18.install`: the install returns 0, the source record ends `revision 1`, and `Tally` runs; its own call 51 is `E_RIGHTS`. `ad18.remove`: removal, then `app_previous` and a launch are `E_NOENT`, and version 1 installs again as revision 2. `ad18.reject`: version 2 (a second module `note.rs`, which includes the text file `greet.txt`) is built; the install is `E_INVAL` with `main.rs` edited after the build, with `greet.txt` edited, and with the record's version, an extra line and its image CRC changed; the next checkpoint is then 3, so no refused install made one. `ad18.update`: with a file `notes.txt` the compiler never read added, version 2 installs as revision 4 and runs. `ad18.previous`: `app_previous` returns 1, version 1 runs with revision 2, a second call returns 2 and version 2 runs; `E_NOENT` for `build` (never updated) and an unknown application, `E_INVAL` for `a/b`, `E_EXIST` for installing version 2 again. Version 3 is then built and left in the project |
| host | `app_export.py` exports `Tally` 2: the record, the installed files, `src/greet.txt`, `src/main.rs`, `src/note.rs`, `src/tos.rs` and checkpoints 1 to 4, with `Source.TXT` naming revision 4 |
| `cut` | A `KERNEL_JOURNAL_FAULT=commit` kernel: `app_previous` stops after the commit header's flush; the host reads a committed journal header |
| `check 1` | The replay returned to version 1, which runs (`ad18.recover`) |
| `cut` | A `KERNEL_JOURNAL_FAULT=data` kernel: `app_previous` stops before the commit point; the host reads a clear header |
| `check 1` | Version 1 still runs (`ad18.recover`) |
| `cut` | A `KERNEL_JOURNAL_FAULT=commit` kernel: the install of version 3 stops after its first commit, the revision checkpoint |
| `installed` | Version 1 still runs; the install of version 3 then succeeds as revision 6, the cut install's checkpoint 5 being kept (`ad18.cutinstall`) |
| `import` | On `blank.img`, a supervisor built with the export's sources writes them into the project `tally` in one `files_write`, builds `Tally 2`, installs and runs it (`ad18.import`); the host reads the installed `App.ELF` and `Build.REC` and requires the export's bytes |

Every normal boot also needs the kernel's counts equal at its start and end, every process ended, and no halt, panic or fault dump. `cargo test -p klib --lib pkg` tests the record's format, every cut of a record, the bounds and the install check.

## Limitations

* Sources are bound by size and CRC-32, as AD8 binds the image. A stronger digest would add no protection inside the guest: the record lies in the same project as the sources, so any process that can change a source can rewrite the record to match. The check detects a change after the build, not a forger. Transport is covered by the package's SHA-256 (D27). `build` is a plain guest application with no digest crate, which is why its record uses the CRC-32 that AD8's manifest already uses. The toolchain and dependencies are bound by the SDK manifest's SHA-256 values, copied.
* One previous version is kept. Older versions live on as checkpoints of the project, from which they can be rebuilt; there is no call that installs from a checkpoint.
* The export is a host tool on a disk image, and the rebuild from it needs the scenario's supervisor to write the sources. D27's `.XFILE`, made and installed in the guest, is part 2.
* The checkpoint of an install and the install are two transactions (above).
* Projects and checkpoints keep AD8's bounds and its lack of pruning.
