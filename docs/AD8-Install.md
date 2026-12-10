# AD8: projects, checkpoints and installed applications

Status: issue [#43](https://github.com/AMisljenovic/templeos-rs/issues/43) (`AD8-install`). Implemented and tested in QEMU boots by `py -I tools/scripts/test_ad8_install.py`: project directories, workspace checkpoints with restore, validated application manifests, installation and removal, an installed application that runs again after a reboot, and installs cut by a power loss on either side of the journal's commit point. Decision I64 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The services extend AD7's ([AD7-Services.md](AD7-Services.md)) and rest on AD8's journal ([AD8-Durability.md](AD8-Durability.md), I59). They supersede the behaviour contract of draft PR #121.

## Layout on drive C

| Path | Content |
|---|---|
| `C:/Modern/Files/` | The file service's directory (AD7). Its files are plain names |
| `C:/Modern/Files/<project>/` | A project: its files are `<project>/<name>` to the file service |
| `C:/Modern/History/<project>/<n>/` | Checkpoint `n` of a project, from 1, a copy of its files |
| `C:/Modern/Apps/<app>/App.ELF`, `App.TXT` | An installed application: its image and its manifest |

Every name in these paths follows AD7's rule (`klib::app::name`): 1 to 37 bytes of `A-Z a-z 0-9 _ . -`, no leading dot, no `.Z`. An application never names a path beyond `<project>/<name>` (`klib::app::path`), so nothing outside these directories is reachable, and only the kernel builds the `History` and `Apps` paths.

## Calls

The calls append to version 1 of the table (numbers 16 to 21) with one new error, `E_EXIST` -11. The SDK (`tools/sdk/tos.rs`) wraps each of them.

| No. | Call | Meaning |
|---|---|---|
| 12 | `file_open(name, len, mode, out)` | As in AD7, and `name` may also be `<project>/<name>`, up to 75 bytes. To write, the project must exist (`E_NOENT`), and the name must not be a directory (`E_EXIST`); opening to write now reads the disk for these checks, so without drive C it is `E_IO` |
| 16 | `project_create(name, len)` | Makes the project `name`. `E_EXIST` when a file or directory of that name is in the file service's directory |
| 17 | `checkpoint(project, len)` | Copies every file of the project into its next checkpoint and returns its number, one above the highest so far. Checkpoints are never changed or removed. `E_NOENT` without the project, `E_LIMIT` for a project of more than 32 files or with a file the service cannot read (over 64 KiB, compressed, or a name outside the name rule, which compatibility code can make); restore refuses such a checkpoint the same way |
| 18 | `restore(project, len, n)` | The project's files become those of checkpoint `n`: files the checkpoint lacks are deleted. `E_NOENT` without the project or the checkpoint |
| 19 | `app_install(project, len, index)` | Supervisor only (`E_RIGHTS`). Installs image `index` of `/Modern/Run.TXT` as the application the project's `App.TXT` describes. `E_NOENT` without the manifest, `E_INVAL` for a bad index or a manifest that does not match the image, `E_LIMIT` for an image over 1 MiB, `E_EXIST` when the installed version is not lower than the manifest's |
| 20 | `app_spawn(name, len, out, flags)` | Supervisor only. `process_spawn` of the installed application `name`, without arguments; same handles, flags and bounds. `E_NOENT` when it is not installed, `E_INVAL` when its stored manifest and image no longer match |
| 21 | `app_remove(name, len)` | Supervisor only. Removes the installed application, its directory and all. A running copy keeps running: the loader copied its image. `E_NOENT` when it is not installed |

Image `index` is the candidate's delivery route for now: the boot volume the host builds, as AD7's debug route uses (only a `dev-guest-events` build reads `Run.TXT`). A build inside the OS (AD17) or a remote build (AD14) will deliver the image into the project instead; the manifest and the install transaction stay.

## The manifest

`App.TXT`, version 1, is text of at most 256 bytes: exactly these five lines, in this order, each ending in a line feed (`klib::app::manifest`):

```
name=Hello
abi=1
version=2
size=38640
crc=1c2d3e4f
```

`name` follows the name rule and becomes the application's directory. `abi` is 1, the ABI note version the loader admits (I62). `version` is 1 to 4,294,967,295 in decimal without a leading zero. `size` and `crc` (the image's CRC-32, the GPT's, as 8 lowercase hex digits) bind the manifest to one exact image (`Manifest::check`), which must also pass `klib::elf::check_app`. Anything else, an unknown or repeated line, a carriage return, a missing line feed, is `E_INVAL`. Nothing of the candidate runs during validation. `app_spawn` checks the stored pair again, so an image changed on the disk by HolyC code of the compatibility profile is refused rather than run.

## Atomicity and recovery

Every call that writes drive C does so in one `disk` call of the file service, so its writes are one journal transaction (I59): after a crash, the next mount leaves the state before the call or after it, never a mix. Each call first reads what it needs and checks everything, then writes. Within the journal's guarantees:

* **Install and update.** The image and the manifest replace the installed pair in one transaction, so a launch finds the old version or the new one. An install must raise the version, so repeating it, also after a lost reply, changes nothing (`E_EXIST`).
* **Removal.** The files and the directory go in one transaction: after a crash the application is installed or absent.
* **Checkpoint.** All files of the new checkpoint appear together. A project is at most 32 files of at most 64 KiB each, 2 MiB, so one call never exceeds the journal's 16,131 blocks and is never committed in parts.
* **Restore.** The project's old files are deleted and the checkpoint's written in one transaction.
* **Failures.** A write that fails (a full drive, a device error) commits nothing and makes the drive read-only for the boot, as for AD7's files (`journal::abandon`); the next mount sees the state before the call.

Nothing more is claimed: a sequence of calls, such as writing a manifest and then installing, is several transactions; a crash between them leaves the first done.

## Scenario and evidence

`test_ad8_install.py` installs onto a blank 256 MiB image (`target/ad8inst/disk.img`) with a compatibility boot of a `KERNEL_NVME=qemu` kernel, then boots the modern profile six times on that disk, each boot with the supervisor `tools/fixtures/ad8/sup.rs` given its phase, the size and CRC of the application `tools/fixtures/ad8/hello.rs` (image 1, which writes a line and exits 5) and of `Junk.BIN` (image 2, no ELF image).

| Boot | Kernel | Supervisor checks | Oracle |
|---|---|---|---|
| `setup` | normal | `ad8.project`: create, `E_EXIST` twice (project, file), `E_INVAL` names, `E_NOENT` without the project, `E_EXIST` writing over the directory, a file written and read back. `ad8.checkpoint`: checkpoints 1 and 2, restore 1 brings back the old file and deletes the newer one, `E_NOENT` for a missing checkpoint or project. `ad8.manifest`: `E_NOENT` without a manifest, `E_INVAL` for a wrong size, a wrong CRC, ABI 2, version 0, an extra line, a bad name, a manifest that names the non-ELF image exactly, and indexes 0 and 9. `ad8.install`: install, `E_EXIST` on repeating it, `app_spawn` runs it (its line, status 5), `E_NOENT` for an unknown application | test events pass; equal counts at start and end with nothing left |
| `reboot` | normal | `ad8.survive`: the project's file and a top-level file are as saved, the installed version 1 refuses a repeat and runs again, restore 2 gives the checkpoint's two files (and drops the manifest written after it), and the next checkpoint is 3. The project's manifest is raised to version 2 | same |
| `update` | `KERNEL_JOURNAL_FAULT=commit` | Installs version 2 as the boot's first write; the machine stops after the commit header's flush | `journal: fault commit stops the machine`; the host reads a committed journal header |
| `committed` | normal | `ad8.recover`: the mount replays the install; version 2 is installed (`E_EXIST`) and runs. The manifest is raised to version 3 | the journal replayed blocks; test passes |
| `update` | `KERNEL_JOURNAL_FAULT=data` | Installs version 3; the machine stops after the journal data's flush, before the commit point | `journal: fault data stops the machine`; the host reads a clear header |
| `discarded` | normal | `ad8.recover`: version 2 still runs and version 3 installs (so 3 was not), then `ad8.remove`: remove, `E_NOENT` on spawning or removing again, `E_INVAL` for a bad name, the project untouched | test events pass; equal counts |
| host | | `check_install.py` reads the disk | journal header clear; `Modern/Files` holds the project's last files, `Modern/History/Hello/1` to `3` the checkpoints, `Modern/Apps/Hello` is gone |

AD6's S3 (`test_ad6_memory.py`) calls 16 to 21 from a process that is not the supervisor with arguments on unmapped memory: `E_INVAL` for the three overlong names, `E_RIGHTS` for the three supervisor calls, and `E_NOSYS` for 28 (AD9 assigns 22 to 24, AD11 25 to 27). `cargo test -p klib --lib app` tests the path and manifest rules, every cut of a manifest included.

The runs of the gate are listed in the pull request.

## Limitations

* Install candidates come from the boot volume's `Run.TXT` in a development build; a release build has no supervisor yet (I54).
* One manifest format, no dependencies, no per-application data directory, no signature: the CRC detects change, not tampering by a writer that can also rewrite the manifest. HolyC code of the compatibility profile can write every directory here.
* Projects hold files only, at most 32 for checkpoints, each at most 64 KiB. Subdirectories made by compatibility code are neither copied nor removed, and `app_remove` leaves any it finds in an application's directory.
* Checkpoints are kept until the drive is full; there is no pruning and no deletion of a project.
* All applications share one file directory and its projects; there is no per-application authority yet.
* Atomicity is per call (above). Drive C exists only in a `KERNEL_NVME=qemu` build on QEMU's NVMe model (decision 16).
