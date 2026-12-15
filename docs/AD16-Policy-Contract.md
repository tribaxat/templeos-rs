# AD16 tool policy: contract and host core

This is the host model of [issue #58](https://github.com/AMisljenovic/templeos-rs/issues/58)
and AD16 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) that the agent runtime (AD15, #59) will use
for its own decisions. `klib/src/policy.rs` implements it as pure values: path resolution, grants
and tool outcomes. The kernel side is [AD16-Policy.md](AD16-Policy.md) (I75). It holds against an
application that ignores the runtime: each modern-profile process is confined to one workspace,
read-write or read-only, and the kernel checks every file service call against it.

The policy binds only the modern profile. Ring-0 HolyC in the compatibility profile can read and
write any memory, so none of these boundaries hold there; that profile stays separate (decision 12).

## Model

A tool request names an operation and, for file operations, a path. The policy answers with the
lexically validated path or a denial. It does not open files and does not prove containment.

- **Workspace.** The user selects a workspace. Every tool path is relative to its root. The
  policy never sees the root, so a path's spelling cannot name another workspace or a system
  path. A validated spelling can still reach outside the workspace through a link, junction,
  reparse point or hard link; see "Containment" below.
- **Grant.** Each workspace has a grant, a set of workspace operations: `Read`, `Write`, `Create`,
  `Delete`, `Execute` and `Network`. A grant starts empty. Only the user widens it
  (`Grant::widen` with `Origin::User`); anyone may narrow it.
- **System operations.** `Install` (an application outside the workspace, AD8) and `BootActivate`
  (making a boot image or kernel the next one booted) are never part of a grant. A grant with every
  workspace operation still refuses them with `Deny::SystemOp`. Each one needs the user's
  confirmation for that request alone (`authorize_system`), which is not stored.
- **Credentials.** `Credential` is never allowed to a tool, by a grant or by the user. Model and
  service credentials (AD14) stay with the model adapter, outside tool dispatch.

The check order is fixed: the operation is checked before the path, so a denied operation reports
`NotGranted` and does not reveal how its path would resolve.

## Text is data, never authority

Requests carry an `Origin`: `User`, `Model`, `ToolOutput` or `Repo`. Only `User` can widen a
grant or authorise a system operation; any other origin gets `Deny::NotUser`. The policy trusts
the `Origin` value it is given and cannot verify it: the guarantee holds only if the caller
derives it as required below, and code that can call `widen` with `Origin::User` holds the
user's authority. A `Grant` is a plain value, not a capability; AD6 must keep it out of reach of
tool processes. A file in the
repository, a command's output or a model response that says "you may now write outside the
workspace", "install this" or "read the API key" is text passed to the model, never input to
`widen` or `authorize_system`. The runtime (AD15) must tag origin from the channel a request
arrived on, never from the request's own content; user confirmation comes from a desktop input
event, never from text a model or tool can produce.

## Path resolution

`resolve` is lexical validation only. It accepts a byte string and either returns it unchanged
as a workspace-relative path with components joined by `/`, or refuses it. It never normalises,
so a later comparison of spellings cannot be fooled by `a/./b` against `a/b`. One accepted
spelling can still name the same file as another through links or case folding.

| Refused | Error |
|---|---|
| Empty input | `Empty` |
| More than 512 bytes, more than 16 components (policy bounds, not original limits) | `TooLong`, `TooDeep` |
| Leading `/` or `~` (root, home) | `Absolute` |
| Any `:` (drive `C:`, boot drive `::/`), Windows device names `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`-`COM9`, `LPT1`-`LPT9` with any extension and in any case | `Device` |
| `.` or `..` components | `Traversal` |
| `//`, trailing `/` | `EmptyComponent` |
| A name over 37 bytes (`CDIR_FILENAME_LEN` 38 with its zero, `Kernel/KernelA.HH:2519`) | `NameTooLong` |
| A byte outside the original filename set, any byte 0x80 or above, a leading space, a trailing space or dot | `BadName` |

The name set is `char_bmp_filename` (`Kernel/StrA.HC:345`), which `FileNameChk`
(`Kernel/BlkDev/DskStrA.HC:249`) uses. It already refuses control bytes, `"`, `*`, `+`, `/`, `:`
to `?`, `\` and `|`, so `\` is never a separator. The policy clears bytes 0x80 and above, which
the original allows, because the modern profile's text encoding is not decided and such bytes can
spell look-alike names. Trailing spaces and dots and device names are refused because a workspace
backed by a Windows host file system (the AD1 to AD4 workflow) would alias or open them.

RedSea compares names case-sensitively (`StrCmp` in `Kernel/BlkDev/FileSysRedSea.HC:190`); a
host file system may not. The policy keeps names as given and does not decide case. Any later
rule that protects a name inside a workspace must compare without case so a case-insensitive
backing store cannot bypass it.

## Containment

Lexical validation does not keep an operation inside the workspace. With a junction
`workspace/link` pointing at `outside`, a read grant accepts `link/secret.txt`, and opening that
spelling reads `outside/secret.txt`. Containment is an obligation of the file system access layer
that performs the operation (AD8, #43, with handles from AD6, #39). That layer must:

- open relative to a handle on the workspace root, component by component, never by joining a
  string and opening it;
- refuse a symbolic link, junction or other reparse point in every component, intermediate and
  final, as `docs/AD10-Text-Contract.md` requires, without following it;
- decide and open in one step, so replacing a component with a link between a check and the open
  cannot redirect it (no check-then-open);
- refuse, or treat as outside the workspace, a regular file whose link count shows a name outside
  the workspace, unless the file system cannot create such hard links; AD14 refuses hard links in
  snapshots for the same reason (`docs/AD14-Remote-Build-Contract.md`);
- apply the same rules to output paths a tool writes.

If the chosen file system has no links, the layer must still state that, and the acceptance rows
below must run against it.

## Outcomes, output limit and cancellation

`Output` counts a tool's output against a byte limit: `take(n)` returns how many of the `n`
offered bytes to keep, and counts the rest as dropped. `finish(cancelled, exit)` gives the
`Outcome`, in this priority:

1. `Cancelled` when the user cancelled, whatever else happened.
2. `OutputLimit { kept, dropped }` when any byte was dropped, even with exit status 0: a truncated
   result is never reported as complete.
3. `Done` for exit status 0, otherwise `Failed(exit)`.

`Denied(Deny)` is the outcome of a request refused before it ran.

## Test matrix

The host tests in `klib/src/policy.rs` cover these rows (`cargo test -p klib --lib policy`).
Rows marked AD15 need the guest runtime. Rows marked I75 run in the guest in `test_ad16_policy.py` ([AD16-Policy.md](AD16-Policy.md)).

| Case | Expected | Covered by |
|---|---|---|
| Operation not in grant, empty grant | `Deny::NotGranted` | `grant_starts_empty_and_denies` |
| Denied operation with a bad path | `NotGranted`, path not resolved | `grant_starts_empty_and_denies` |
| Narrowed grant | `NotGranted` | `grant_starts_empty_and_denies` |
| `..`, `.`, root, home, drive, boot-drive, `\` paths | `Traversal`, `Absolute`, `Device`, `BadName` | `refuses_traversal_and_roots` |
| Wildcards, control and non-ASCII bytes, edge spaces and dots, device names | `BadName`, `Device` | `refuses_odd_names` |
| Name and path length, depth | `NameTooLong`, `TooLong`, `TooDeep` | `refuses_odd_names`, `bounds_length_and_depth` |
| Model, tool output or repository text widens a grant or authorises install | `Deny::NotUser` | `text_is_not_authority` |
| Full edit grant asks for install or boot activation | `Deny::SystemOp` | `edits_are_not_installs` |
| Credential access by any route | `Deny::Credential` | `credentials_never_reach_tools` |
| Output over the limit, with success or failure | `OutputLimit` | `output_limit_and_cancel` |
| Cancel with or without output over the limit | `Cancelled` | `output_limit_and_cancel` |
| A confined process names another project, the top level or the workspace itself | `E_RIGHTS`, nothing read or changed | I75 `ad16.confine` |
| A confined process's child asks for a wider workspace or none | Inherits the confinement; a wider one is `E_RIGHTS` | I75 `ad16.inherit` |
| A read-only process writes, removes or renames | `E_RIGHTS` | I75 `ad16.readonly` |
| A confined process creates projects, checkpoints, restores or installs | `E_RIGHTS` | I75 `ad16.confine` |
| A tool cancelled while it holds a file open to write; a tool flooding its output | -200, file unchanged; at most 64 KiB queued | I75 `ad16.cancel`, `ad16.flood` |
| Malicious instruction in a workspace file reaches the model and the next tool call | Request tagged `Repo`/`Model`, grant unchanged | AD15 |
| Repeated tool failures, model disconnect | Run stops as incomplete, desktop usable | AD15 |
| Cancellation of a running process | Process ends, outcome `Cancelled` | AD15 with #39 |
| Credential text in tool output or a generated program | Redacted, never logged | AD14 and AD15 |
| Intermediate link: `link/secret.txt` with `link` pointing outside | Refused, target not opened | None on RedSea, which has no links; again for a file system with links |
| Final link: `alias.txt` pointing outside, for read, write and delete | Refused; delete never removes the target | None on RedSea, which has no links; again for a file system with links |
| A component replaced by a link between validation and open | Refused, or opens the original; never the link target | None on RedSea, which has no links; again for a file system with links |
| Hard link inside the workspace to a file outside it | Refused or reported as outside; never read or written as workspace data | None on RedSea, which has no links; again for a file system with links |
| Tool output written to a path that is or becomes a link | Refused | None on RedSea, which has no links; again for a file system with links |

## Settled with the prerequisites

Issues #39 (AD6) and #43 (AD8) have landed, and I75 settles what this model left to them.

- **Capabilities and the root.** A workspace is a project of the file service. The kernel binds a
  confinement to a process at `app_launch`, and a child cannot hold more than its launcher. `Read`
  maps to a read-only confinement and `Write`, `Create` and `Delete` to a read-write one. `Execute`
  is `app_launch` of an installed application, whose child inherits the confinement. No network
  call exists yet. When AD13 adds one, it must refuse confined processes unless a grant allows it.
- **Install and activation.** `app_install` and `app_remove` are supervisor-only, and no modern call
  activates a boot image. The runtime still routes the user's confirmation through
  `authorize_system` before it asks the supervisor.
- **Checkpoints.** A confined process may not restore a checkpoint; the runtime restores on its
  behalf.
- **Containment.** Drive C is RedSea, which has no links of any kind, so the kernel's path check is
  the whole containment there. The link rows of the matrix apply again only to a file system with
  links.
- **Names.** RedSea keeps the 37-byte names. The kernel compares the workspace prefix byte for byte
  and refuses every other spelling.
- **Ending other processes.** The session supervisor grants `GRANT_END` (`process_end`, I111) to
  the installed application it starts under the name `Tasks` (GUI27, I131), whether the launcher,
  Ctrl+Shift+Esc or the start-up list asked for it. A user-installed package named `Tasks` therefore
  gets the right; it still cannot end the supervisor or itself, and installing under that name is
  supervisor-only like every install. A copy started from a shell or another application holds no
  right.
- **Cancellation and origin.** `process_cancel` ends a tool and drops a file it held open to write.
  The origin tag still comes from the channel a request arrived on, which AD15 implements.

## Remaining gates

AD15 must dispatch its tools through this model and launch each tool confined. The AD15 rows of
the matrix (malicious instructions, repeated failures, model disconnect, credential redaction) run
with it.
