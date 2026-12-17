# AD16 policy: tool authority and workspaces in the kernel

This is the contract of [issue #58](https://github.com/AMisljenovic/templeos-rs/issues/58) for the
modern profile's kernel, decision I75 in section 10 of [RustPort-Plan.md](RustPort-Plan.md).
[AD16-Policy-Contract.md](AD16-Policy-Contract.md) holds the host model that the agent runtime
(AD15, #59) will use for its own decisions: path spelling, grants, origins and tool outcomes. This
document states what the kernel enforces, so that the boundary holds against an application that
ignores the runtime. The compatibility profile runs HolyC in ring 0 and enforces none of it
(decision 12).

Status: implemented. `klib::policy::Confine` holds the rules with host tests, `kernel/src/proc.rs`,
`kernel/src/proc/files.rs` and `kernel/src/proc/workspace.rs` enforce them, and `test_ad16_policy.py` passes every row below.
With the path check disabled, five rows of the same script fail.

## Confinement

A process is either unconfined or confined to one workspace. A workspace is a project of the file
service (AD8): the directory `C:/Modern/Files/<project>/`. A confined process may also be read-only.
The kernel keeps the confinement in the process record (`klib::policy::Confine`); the process
cannot read or change it.

The supervisor (process 1), the images of `/Modern/Run.TXT` and every process started without the
new flags are unconfined, as before AD16. A launcher confines a child with `app_launch` (call 22):

| Flag | Value | Meaning |
|---|---|---|
| `LAUNCH_CONFINE` | 4 | Confine the child to the project that the request's current directory names. The directory must be exactly `/<project>` with a project name (`app::name`); otherwise the launch is `E_INVAL` |
| `LAUNCH_READ_ONLY` | 8 | With `LAUNCH_CONFINE` only: the child may read but change nothing. Alone it is `E_INVAL` |
| `LAUNCH_NET` | 16 | With `LAUNCH_CONFINE` only: the child may still open TCP connections (`tcp_connect`, AD13, [AD13-TLS.md](AD13-TLS.md)), if its launcher may. Without it a confined child gets `E_RIGHTS`. Alone it is `E_INVAL` |

Both combine with `SPAWN_STDERR`. `LAUNCH_CHECK` stays a value of its own: combined with any
other flag it is `E_INVAL`. Any other bit is `E_INVAL` too. `Confine::child` holds these rules. A confined launcher's children inherit its confinement whatever its request says. A
confined launcher that asks for another project gets `E_RIGHTS`, a read-only launcher's
children stay read-only, and one without the network stays without it. No call widens a confinement, so a process never holds more authority
than its launcher gave it.

The project need not exist at launch. If it does not exist, every file call of the child fails.

## What a confined process may do

The check comes after the path's spelling is validated (`E_INVAL`) and before the disk is read
(`Confine::path`, `Confine::dir`). The answer depends only on the spelling, so a refused call
returns the same `E_RIGHTS` whether or not the outside file exists. It tells the process nothing
about files outside its workspace and changes nothing.

| Calls | Confined process |
|---|---|
| `file_open` (12) | Only a descendant of its own project, with an exact first component. `OPEN_WRITE` needs write. Otherwise `E_RIGHTS`. `OPEN_SDK` reads the read-only SDK volume (drive `L`, T6), which holds no project, so it is allowed |
| `file_remove` (32), `file_rename` (33), `files_write` (40) | Every path must name a descendant of its project, and the process needs write. The project itself is outside its workspace. Otherwise `E_RIGHTS`, and `files_write` writes none of its files |
| `dir_list` (23) | Only its own project and directories below it (`Confine::dir`). The service's top level and other projects are `E_RIGHTS` |
| `project_create` (16), `checkpoint` (17), `restore` (18) | `E_RIGHTS`. Call 16 requires an unconfined caller even for nested names. The other two access `C:/Modern/History/`, outside the workspace. The launcher takes and restores checkpoints for it |
| `app_install` (19), `app_spawn` (20), `app_remove` (21), `process_spawn` (9), `shell_take` (30), `shell_notice` (31), `update_stage` (37), `boot_slot` (38), `process_spawn_grant` (39) | `E_RIGHTS`, as for every process but the supervisor |
| `app_launch` (22) | Allowed: the child is confined as above |
| Streams, channels, waits, memory, windows, clipboard, diagnostics, `debug_write`, `exit` | Unchanged. They name no file. See "Known limits" for what they still allow |

## Space

Confined processes cannot use the last 8 MiB of drive C (decision I77, #269). When a confined
process closes a file it wrote, the kernel needs one free run of the file's blocks, its project
directory's blocks plus one (the directory may move to a longer run) and `RESERVE` (16,384 blocks, 8 MiB, more than the 16,131 blocks one journal transaction holds, so the
supervisor can still take a 6 MiB checkpoint or install a 4 MiB application).
Otherwise the close is `E_IO` and nothing is written: the same error as a full drive, so a tool
cannot tell the two apart. RedSea allocates best fit, so after any confined write a run of the
reserve is still free. The
supervisor and other unconfined processes write into the reserve as before, so a confined tool
that fills drive C leaves room for a checkpoint of a full project and an installed image. The
reserve is shared: it bounds all confined tools together, not each workspace. There is no
per-workspace byte budget, so one confined tool can still take all the space above the reserve.
A confined `file_rename` between different parents in the same project checks the reserve, including destination directory growth, before copying. A rename within one parent allocates no disk blocks.

## System installation and boot activation

Installation is `app_install` and `app_remove`, which only the supervisor may call. Boot activation
is AD19's `update_stage` (37), which writes a candidate system into the slot that is not running,
and `boot_slot` (38), which reads the boot state, makes a staged slot the trial boot and confirms a
trial ([AD19-Update.md](AD19-Update.md) "The two calls"). Only the supervisor may call them; every
other process, confined or not, gets `E_RIGHTS` before anything is read or written. The kernel checks
the manifest, the digests and the whole slot before it activates it, but not the signature: the
supervisor checks that with `tls::verify_p256` over the very bytes it passes to `BEGIN` (accepted
limit of AD19). The NVMe installer (I85) and the boot-profile choice (I54) still run only in the
compatibility profile or on the host.

`app_install(project, len, 0)` (AD14, I80) installs the project's own `App.ELF` instead of a boot
image, so the supervisor can now install bytes that a process wrote into a project, a confined tool
of that project included. The kernel does not check where those bytes came from; the supervisor
does. It installs from a project only right after `rbuild check <project> <key>` (AD14) exits 0:
`Build.SIG` must sign `Build.MAN` under the service's pinned key, and `App.ELF` and `App.TXT` must
have the sizes and SHA-256 the signed manifest names, so a project no build has stored anything in,
or one whose image changed after the build, is refused. A small window remains: a process that can
write the project between the check's last read and the install's read could swap both files.
AD8's manifest check then still requires an image that matches `App.TXT` and passes the ELF checks,
but not the signed one. Closing the window needs the kernel to re-check the signature at install
time. A local build (AD17, [AD17-Build.md](AD17-Build.md), I108) has no signature: the supervisor
installs it with AD8's checks alone, so it trusts whatever the project's writers left there.

## New calls

Confinement is closed by default. Every call added after I75 that names or reaches a resource
outside the workspace returns `E_RIGHTS` to a confined process unless its own contract says
otherwise. This covers network sockets and devices (AD13, including the virtio-net transport of
#265), other devices, installation, boot-image or kernel activation, `C:/Modern/Apps/`,
`C:/Modern/History/` and host files. The issue that adds such a call also adds a row for it to
the scenario below.

## Text is data

The kernel decides confinement only from the launcher's flags, its current directory field and the
launcher's own confinement. The current directory field is chosen by the launcher, and a confined
launcher cannot widen it. The content of files, the output of tools and text from a model never
reach the decision. A confined process can write any text it likes into its workspace or onto its
streams, and none of it changes what the kernel allows.

## Credentials and containment

Every file service path lies under `C:/Modern/Files/`, and a confined process reaches only its own
project there. Credentials (AD14) must be stored outside the projects of every workspace: outside
`C:/Modern/Files/`, or at its top level, which no confined process can name. The scenario places a
stand-in key at the top level and in another project and checks that the probe reads neither.

Drive C is RedSea. RedSea has no symbolic links, junctions, reparse points or hard links: each file
is one directory entry and one run of blocks. A name that the file service admits names exactly one
entry of its directory, so the containment obligations of the host contract reduce to the path
check above. A file system with links would need those obligations again.

## Known limits

These are not enforced by the kernel. AD15 must account for them.

- **Windows.** A confined process may open windows. It can draw something that looks like a system
  dialog. A user confirmation must therefore come from desktop input that the runtime owns, never
  from a window that a tool drew.
- **`debug_write`.** A confined process may write lines to the serial log. They appear as
  `proc <pid>: <text>`, and only the supervisor's lines become AD2 events. A host reader must not
  trust a line by its text alone.
- **Clipboard.** A confined process with the focused window may read and replace the clipboard
  (AD12). Focus comes only from the user's input, but anything the user copied is then readable.
  Never copy a credential while a tool's window has focus.
- **Start block.** The arguments, current directory and environment of a launch are visible to the
  child. The runtime must never put a credential there.
- **`Execute` and `Network`.** These grants in the host model are advisory against a hostile tool.
  The kernel lets a confined process launch any installed application (confined in turn). No
  network call exists yet; when one comes, "New calls" applies.
- **Files per project.** A confined tool can make any number of files in its project.
  `PROJECT_FILES` (32) is enforced only by `checkpoint` and `restore`, so a checkpoint of a
  project with more files returns `E_LIMIT`.
- **Near the reserve.** With less than about 8 MiB plus the file (and its directory) free in one
  run, every confined write fails with `E_IO` by design, while unconfined writers still succeed.
- **Names, not handles.** A confinement names its project. If an unconfined process renames or
  removes the project and makes another one of that name, the confined process then reaches the
  new one. Only the launcher and other unconfined processes can do that.

## Deny, cancel and output limit

These are the behaviours that the agent tools (AD15) rely on.

- **Deny.** A refused call returns `E_RIGHTS` and changes nothing. The process keeps running and
  may try other calls. A launch with bad flags returns `E_INVAL` and starts nothing.
- **Cancel.** The launcher cancels a tool with `process_cancel` (call 8). The tool ends without
  running more code, its record is `CANCELLED` (-200), and a file it held open to write is dropped
  without writing, so the file stays as it was. What the tool launched ends with it.
- **Output limit.** Each stream queues at most 16 messages of 4 KiB. A tool that writes faster than
  its reader blocks; it cannot use more kernel memory. The runtime counts what it reads with
  `klib::policy::Output`. At its limit, it stops reading, cancels the tool and reports
  `OutputLimit`, never a complete result.

## Test

`py -I tools/scripts/test_ad16_policy.py` boots the modern profile under QEMU on an NVMe disk. Its
supervisor (`tools/fixtures/ad16/sup.rs`) installs the probe `tools/fixtures/ad16/probe.rs` and makes
the projects `ws` and `other` and the top-level file `Key.TXT`. Every row reports
`test <name> pass|fail`, and the script needs every row to pass.

| Row | Scenario | Oracle |
|---|---|---|
| `ad16.files` | The supervisor, unconfined, calls `files_write` (40, I93) for `ws` as a file, for a file of `other` with one of a missing project, and for two files of `other` | `E_EXIST`; `E_NOENT` and neither file written; 2 and both written |
| `ad16.flags` | Launches with `LAUNCH_READ_ONLY` alone, `LAUNCH_CONFINE` with the directory `/`, `/ws/`, `/ws/a.txt` or `/..`, `LAUNCH_NET` alone, the unknown bits 32 and 1<<63 alone and with `LAUNCH_CONFINE`, and `LAUNCH_CHECK` with `LAUNCH_CONFINE` or `SPAWN_STDERR` | `E_INVAL`, no process |
| `ad16.confine` | The probe is launched confined to `ws`. It lists and renames nested directories, moves files between them, rejects a lookalike project prefix, reads and writes `ws`, writes two files of `ws` with one `files_write` and is refused (`E_RIGHTS`, nothing written) one that adds a file of `other`, `Key.TXT` or `ws` itself, then tries the spellings `../Key.TXT`, `ws/../other/Key.TXT`, `ws/a/../b`, `ws//x`, `ws/..` and `ws/` (`E_INVAL`), missing files of `other` and of a missing project, and `other/Key.TXT`, `Key.TXT`, `ws` as a file, the listings of the top level and of `other`, removing and renaming into and out of `other`, `project_create`, `checkpoint`, `restore` and `app_install`, `process_spawn_grant` (X2), so it cannot raise a bound, and AD19's `update_stage` and `boot_slot` with every operation | Its own files succeed; every other call is `E_RIGHTS`; afterwards `other` and `Key.TXT` hold what they held |
| GUI49 ([terminal scenario](AD12-Terminal.md#scenario)) | A confined Term presses Tab on a command prefix, submits a line and recalls it. | `app_list` (55) returns `E_RIGHTS`. The prefix is unchanged, recall stays local and the root history file is unchanged. |
| `ad16.inherit` | Launched with `LAUNCH_CONFINE` and `SPAWN_STDERR`, the probe writes a line to standard error, then launches itself without flags and the directory `/other`, with `LAUNCH_CONFINE` and `/other`, and read-only with `/ws` | The line arrives on standard error; the first child cannot read `other/Key.TXT`; the second launch is `E_RIGHTS`; the third child cannot write |
| `ad16.readonly` | The probe launched with `LAUNCH_CONFINE` and `LAUNCH_READ_ONLY` reads `ws/a.txt` and tries to write, remove and rename it | The read succeeds; the rest is `E_RIGHTS`; `ws/a.txt` is unchanged |
| `ad16.cancel` | A confined probe opens `ws/held.txt` to write, writes it and spins; the supervisor cancels it | `process_wait` gives -200; `ws/held.txt` does not exist |
| `ad16.flood` | A confined probe writes to standard output without end; the supervisor reads 64 KiB, logs the kernel's counts and cancels it | At most 65,536 bytes are queued at the count; -200; the counts at the start and the end are equal |
| `ad16.quota` | A confined probe writes 64 KiB files into `ws` until a close fails, then one-block files until a close fails; the supervisor then writes a 64 KiB file into `other` and removes the probe's files | At least one 64 KiB file is written; each failing close is `E_IO` and leaves no file; the supervisor's write succeeds |

The script fails when a row reports `fail` or is missing, when the counts at the start and the end
differ, or when the kernel halts.
