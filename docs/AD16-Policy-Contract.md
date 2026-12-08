# AD16 tool policy: contract and host core

This is a host-testable preparation slice of [issue #58](https://github.com/AMisljenovic/templeos-rs/issues/58)
and AD16 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). `klib/src/policy.rs` implements the
decisions below as pure values: path resolution, capability checks and tool outcomes. Nothing in
the guest calls it yet. No process, file system, network or model integration exists, and no VM
was booted for this slice. AD16 remains incomplete until the reconciliation items at the end are
settled and AD15 consumes the policy.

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
Rows marked AD15 need the guest runtime and are not covered by this slice.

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
| Malicious instruction in a workspace file reaches the model and the next tool call | Request tagged `Repo`/`Model`, grant unchanged | AD15 |
| Repeated tool failures, model disconnect | Run stops as incomplete, desktop usable | AD15 |
| Cancellation of a running process | Process ends, outcome `Cancelled` | AD15 with #39 |
| Credential text in tool output or a generated program | Redacted, never logged | AD14 and AD15 |
| Intermediate link: `link/secret.txt` with `link` pointing outside | Refused, target not opened | #43 file layer |
| Final link: `alias.txt` pointing outside, for read, write and delete | Refused; delete never removes the target | #43 file layer |
| A component replaced by a link between validation and open | Refused, or opens the original; never the link target | #43 file layer |
| Hard link inside the workspace to a file outside it | Refused or reported as outside; never read or written as workspace data | #43 file layer |
| Tool output written to a path that is or becomes a link | Refused | #43 file layer with AD15 |

## Reconciliation with prerequisites

Issues [#39](https://github.com/AMisljenovic/templeos-rs/issues/39) (AD6 process lifecycle) and
[#43](https://github.com/AMisljenovic/templeos-rs/issues/43) (AD8 installs and persistence) are
not merged. This slice assumes nothing of them; these points must be settled when they land.

- **#39, capabilities.** A grant here is a value. AD6 must bind it to a process, so that a tool
  process holds only handles for its workspace and the operations in its grant, and a child
  process cannot hold more than its parent. Whether `Execute` and `Network` become handles or
  syscall checks is AD6's choice.
- **#39, cancellation.** `Output::finish` takes `cancelled` as a flag. AD6 must define how user
  cancellation reaches a CPU-bound tool process, and that the flag is set by the user's action,
  never by the tool.
- **#39, origin.** The origin tag must come from the IPC channel a request arrives on.
- **#43, workspace root and names.** AD8 picks the writable file system. If it is not RedSea, the
  37-byte name limit and the name set must be revisited; if it compares names without case, the
  case rule above applies to protected names.
- **#43, containment gate.** AD8 must state whether its file system has symbolic links,
  junctions, reparse points or hard links, implement the "Containment" obligations above, and pass
  the link rows of the matrix before any tool uses `check_path` results to open files.
- **#39, root handle.** AD6 must provide the workspace-root handle that relative opens start
  from, and must not give a tool process a handle above that root.
- **#43, install and activation.** `Install` and `BootActivate` map onto AD8's staged installation
  and onto boot-image selection. AD8 must route both through `authorize_system` and keep their
  targets outside every workspace root.
- **#43, checkpoints.** Restoring a checkpoint is an ordinary workspace write unless AD8 makes it
  touch installed applications, in which case it is a system operation.

## Remaining gates

AD16 is complete only when AD15 dispatches tools through this policy inside a protected process
(#39), installs go through #43, the file layer enforces containment, and the AD15 and #43 rows
of the matrix pass in the guest. Until then this
module is host evidence only.
