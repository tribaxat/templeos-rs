# AD8: projects, checkpoints and installed applications

Status: issue [#43](https://github.com/AMisljenovic/templeos-rs/issues/43) (`AD8-install`). Implemented and tested in QEMU boots by `py -I tools/scripts/test_ad8_install.py`: project directories, workspace checkpoints with restore, validated application manifests, installation and removal, an installed application that runs again after a reboot, and installs cut by a power loss on either side of the journal's commit point. Decision I64 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The services extend AD7's ([AD7-Services.md](AD7-Services.md)) and rest on AD8's journal ([AD8-Durability.md](AD8-Durability.md), I59). They supersede the behaviour contract of draft PR #121.

## Layout on drive C

| Path | Content |
|---|---|
| `C:/Modern/Files/` | The file service's directory (AD7). Its files are plain names |
| `C:/Modern/Files/<project>/` | A project: its descendants use relative paths starting with `<project>/` |
| `C:/Modern/History/<project>/<n>/` | Checkpoint `n` of a project, from 1, a copy of its files |
| `C:/Modern/Apps/<app>/App.ELF`, `App.TXT`, `Source.TXT` | An installed application: its image, its manifest and, since AD25 (#445, I113), its source record: the lines `source 1`, `project <name>`, the project `app_install` read the manifest from, and `image project` for the project's own `App.ELF` or `image boot <index>` for an image of `Run.TXT`, written in the same transaction and read by `app_source` (call 49). Since AD18 (I116) `image package` names an install from an `.XFILE`, a fourth line `revision <n>` names the checkpoint an install with a build record made, `Build.REC` lies beside it, and `Prev.ELF`, `Prev.TXT`, `Prev.SRC` and `Prev.REC` keep the previous version ([AD18-Packages.md](AD18-Packages.md)) |

Project and application names follow `klib::app::name`. Files and nested directories follow the [AD7 path rules](AD7-Services.md). Only the kernel builds the `History` and `Apps` paths. Checkpoints cover direct files only, including when a project has nested directories.

## Calls

The calls append to version 1 of the table (numbers 16 to 21) with one new error, `E_EXIST` -11. The SDK (`tools/sdk/tos.rs`) wraps each of them.

| No. | Call | Meaning |
|---|---|---|
| 12 | `file_open(name, len, mode, out)` | Use [AD7 paths](AD7-Services.md) of up to eight components and 75 bytes. Opening for write and closing the handle both require the immediate parent of a nested file to exist (`E_NOENT`) and reject a directory at the target (`E_EXIST`). Without drive C the open fails with `E_IO`. |
| 16 | `project_create(name, len)` | Makes one project or nested directory. `E_NOENT` for a missing parent, `E_EXIST` for an existing entry. Confined callers still get `E_RIGHTS` |
| 17 | `checkpoint(project, len)` | Copies every direct file of the project into its next checkpoint and returns its number, one above the highest so far. Checkpoints are never changed or removed. `E_NOENT` without the project, `E_LIMIT` for a project of more than 32 files or 6 MiB, or with a file the service cannot read (over 4 MiB, compressed, or a name outside the name rule, a leading dot included, which compatibility code can make); restore refuses such a checkpoint the same way |
| 18 | `restore(project, len, n)` | The project's direct files become those of checkpoint `n`: files the checkpoint lacks are deleted. `E_NOENT` without the project or the checkpoint. `E_EXIST` when a file of the checkpoint names a directory of the project. Files outside the name rule (a leading dot) and subdirectories are neither deleted nor restored |
| 19 | `app_install(project, len, index)` | Supervisor only (`E_RIGHTS`). Installs image `index` of `/Modern/Run.TXT`, or with `index` 0 the project's own `App.ELF` (`E_NOENT` without it), as the application the project's `App.TXT` describes. `E_NOENT` without the manifest, `E_INVAL` for a bad index or a manifest that does not match the image, `E_LIMIT` for an image over 4 MiB (`FILE_MAX`, X1) or a manifest over 256 bytes, `E_EXIST` when the installed version is not lower than the manifest's, when `App.ELF` or `App.TXT` of the application is a directory, or when a project or package install finds a regular file in the place of the application's directory or of `C:/Modern/Apps` (#827). These refusals write nothing: no revision, no checkpoint. When the product session provisions a system image, a regular file at `C:/Modern/Apps` is `E_IO` instead, since the session takes `E_EXIST` as installed, and one at `C:/Modern/Apps/<name>` is `E_NOENT` |
| 20 | `app_spawn(name, len, out, flags)` | Supervisor only. `process_spawn` of the installed application `name`, without arguments; same handles, flags and bounds. `E_NOENT` when it is not installed, `E_INVAL` when its stored manifest and image no longer match or the manifest names another application, `E_LIMIT` for a stored manifest over 256 bytes or image over 4 MiB. The image is checked and loaded from its file a 256 KiB window at a time, read from the file's run, straight into the process's frames, never whole in the kernel heap (X1) |
| 21 | `app_remove(name, len)` | Supervisor only. Removes the installed application, its directory and all. A running copy keeps running: the loader copied its image. `E_NOENT` when it is not installed, `E_LIMIT` when its directory holds a directory or a file outside the name rule (which compatibility code can make), since removing it would orphan them |

An image reaches the install from the boot volume the host builds (`index` 1 and up, as AD7's debug route uses; only a `dev-guest-events` build reads `Run.TXT`, and the fixed session supervisor of a release build has no further image, I106), or from the project itself (`index` 0), where AD14's remote-build adapter leaves a verified build ([AD14-Remote-Build.md](AD14-Remote-Build.md)) and a build inside the OS (AD17) will. The manifest check and the install transaction are the same for both.

## The manifest

`App.TXT`, version 1, is text of at most 256 bytes: exactly these five lines, in this order, each ending in a line feed (`klib::app::manifest`):

```
name=Hello
abi=1
version=2
size=38640
crc=1c2d3e4f
```

`name` follows the name rule and becomes the application's directory. `abi` is 1, the ABI note version the loader admits (I62), or `wasi <n>` for a WebAssembly module ([module packages](AD18-Packages.md#module-packages), I136). `version` is 1 to 4,294,967,295 in decimal without a leading zero. `size` and `crc` (the image's CRC-32, the GPT's, as 8 lowercase hex digits) bind the manifest to one exact image (`Manifest::check`). A native image must also pass `klib::elf::check_app`; for a module the check is its 8-byte WebAssembly header instead. Anything else, an unknown or repeated line, a carriage return, a missing line feed, is `E_INVAL`. Nothing of the candidate runs during validation. `app_spawn` checks the stored pair again, so an image changed on the disk by HolyC code of the compatibility profile is refused rather than run.

Version 2 (X2, #321, I90) may add one sixth line, last, `memory=<MiB>`: the memory grant of the application's processes, a decimal `u32` of at least 16 without a leading zero. A manifest without it is version 1 and grants the default 16 MiB; both versions are admitted. `app_spawn` and `app_launch` give the launched process the grant of the installed manifest, so only what the supervisor installed can raise a bound ([AD6-Process-Contract.md](AD6-Process-Contract.md), "Bounds"); a grant the frame pool cannot supply at the launch is `E_LIMIT`. AD18 keeps the manifest's format: its build record is the separate file `Build.REC` ([AD18-Packages.md](AD18-Packages.md)). `test_ad8_install.py` installs a version 2 with `memory=64` and checks that its process runs with 16,384 frames as its bound, and that `memory=15` is refused.

Any version may add a line, after `memory` when that is present: `opens=<ending>[,<ending>...]` (GUI32, #383), the file endings the application opens. It names 1 to 8 distinct endings, each 1 to 8 bytes of `a-z 0-9`, separated by commas without spaces. A manifest without it opens no file type. [AD12-Shell.md](AD12-Shell.md#file-types-gui32) describes how `app_open` chooses among the installed applications that name an ending.

An optional final line `icon=Icon.RAW` requests [shell artwork](AD12-Shell.md#application-icons-gui34) (GUI34, #385). The fixed filename selects the project's own file or the [package member](AD18-Packages.md). Its 5,120 bytes are two consecutive 16×16 and 32×32 straight RGBA rasters, top row first, with no headers or padding. A missing file, wrong length or unsupported hint leaves the app launchable with the default appearance. The 256-byte manifest limit, image checks and memory grant still apply.

## Atomicity and recovery

Every call that writes drive C does so in one `disk` call of the file service, so its writes are one journal transaction (I59): after a crash, the next mount leaves the state before the call or after it, never a mix. Each call first reads what it needs and checks everything, then writes. Within the journal's guarantees:

* **Install and update.** The image and the manifest replace the installed pair in one transaction, so a launch finds the old version or the new one. An install must raise the version, so repeating it, also after a lost reply, changes nothing (`E_EXIST`).
* **Removal.** The files and the directory go in one transaction: after a crash the application is installed or absent.
* **Checkpoint.** All files of a revision appear together. A standalone checkpoint copies up to 32 files of at most 4 MiB each and 6 MiB together. In addition to the payload and 24 directory blocks, it budgets a replacement run one block longer than the deepest existing ancestor of the new revision under `C:/Modern/History`. The journal reservation includes the allocation bitmap and lasts through publication. If the transaction exceeds journal capacity, the call returns `E_LIMIT` before writing a revision.
* **Restore.** The project's old files are deleted and the checkpoint's written in one transaction.
* **Full drive.** The longest free run on drive C must fit the files and the directory allowance. The 24 blocks cover new directories, checkpoint directory expansion and parent updates. Installs and checkpoints also allow for relocation of the existing directory receiving new entries, including a full `C:/Modern/Apps` when adding an application. Ordinary source installs check both transactions before writing the checkpoint. Guarded installs reserve both copies together. Insufficient journal capacity returns `E_LIMIT`. Insufficient contiguous space returns `E_IO` before staging. Neither refusal makes the drive read-only. Blocks that replacements or deletions would free do not count.
* **Failures.** A device error after staging discards unpublished writes and makes the drive read-only for the boot. On remount, recovery replays a published transaction before allowing further writes.

Nothing more is claimed: a sequence of calls, such as writing a manifest and then installing, is several transactions; a crash between them leaves the first done.

## Scenario and evidence

`test_ad8_install.py` installs onto a blank 256 MiB image (`target/ad8inst/disk.img`) with a compatibility boot of a `KERNEL_NVME=qemu` kernel, seeds it in a second compatibility boot (below), then boots the modern profile ten times on that disk and twice on a changed copy of it, each boot with the supervisor `tools/fixtures/ad8/sup.rs` given its phase, the size and CRC of the application `tools/fixtures/ad8/hello.rs` (image 1, which writes a line and exits 5) and of `Junk.BIN` (image 2, no ELF image); image 3, `Large.BIN`, is 4 MiB and one byte.

| Boot | Kernel | Supervisor checks | Oracle |
|---|---|---|---|
| `seed` | compatibility | HolyC code puts on drive C what the file service cannot write: the projects `Large` (a file of 4 MiB and one byte), `Packed` (`A.TXT.Z`, compressed) and `Odd` (`.x`), and the applications `Alias` (Hello's image and a manifest named `Hello`), `Tamp` (Hello's image with its last byte changed, under a manifest of the original) `Sub` (a manifest and a subdirectory) and `Dot` (a file `.x`); and directories where a file would go: `Clash/A.TXT` in the project `Clash`, whose checkpoint 1 holds a file `A.TXT`, and `Apps/Clash/App.ELF` plus files beyond the depth and byte limits in `Deep` and `Long`. Five projects with a build of Hello and its `Build.REC` (`Plain`, `Fresh`, `Ready`, `Guard`, `Held`), a regular file `Apps/Plain`, and empty directories `Apps/Ready` and `Apps/Held` | `seed=33` |
| `refused` | normal | `ad8.refused` (#827): installing `Plain` with its build record is `E_EXIST`, twice, and checkpoint 1 does not exist. Run again on a copy of the disk whose directory entry `Modern/Apps` has lost its directory attribute | test passes; every byte of the disk image is unchanged |
| `recorded` | normal | `ad8.recorded`: `Fresh` and `Ready` install, a repeat is `E_EXIST`, and each project has checkpoint 1 and no checkpoint 2 | test passes |
| `session` | normal, without `Run.TXT` | The fixture is the fixed session supervisor and installs `Plain` with the approved record: `ad8.refused` | as `refused` |
| `flat` | as `session`, on the changed copy | Provisioning image 2 is `E_IO`, then `ad8.refused` | as `refused` |
| `control` | as `session` | `ad8.recorded` for `Guard` and `Held` with the approved record | test passes |
| `setup` | normal | `ad8.project`: hide entries outside the path limits, reject a nested package source before lookup, create, `E_EXIST` twice (project, file), `E_INVAL` names, `E_NOENT` without a parent, a nested rename and rejection of one that would put a child beyond the path limit, `E_EXIST` writing over the directory, a file written and read back, and a name opened to write, then made a project with a file in it: the close is `E_EXIST` and the project's file survives. `ad8.checkpoint`: checkpoints 1 and 2, restore 1 brings back the old file and deletes the newer one, `E_NOENT` for a missing checkpoint or project, `E_LIMIT` for `Large`, `Packed` and `Odd`, `E_EXIST` restoring `Clash`; two files of 4 MiB, over the 6 MiB a checkpoint copies, are `E_LIMIT`; 32 files of 64 KiB are copied and restored, and a 33rd file is `E_LIMIT`. `ad8.manifest`: `E_NOENT` without a manifest, `E_INVAL` for a wrong size, a wrong CRC, ABI 2, version 0, an extra line, a bad name, a manifest that names the non-ELF image exactly, and index 9; `E_NOENT` for index 0, the project's own `App.ELF`, which it lacks; `E_LIMIT` for image 3 and for a 257-byte manifest. `ad8.install`: install, `E_EXIST` on repeating it, `app_spawn` runs it (its line, status 5), `E_NOENT` for an unknown application, `E_INVAL` spawning `Alias` and `Tamp`, `E_LIMIT` removing `Sub` and `Dot`, `E_EXIST` installing `Clash` over its directory `App.ELF` | test events pass; equal counts at start and end with nothing left |
| `reboot` | normal | `ad8.survive`: the direct and top-level files are as saved and the nested file retains its newer contents through both restores, the installed version 1 refuses a repeat and runs again, restore 2 gives the checkpoint's two files (and drops the manifest written after it), and the next checkpoint is 3. The project's manifest is raised to version 2 | same |
| `update` | `KERNEL_JOURNAL_FAULT=commit` | Installs version 2 as the boot's first write; the machine stops after the commit header's flush | `journal: fault commit stops the machine`; the host reads a committed journal header |
| `committed` | normal | `ad8.recover`: the mount replays the install; version 2 is installed (`E_EXIST`) and runs. The manifest is raised to version 3 | the journal replayed blocks; test passes |
| `update` | `KERNEL_JOURNAL_FAULT=data` | Installs version 3; the machine stops after the journal data's flush, before the commit point | `journal: fault data stops the machine`; the host reads a clear header |
| `discarded` | normal | `ad8.recover`: version 2 still runs and version 3 installs (so 3 was not), then `ad8.remove`: remove, `E_NOENT` on spawning or removing again, `E_INVAL` for a bad name, the project untouched | test events pass; equal counts |
| host | | `check_install.py` reads the disk | journal header clear; `Modern/Files` holds the project's last files, `Modern/History/Hello/1` to `3` the checkpoints, `Modern/Apps/Hello` is gone; `Modern/Apps/Plain` is the seeded file and `Modern/History/Plain` does not exist |

AD6's S3 (`test_ad6_memory.py`) calls 16 to 21 from a process that is not the supervisor with arguments on unmapped memory: `E_INVAL` for the three overlong names, `E_RIGHTS` for the three supervisor calls, and `E_NOSYS` for the unassigned 40 (AD9 assigns 22 to 24, AD11 25 to 27, AD12 28 to 31). `cargo test -p klib --lib app` tests the path and manifest rules, every cut of a manifest included.

Only install has a cut test. Checkpoint, restore and removal rest on the same one-call transaction but are not cut, and the full-drive refusal of the workspace calls is not reached by a test (AD7's S14 covers `handle_close`'s).

The runs of the gate are listed in the pull request.

## Limitations

* Install candidates come from the boot volume's `Run.TXT` or the project in a development build. A release build starts the fixed session supervisor of GUI24 (I106), which installs nothing: its only images are its own, so installs there wait for a supervisor that takes them from a project.
* One manifest format, no per-application data directory, no signature (AD18's build record records the dependencies): the CRC detects change, not tampering by a writer that can also rewrite the manifest. HolyC code of the compatibility profile can write every directory here.
* A checkpoint captures up to 32 direct files and 6 MiB total, each file at most 4 MiB. Restore leaves nested directories untouched. `app_remove` refuses an installed application directory with subdirectories.
* `disk` and the manifest check run on the 64 KiB load stack, a heap allocation with no guard page or canary: an overflow would corrupt the heap unseen. The deepest call measured on it reached 14,800 bytes, on the failed-commit path in a debug build (AD7-Services.md, #235); the depth does not grow with file sizes.
* Checkpoints are permanent. A project with checkpoints cannot be removed or renamed.
* Applications share the root unless a launcher limits them to a project under [AD16](AD16-Policy.md).
* Atomicity is per call (above). Drive C exists only in a `KERNEL_NVME=qemu` build on QEMU's NVMe model (decision 16).
