# Distribution images and application development

The [I122 decision](RustPort-Plan.md#10-decisions) keeps the base OS in one repository. A change to a shared type, kernel service, SDK wrapper and its callers can be tested and reviewed together. A guest application can ship independently as an [AD18 package](AD18-Packages.md).

## Source boundaries

Edit source, never a generated kit or image.

| Responsibility | Source | Contract |
|---|---|---|
| Kernel, selector and shared formats | `kernel/`, `select/`, `klib/` | [Process ABI](AD6-Process-Contract.md) and [system updates](AD19-Update.md) |
| Compatibility compiler and bindings | `holyc/`, `hcbindgen/`, `patches/` | [Compatibility rules](../AGENTS.md#the-holyc-boundary) |
| Session and shell | `tools/apps/session.rs`, `tools/apps/shell.rs` | [Desktop launcher](AD12-Shell.md) and [shell](AD9-Shell-Contract.md) |
| Desktop, commands and developer apps | `tools/apps/` | [Guest SDK entry points](../tools/sdk/tos.rs) |
| Guest-only dependencies | `tls/`, `wasirt/` | Linked into clients. Keep both outside the kernel dependency graph |
| Host builds and packaging | [Distribution builder](../tools/scripts/distribution.py), [SDK driver](../tools/scripts/guest_sdk.py), [package codec](../tools/scripts/xfile.py) | [Commands and tests](Commands.md#distributions-and-the-host-sdk) |

Keep these source locations while Phase 13 work continues. When moving a component, update its build inputs, tests, gate selection, documentation and agent instructions together. Consider extracting the community package catalogue first when independent publishers need their own release cycle. Revisit a separate SDK or desktop repository when maintainers can support multiple OS versions and test compatibility across releases.

## Image contents

The builder combines patches and selected applications into a RedSea RAM disk named `TempleOS.IMG`. Add `--boot` to wrap it in a QEMU medium named `Boot.img` with the [AD27 builder](../tools/scripts/mkrelease.py). The selector offers Try Eve and Install. Confirm Install, launch Install from the live session, choose a blank QEMU NVMe disk and confirm Eve. Remove the medium before rebooting. Keep the firmware and writable NVMe image separate.

The [standalone release](Commands.md#nvme-and-install) and bundles boot `/Modern/Live.ELF` on a fresh RAM drive C. The live launcher gives Install a private channel to request a confirmed [disk installation](P7-Install.md). Minimal offers Term and shell alongside Install. The other live sessions use the desktop set plus Install. The installer copies the same RAM disk to the installed slot. Installed Eve starts `/Modern/Session.ELF` with only the selected profile’s packages, so Install stays out of the installed launcher.

| Image | Boot profile | Default applications on a fresh drive C |
|---|---|---|
| minimal | modern | Session, Term and shell. Term gives the shell an input stream and a window |
| desktop | modern | Minimal plus Edit, Files, Logs, Tasks, [Settings](AD12-Settings.md), pwd, ls, cp, mkdir, cat and grep |
| developer | modern | Desktop plus build, wasi, Agent, AgentPanel and RBuild |

Desktop and developer also emit find, mv, rm, head, tail, wc, sort, uniq and diff as optional packages beside the image. The drawer lists every installed application (GUI19). Tasks opens with Ctrl+Shift+Esc and as the drawer's action `Task manager`. The session itself runs from the image.

Open **Files** from the launcher. Select a row with the pointer or arrow keys. Enter opens a directory or asks the [registered application](AD12-Shell.md#file-types-gui32) to open a file. Backspace goes up. Esc cancels input or closes Files. The toolbar shortcuts are U for Up, O for Open, N for New folder, C for Copy, M for Move, R for Rename, P for Properties and F for Refresh. Copy and Move take a new path including the final name, relative to this directory or starting with `/` for the workspace root. Rename takes a single name.

Press D to move a regular file to [Trash](AD7-Services.md#trash-and-recovery-gui68). Press T to see Trash. The top bar shows the selected file's full original path. Enter restores it there. Move an occupying file aside first and recreate any missing parent. Backspace returns to the previous folder. In Trash, D deletes only the Trash copy forever. Outside Trash, D on a folder offers permanent removal only if empty. All confirmations start on Cancel.

Files reserves `/EveTrash` for recovery. Ordinary Move, Rename and Delete commands cannot displace it, even during setup. A conflicting project or incomplete setup blocks Trash. You can still inspect and copy ordinary content when the marker is missing or invalid. Use Terminal to move a conflict aside before retrying. Regular files support the full [workspace limits](AD7-Services.md#files-workspace-operations-gui31), including 75-byte paths. Trash retains a record directory per distinct destination after restore or deletion. If the directory fills, new moves can fail while existing items remain recoverable. Inspect invalid entries in Terminal.

Fresh desktop and developer installations register Edit for `rs`, `txt` and `md`. The supervisor preserves existing installed packages. An older Edit without an association stays unregistered until explicitly updated. The bundled version 1 cannot replace another version 1. For a manual upgrade, use the exported host kit's `xfile.binary("Edit", version, image, opens=("rs", "txt", "md"))` with a higher version and the Edit ELF bytes. Place the resulting package directly in a workspace project and use the [AD18 supervisor install](AD18-Packages.md) with `app_install(b"Updates/Edit.XFILE", INSTALL_PACKAGE)` for that path. Files does not install packages. On live RAM storage Files can browse, show properties and open files. Its change commands report that they require an installed system.

Open **Logs** from the launcher or run `Logs fault` to start with a filter. Type to match the application name, event kind or message, ignoring ASCII case. Up and Down page through the snapshot, newest first. Esc clears the filter or closes an unfiltered window. Enter refreshes the snapshot and keeps the filter. Resizing keeps the filter and returns to the first page. The minimum content size is 616 by 228 logical pixels. The [system log](AD6-Process-Contract.md) holds up to 256 records. A confined viewer sees only its own records.

Open **Tasks**, the task manager, with Ctrl+Shift+Esc or the drawer's action `Task manager`. It samples the [process and resource calls](AD6-Process-Contract.md) once a second: processor use and the memory processes hold as numbers with 60-second histories, drive C and network counters, and a table of processes with name, PID, state, processor share, processor time, memory, handles and windows. A process with a window marked not responding shows `(not responding)` after its name. Click a column heading or press 1 to 8 to sort by it; the same column again reverses the order. Up and Down select a row. Enter or `End task` asks for a confirmation that starts on Cancel, and only Accept ends the process. The button is disabled for the task manager itself, the session supervisor and a copy started from a shell, which holds no right to end others. Esc closes it. The minimum content size is 680 by 300 logical pixels.

The developer image also carries the four [I120 first-use images](AD12-Shell.md#session-supervisor-gui24) in `/Modern`. Their bytes match the packaged apps. The session uses the panel directly from the selected image for its control channel and preserves installed versions. Minimal and desktop omit these images.

Each modern image contains a session built with the selected binary packages. It uses the existing supervisor install call on first boot, without a development launch list. A missing startup file starts Term. An existing list, including an empty one, takes precedence. A session restart skips provisioning and startup.

### Offline first boot (GUI53)

On desktop and developer, enter `cd Sample` in Terminal and run `Edit hello.txt`. Press Esc to return to the shell. Run `Edit notes.txt`, type a note and press Ctrl+S. Close Editor and run `cat notes.txt` to read it. This needs neither networking nor the compiler volume. An existing Sample project stays untouched.

If setup stops before installing any packages, the desktop launcher is empty and the developer launcher still lists AgentPanel. Follow the panel notice and reboot to retry from the image. A problem with shell, Term or Edit takes priority over other package failures.

Setup stages each file in a fresh directory, then renames the directory to publish it. On failure it tries to remove only its own file and directory. A power cut or disk error can leave a directory named Setup0 through Setup63. Setup skips occupied names. If all 64 are taken, preserve the contents by renaming one of these directories to an unused name before rebooting. If a file named Sample blocks the example project, move that file aside first.

Only a `Base-<name>` project containing just `Pending.XFILE` with exactly the bundled bytes can resume. After installation the package becomes `App.XFILE`. If power fails between those operations, the next boot completes the rename without reinstalling the app. Removing an app leaves its completed project in place. If the panel names a conflicting project, inspect it and preserve its data before moving it aside and rebooting. A different package, additional files or a completed project block automatic installation. `<name> blocked: check Modern/Apps` means that a file or directory on drive C has the place of the installed application (#827). Moving `Base-<name>` does not help, and Files cannot reach that path. Remove the obstruction outside Eve, then reboot. No automatic upgrade is attempted.

Changing images leaves the existing applications and projects on drive C. Use a fresh disposable image to measure default contents. The modern variants retain the shared base tree, so their size difference measures the additional software. The builder prints the image size in bytes. The [AD17 volume](AD17-SDK.md) must be attached separately for guest compilation. The developer image grants wasi 1024 MiB when launched. It contains no provider configuration or credentials. The [AD20 release workflow](Hard-Work-Decomposition.md#release-session-x4) has separate acceptance criteria.

## Licence notices

The project's own code stays in the public domain ([LICENSE](../LICENSE)). The images and the host SDK also contain compiled libraries and fonts, and their licences ask for their notices with every copy. [THIRD-PARTY-LICENSES.txt](../THIRD-PARTY-LICENSES.txt) holds all of them. The builders put it in these places:

| Download | Notices |
|---|---|
| `TempleOS.IMG` | `/Licenses.TXT` inside the image |
| `Boot.img`, `target/TempleOS.img` | `LICENSES.TXT` on the FAT32 partition, readable on any PC |
| Host SDK, and the folder with the packages | `THIRD-PARTY-LICENSES.txt` |

Publish a loose `.XFILE` package together with that file. `distribution.py` and `mkrelease.py` stop when the file does not match the libraries that ship. After a dependency change run `py -I tools/scripts/notices.py --write` and review the difference. A new licence outside the known permissive ones stops it until a person decides.

Do not publish the [AD17 compiler volume](AD17-SDK.md) yet. It carries the licence texts of Rust and Wild, and lacks those of the libraries compiled into the two, such as Cranelift, wasi-libc and `colored` (MPL-2.0).

## Host SDK

Export the kit with the [documented commands](Commands.md#distributions-and-the-host-sdk). Move the complete directory to a host with the same Rust compiler and guest target. Start with the Hello example, which imports just the system call wrappers. For a graphical app see the exported editor and its shared UI modules. The standalone build uses rustc and Python and needs neither Cargo nor the OS checkout.

ABI 1 is the binary contract. The exported Rust modules and compiled dependencies are specific to a compiler and kit revision. In-tree clients still use relative source imports. The exporter maps those imports to a curated copy of shared modules inside the kit. The module list lives in the builder. Extend it only for a real client and exercise that client outside the source tree. Avoid importing kernel implementations or exporting the complete kernel library.

A host-built package carries a manifest and executable. The guest validates both at install. Use a positive version higher than the installed one for an update. Guest builds with a source record support the additional reproducibility and revision features of [AD18](AD18-Packages.md). The host kit does not replace the pinned guest compiler image. With `--runtime`, the kit packages an existing WASI module instead of building one ([module packages](AD18-Packages.md#module-packages)).

## Verification

Run `--first-use` for all three images. Minimal checks first launch and reboot at both scales. On desktop and developer, the test saves a note, reboots the same disk, reopens it and checks the bytes. A second copy exercises scratch exhaustion and a blocked rename, checks the pending package and user data before retry, and verifies the launcher with the image's sidecars. Scale 1 also stops after the shell install commits, then checks finalization and deliberate removal. Scale 2 retries directly from the pre-install interruption.

The host test builds an exported example and the editor, packages Hello, builds all variants without the original tree, checks package membership and validates the memory grant. It needs the guest target and no original ISO. For changes to startup or app selection, build the affected image and run the installed-image test. It runs the live Eve installer on a new QEMU image, verifies it with `check_install.py` and boots through the installed selector twice. Both boots must report `modern`. All images must open the terminal and install each expected application only on the first boot. The ordinary session test still covers startup lists, launcher requests and restart. Tests that compile in the guest need the separate AD17 volume. Run its [preflight](Commands.md#focused-checks) before their first boot. See [Commands](Commands.md#distributions-and-the-host-sdk).
