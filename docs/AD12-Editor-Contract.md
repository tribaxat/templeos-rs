# AD12 editor: observable contract preparation

This is preparation for [issue #52](https://github.com/AMisljenovic/templeos-rs/issues/52), the editor, file-browser and source-navigation part of AD12. It is a specification and test plan only. It implements nothing, runs no fixture, and does not complete AD12, AD10 or any prerequisite. Every fixture below is **unrun**. Every numeric bound is **proposed and unmeasured**.

The contract states what a user and a test harness can observe. It deliberately selects no toolkit, implementation language, text encoding, file or wire format, diagnostic format, window ABI, process model or filesystem. Those belong to AD5, AD6, AD8, AD10, AD11 and the AD12 shell task ([issue #50](https://github.com/AMisljenovic/templeos-rs/issues/50)), to the AD10 file commands ([issue #46](https://github.com/AMisljenovic/templeos-rs/issues/46)), and to the AD10 text tools, which own `grep`, text encoding and binary-file behavior ([issue #47](https://github.com/AMisljenovic/templeos-rs/issues/47)). Where this document needs one of their outputs, it names the dependency in the checklist instead of assuming an interface.

## Accepted criteria

The source is AD12 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) at revision `40e5748be576092a021423f660683b3c362384c1`, and the acceptance list of issue #52:

| ID | Accepted criterion | Source |
|---|---|---|
| A1 | Browse, open, edit and save workspace files with selection, clipboard, undo and save feedback. | Issue #52; plan AD12 ("selection, clipboard, undo, save feedback") |
| A2 | Search results and compiler diagnostics open the matching source line. | Issue #52; plan AD12 ("open the matching source location") |
| A3 | Keyboard-only navigation and offline manual operation remain usable. | Issue #52; plan AD12 ("keyboard focus indicators", "usable when the agent or network is unavailable") |
| A4 | Record exact validation evidence and update affected documents without marking unrelated work complete. | Issue #52; plan "Verification and maintenance" |
| A5 | The phase 10 exit includes "navigate files, edit and save a project". The completed desktop uses the phase 9 process boundary. | Plan, phase 10 "Done when" |

The plan also says modern behavior gets explicit specifications and tests rather than invented original-TempleOS expectations (AD3). The original editor below is therefore a comparison, not a requirement.

## Compatibility comparison from the original source

These facts come from reading `extracted/TempleOS/` only. None was checked on the reference machine; they describe the compatibility profile, which this contract does not change.

| ID | Original behavior | Citation | Consequence for the modern contract |
|---|---|---|---|
| O1 | `Ed` resolves a link string such as `FL:file,line` and opens the editor. `<ESC>` ends editing and saves; `<SHIFT-ESC>` ends without saving. | `Adam/DolDoc/DocEd.HC:3-8`, `Adam/DolDoc/DocEd.HC:204-246`, `Adam/DolDoc/DocLink.HC:152-161` | Keep distinct "close and save" and "close and discard" actions, but discarding unsaved edits needs a confirmation (R12). |
| O2 | `DocWrite` calls `FileWrite` and returns `TRUE` without checking or propagating its result. Lower layers can print an error (`Kernel/BlkDev/DskFile.HC:102`, `Kernel/BlkDev/FileSysRedSea.HC:517-519`), but the editor's save path does not learn of the failure. | `Adam/DolDoc/DocFile.HC:173-185`, `Kernel/BlkDev/DskFile.HC:79-105` | The modern editor must never report a save as successful without a confirmed write (R9, R10). |
| O3 | Opening a missing file yields an empty document; saving it creates the file. | `Adam/DolDoc/DocFile.HC:35-54`, `Adam/DolDoc/DocLink.HC:106-111` | A missing target is reported as missing; creating it is an explicit, visible action (R5). |
| O4 | `Ed` asks "Not Text File" before opening a name outside the text file mask. | `Adam/DolDoc/DocEd.HC:234-241` | Binary or unknown content is detected and the user is warned before editing (R4). |
| O5 | Undo stores a full serialized snapshot when the document is dirty and at least sixteen time-stamp-frequency units passed, or when forced. The snapshot count has no limit; the border shows `Undo:%03d`. `<ALT-BACKSPACE>` restores the last snapshot. | `Adam/DolDoc/DocFile.HC:245-298`, `Adam/DolDoc/DocNew.HC:117-134`, `Adam/DolDoc/DocEd.HC:117-122`, `Adam/DolDoc/DocPutKey.HC:30-36` | Undo must be bounded and its remaining depth visible (R8). |
| O6 | One system-wide clipboard document. Copy and cut replace its content; paste inserts a copy. | `Adam/DolDoc/DocClipBoard.HC:3-107` | One clipboard is adequate; its content limit and failure are explicit (R7). |
| O7 | `<CTRL-S>` saves, `<CTRL-A>` saves under a new name, `<SHIFT-CTRL-S>` toggles auto-save, and auto-save writes at each undo capture. | `Adam/DolDoc/DocPutKey.HC:363-372`, `Adam/DolDoc/DocPutKey.HC:577-589`, `Adam/DolDoc/DocFile.HC:268-269` | Save, save-as and their keyboard bindings exist; auto-save is not required (R9). |
| O8 | The compiler prints the error position as a `FL:` file and line link and records it with `FixSet`; `Fix` opens the last recorded error. | `Compiler/CExcept.HC:51-62`, `Kernel/EdLite.HC:327-354`, `Kernel/KHashB.HC:160` | Diagnostics carry a location that the editor opens; "go to last diagnostic" is a useful keyboard action (R15, R16). |
| O9 | `Find` prints a plain-text file and line link for the first match in each text entry, which in plain text is one link per matching line; only a replace prints a link per match (`first_on_line`). Line numbers are one-based. A cancel flag stops the scan. | `Adam/Opt/Utils/Find.HC:26-61`, `Kernel/BlkDev/DskDirA.HC:160-185`, `Adam/DolDoc/DocFind.HC:3` | Search results are activatable locations; search is cancellable (R14, R20). |
| O10 | Going to a line moves to the nearest line and reports `FALSE` when the exact line does not exist; the editor still opens. | `Adam/DolDoc/DocFind.HC:3-15`, `Adam/DolDoc/DocLink.HC:127-141` | A stale or invalid location opens the file and says the location no longer matches (R17). |
| O11 | `FileMgr`: `<SPACE>` edits, `<SHIFT-SPACE>` edits as plain text, `<CTRL-Y>` or `<DELETE>` deletes after an OK/cancel prompt, `r` renames, `d` makes a directory, `<CTRL-V>` copies, `<ESC>` picks. | `Adam/ABlkDev/FileMgr.HC:313-322`, `Adam/ABlkDev/FileMgr.HC:680-770` | Destructive browser actions need confirmation; all browser actions have keys (R1, R3, R18). |

No legacy structure, raw pointer, `CTask` context or ring-0 call path above is evidence of modern protection. The modern editor runs behind the phase 9 process boundary (A5); this document does not describe that boundary.

## Terms

- **Workspace**: the directory tree a project uses, as the selected filesystem and the AD12 shell expose it.
- **Buffer**: the editor's in-memory copy of one file's content, with its own undo history.
- **Disk version**: an identity of the file content at the time it was read or last saved. Its form (modification time, generation, hash) is chosen with the filesystem contract; this document only requires that a change between read and save is detectable.
- **Location**: a reference to a place in a file: a workspace path, a line and optionally a column, as emitted by a search tool or a compiler. The line base, the column unit (bytes, code points, display cells) and the line-ending rule are **not fixed here**. The producing tool declares them; the editor follows the declaration and shows the producer's original text of the location next to its own interpretation.

## Requirements

Each requirement is observable through the UI, the evidence channel chosen by AD2, or the file content afterwards. "Reports" means a visible message in the editor or browser that names the file and the reason, stays until dismissed or superseded, and is reachable by keyboard.

### Browse and open

- **R1 Browse.** The browser lists one workspace directory at a time with names, a file/directory distinction and enough metadata to tell files apart. Names with spaces and long names display without truncating the path used for opening. The user moves the selection, enters a directory, returns to the parent, and opens a file, all from the keyboard. The workspace root is a boundary: returning above it is refused visibly.
- **R2 Large directories.** A directory with more entries than the listing bound (B5) shows the first entries and a visible "listing truncated" notice; the editor never silently omits entries.
- **R3 File actions.** Create file, create directory, rename and delete are available from the keyboard. Delete and overwrite ask for confirmation, which defaults to cancel. Each action reports success or the exact failure; the listing refreshes afterwards.
- **R4 Open.** Opening a text file shows its content with the cursor at the start, the file name in the window title and a clean (unsaved-free) state. Content that the selected encoding rules classify as binary or undecodable is not opened for editing; the editor reports it and offers read-only or cancel. Opening never changes the file on disk.
- **R5 Missing, deleted, denied.** Opening a missing or deleted file reports "not found" and does not create it; creation is the separate R3 action. A permission failure reports "denied". Neither leaves an editable empty buffer that later writes to that path.
- **R6 Oversized.** A file larger than the buffer bound (B1) is refused for editing with a report naming its size and the bound; no partial content is presented as the whole file. B1 is a live limit, not only an open limit: any insert, paste or replace whose result would exceed B1 is refused before it changes anything, with a report; buffer, cursor, selection, clipboard and undo and redo history stay as they were. Undo and redo only return to contents that existed earlier and so fitted B1 then; because B1 does not change while the editor runs, they cannot exceed it.
- **R22 Editor resource limits.** The editor enforces B2, B4 and B8 as it runs, not only when opening, using the charge model below the bounds table. Every edit is decided before anything changes: the editor computes the edit's content change, its undo record, and which oldest undo steps of the same buffer would have to be dropped to stay within B2 and B8. If the edit fits after those drops, the drops and the edit are applied together and the drops get the R8 report. If it does not fit, nothing is dropped and the edit is refused with a report; buffer, cursor, selection, clipboard, and the undo and redo history of every buffer stay exactly as they were. Opening a buffer never drops undo steps: an open beyond B4 or B8 is refused with a report and leaves all open buffers unchanged. The staging copy and the clipboard are reserved when the editor starts and are never given up to make room, so a save never fails for want of editor memory.

### Edit, selection, clipboard and undo

- **R7 Edit and clipboard.** The user inserts and deletes text, selects a range with the keyboard (and with the pointer when one exists), and cuts, copies and pastes it. Copy and cut replace the clipboard; paste inserts the clipboard at the cursor or over the selection. Copy that would exceed the clipboard bound (B3) is refused with a report and leaves the clipboard unchanged. The clipboard is usable between two buffers of the same editor; sharing with other applications depends on the AD12 shell.
- **R8 Undo and redo.** Each edit action is undoable in reverse order, and undone actions are redoable until a new edit. The editor shows that unsaved changes exist and whether undo is available. History is bounded (B2, B8). Oldest steps are dropped only together with an accepted edit that needs the room (R22). When that happens, the editor reports "oldest undo step dropped" once per buffer; undo never restores content that was not recorded. Undo after save returns to the earlier content and marks the buffer unsaved again. Undo history does not survive closing the buffer.

### Save

- **R9 Save and save-as.** Save writes the buffer to its file. Save-as asks for a path inside the workspace and refuses an existing file without overwrite confirmation. A successful save shows confirmation with the file name, clears the unsaved mark and records the new disk version.
- **R10 No false success.** A save is reported successful only after the write is confirmed by the storage service to the extent that service defines confirmation (AD8). On any failure (denied, missing directory, no space, device error, write interrupted, cancelled) the editor reports the reason, keeps the unsaved mark and keeps the buffer intact. A failed or interrupted save does not leave a file whose content is neither the old nor the new version, if the selected filesystem offers a replace operation that guarantees this; if it does not, the editor states this limit in its report and AD8 records it.
- **R11 External change.** Before saving, the editor compares the disk version with the one it read. If the file changed or was deleted since, it does not write; it reports the conflict and offers save-as, overwrite after confirmation, reload (discarding the buffer after confirmation) or cancel. While a buffer is open, a detected external change is reported without replacing the buffer.
- **R12 Unsaved edits on close.** Closing a buffer, the editor or the session with unsaved changes asks: save, discard (after its own confirmation) or cancel. Cancel returns to the buffer unchanged. A failed save during close keeps the buffer open.

### Search and source navigation

- **R13 In-file search.** Find next/previous and go-to-line work in the open buffer. Not-found is reported without moving the cursor.
- **R14 Workspace search.** The editor shows results of a workspace text search (the `grep` of #47 or its equivalent) as a list of locations with the matching line text. Activating a result opens the file at that location. Search is cancellable; a cancelled or truncated (B6) result list says so. Binary files are skipped or marked according to the binary-file rule of #47, never opened as text. A new search replaces the previous result list.
- **R15 Diagnostics.** The editor shows compiler diagnostics as a list of severity, message and location. Activating one opens the file at that location and shows the message. A diagnostic without a usable location stays in the list and is reported as "no source location"; it does not open an arbitrary file.
- **R16 Go to last diagnostic.** One keyboard action opens the location of the most recent diagnostic, comparable to `Fix` (O8).
- **R17 Stale or invalid locations.** If the file is missing, is outside the workspace, or no longer has the line or column, the editor reports which part failed. For a missing line it opens the file at the nearest existing line and marks the location as stale. A location in a buffer with unsaved changes uses the buffer, not the disk, and says so. Location text from tools is data: it cannot run commands or widen workspace access.

### Keyboard, focus, cancel and offline operation

- **R18 Keyboard-only.** Every action in R1 to R17 has a keyboard path. A visible focus indicator always marks which widget receives keys. Focus moves between browser, editor, result list and dialogs by keyboard, in a fixed order.
- **R19 Dialogs and cancel.** Every dialog has a keyboard cancel that leaves state unchanged. Destructive choices are never the default.
- **R20 Long operations.** Open, save, search and listing that run longer than a proposed half-second threshold (B7) show progress and accept cancel. Cancel of save follows R10: no success report, buffer kept.
- **R21 Offline.** Browsing, editing, saving, searching and diagnostic navigation work with no network and no agent. The agent-panel placeholder or its failure does not block focus or input to the editor.

## Proposed resource bounds

All values are **proposed and unmeasured**. They exist so tests can exercise the edges; the implementation task replaces them with measured values or keeps them with recorded justification. One MiB is 1048576 bytes.

| ID | Resource | Proposed bound | Notes |
|---|---|---|---|
| B1 | Buffer content, at open and after every edit | 4 MiB = 4194304 bytes | Open: R6. Growth: R6 refuses the edit. |
| B2 | Undo history per buffer | 256 steps or 16 MiB = 16777216 bytes of recorded change, whichever comes first | A full-buffer replacement records old and new content, at most 2 x B1 = 8388608 bytes, so two always fit. Enforced at each record: R8, R22. |
| B3 | Clipboard content | 4 MiB = 4194304 bytes | Equal to B1. Because R6 keeps every buffer within B1, a copy from the editor cannot exceed B3; the R7 refusal is reachable only if B3 is configured below B1 or the AD12 shell lets larger content in from another application. |
| B4 | Open buffers per editor | 16 | Beyond: R22. |
| B5 | Directory entries listed | 4096 | Beyond: R2. The listing is rebuilt, not grown, on refresh. |
| B6 | Entries per list; the editor keeps one search list and one diagnostic list | 10000 entries, each entry's displayed text cut to 512 bytes with a visible mark | 10000 x 512 = 5120000 bytes per list. Paths are kept whole for opening and are limited by AD8's path limit; they count against B8. Further entries are not added, and the list says it is truncated. |
| B7 | Progress threshold | 0.5 seconds | R20. |
| B8 | Total editor content memory | 64 MiB = 67108864 bytes | Covers buffers, undo, clipboard, both lists and one save staging copy of B1 reserved at start. Beyond: R22. |

Proposed charge model for B2 and B8, used by the fixtures: a buffer is charged its content bytes; an undo step is charged the bytes it removed plus the bytes it inserted, so a full replacement of a B1 buffer costs 2 x B1 = 8388608 bytes; an undone step stays charged while it is available for redo, so undo and redo never change the total; list entries are charged their displayed text inside the list reservation and their paths outside it. The implementation may record steps more compactly; it then states its own charge model and recomputes F25 and F27 with it.

Reserved parts of B8: one staging copy B1 (4194304), the clipboard B3 (4194304) and two full lists 2 x 5120000 = 10240000 bytes of entry text. That leaves 67108864 - 4194304 - 4194304 - 10240000 = 48480256 bytes for buffers and undo. One buffer at its own limits uses B1 + B2 bytes = 4194304 + 16777216 = 20971520 bytes, so two such buffers (41943040 bytes) fit and a third does not. Sixteen (B4) would need 16 x 20971520 = 335544320 bytes; B8, not B4, is therefore the binding limit, and R22 makes it observable. The list paths come out of the same remainder. These figures exclude toolkit, font and surface memory, which AD11 bounds.

## Preservation and recovery limits

- The editor never writes a file except through R3 actions, save, save-as or a confirmed overwrite. Opening, searching, navigating and closing without save do not write.
- An unsaved buffer is lost if the editor process, the desktop or the machine fails before a save. This contract does not require auto-save, swap files or crash recovery of buffers. Any such feature is a separate decision and must not write next to user files without recording it.
- After a failed or interrupted save the guarantees of R10 apply. Whether the old file content survives a power loss during save depends on AD8 durability and is not promised here.
- Undo history is per buffer and in memory only (R8). Workspace history and checkpoints are AD8 and AD18 work.
- The compatibility profile's editor (`Ed`, `FileMgr`) is unchanged and is not a fallback inside the modern profile.

## Fixture map

All fixtures are **unrun** and have no harness command yet; AD2 guest events and the AD12 shell decide how they are driven. Each fixture starts from a disposable workspace copy and records the file bytes before and after.

| Fixture | Kind | Covers | Setup and expected observation |
|---|---|---|---|
| F1 | normal | A1, R1, R18 | Workspace with nested directories and a name with spaces. Keyboard only: enter, leave, open. Listing correct; focus indicator visible at each step; root not left. |
| F2 | failure | R2 | Directory with B5 + 1 = 4097 entries. First 4096 listed and truncation notice shown. |
| F3 | normal/failure | R3, R19 | Create, rename, delete a file and a directory; delete confirmation cancelled once (file kept), then accepted. Rename onto an existing name refused or confirmed. |
| F4 | normal | A1, R4 | Open a text file: content, title, clean state; file bytes unchanged. |
| F5 | failure | R4 | File containing bytes the selected encoding classifies as binary or invalid. Not opened for editing; report shown; bytes unchanged. |
| F6 | failure | R5 | Open a missing path, a path deleted after listing, and a path without read permission (if the filesystem has permissions). Each reported; no file created. |
| F7 | failure | R6 | File of B1 + 1 = 4194305 bytes. Refused with size report. |
| F8 | normal | A1, R7 | Select by keyboard, copy, cut, paste within and between two buffers. Result bytes after save match the expected file. |
| F9 | failure | R7 | With B3 lowered below B1 in a test configuration (see B3), copy a selection larger than B3. Refused; clipboard unchanged. |
| F10 | normal | A1, R8 | Ten edits, undo ten, redo five, new edit clears redo. Saved bytes match. Undo after save marks unsaved. |
| F11 | failure | R8 | B2 + 1 = 257 edits. Oldest step dropped, report shown once, undo stops at the oldest recorded step. |
| F12 | normal | A1, R9 | Save and save-as. Confirmation names the file; unsaved mark cleared; bytes on disk match. |
| F13 | failure | R10 | Save into a read-only target, onto a full volume, with the device failing mid-write, and cancelled mid-write. Each: failure report, no success message, unsaved mark kept, buffer kept; file holds old or new content or the limit is reported. |
| F14 | failure | R11 | Modify, then delete, the file externally between open and save. Save refused with conflict choices; each choice behaves as specified. |
| F15 | normal/failure | R12, R19 | Close with unsaved edits: cancel (buffer kept), discard (after confirmation), save. Close where save fails keeps the buffer open. |
| F16 | normal/failure | R13 | Find present and absent text; go to existing and nonexistent line. |
| F17 | normal | A2, R14 | Workspace search for a literal in two files, including one with a space in its name. Activating each result opens the exact line. |
| F18 | failure | R14, R20 | Search cancelled mid-run, and a search exceeding B6. List marked cancelled or truncated; binary file skipped or marked. |
| F19 | normal | A2, R15, R16 | Program with a compile error and a warning in two files. Each diagnostic opens its line; "go to last diagnostic" opens the most recent. |
| F20 | failure | R15, R17 | Diagnostic without location; location in a deleted file; location past the last line; file edited so the line moved; location naming a path outside the workspace; location text containing shell metacharacters. Each reported as specified; nothing runs; nothing outside the workspace opens. |
| F21 | normal | A3, R18, R19 | Full F1, F4, F8, F12, F17 and F19 sequence with no pointer device attached. |
| F22 | normal | A3, R21 | F21 with networking absent and the agent placeholder failing. All steps still pass. |
| F23 | failure | R20 | Slow open and save (throttled device or large file under B1). Progress appears after B7; cancel works. |
| F24 | failure | R6 | Buffer of B1 - 10 = 4194294 bytes. Paste 11 bytes: refused, buffer, cursor, selection, clipboard and undo count unchanged. Paste 10 bytes: accepted, buffer exactly B1. Type one character: refused the same way. Then undo the 10-byte paste, make a one-byte edit and check that redo is no longer available (R8), so no redo can bring back a state that does not fit. |
| F25 | failure | R8, R22 | Buffer of B1 bytes. Replace the whole content three times (3 x 8388608 = 25165824 bytes of record, over B2's 16777216). After the third, the oldest step is dropped with one report; undo restores the second and third replacements only. |
| F26 | failure | R22 | Open B4 = 16 small files, then a 17th. The 17th is refused with a report; the 16 open buffers, their content and unsaved marks are unchanged. |
| F27 | normal/failure | R22, R8, R10 | The ordered sequence below: acceptance below B8, a drop that makes an edit fit, refusals at the crossing with unchanged state, an open exactly at B8, and a save through the reserved staging copy. |

F27 sequence, with the charge model above, both lists empty, and T the total charged against B8 = 67108864 bytes. "Unchanged state" means buffer content, cursor, selection, clipboard, unsaved marks, and the undo and redo history of every buffer, compared before and after.

1. Start the editor. The reservations give T = 4194304 + 4194304 + 10240000 = 18628608.
2. Open A, a 4194304-byte file: T = 22822912. Replace all of A twice with different 4194304-byte content (8388608 each): A's history reaches B2 = 16777216 exactly, with no drop; T = 39600128.
3. Open B, the same size, and repeat step 2 on it: T = 60571648.
4. Open C, a 4194304-byte file: accepted below B8, T = 64765952, which is 2342912 below B8.
5. In C, replace one 1048576-byte range with different bytes (record 2097152): accepted without a drop, T = 66863104, which is 245760 below B8.
6. In C, replace a second 1048576-byte range (record 2097152). Without a drop T would be 68960256 > B8; dropping C's oldest step makes it fit. Accepted, with one R8 drop report; C keeps one 2097152-byte step and T stays 66863104.
7. Select 100 bytes in C and copy them. Then replace all of C (record 8388608). Even after dropping C's only step, T would be 66863104 - 2097152 + 8388608 = 73154560 > B8. Refused with a report, and the state is unchanged: C still holds its step from step 6.
8. Open D, a 245761-byte file: T would be 67108865 > B8. Refused; no step of A, B or C is dropped, and the state is unchanged.
9. Open D, a 245760-byte file: accepted, T = 67108864 = B8.
10. Type one character in D (one content byte and a one-byte step): T would be 67108866. D has no step to drop, so it is refused and the state is unchanged.
11. Save C: it succeeds through the reserved staging copy, the file bytes equal C's buffer, and T stays 67108864.
12. Undo in C restores the range replaced in step 6; redo applies it again. T stays 67108864 throughout.

Coverage check: every requirement R1 to R22 appears in at least one fixture, and every requirement with a failure clause (R2 to R8, R10 to R15, R17, R19, R20, R22) has a failure fixture. Each bound has a fixture at or across its edge: B1 (F7, F24), B2 (F11, F25), B3 (F9), B4 (F26), B5 (F2), B6 (F18), B7 (F23) and B8 (F27). A4 is satisfied by the evidence record of the implementation task, not by a fixture. A5 is satisfied by running F1 to F27 on the phase 9 process boundary.

## Prerequisites and evidence checklist

The implementation and every fixture wait for the following. A preparation document or an open PR does not satisfy an item; each needs its accepted, merged outcome on `main`.

- [ ] #50 (AD12 shell) merged: shared widgets, focus model, dialogs, clipboard scope and the window/launch interface the editor uses.
- [ ] #46 (AD10 files) merged: workspace file operations (list, create, copy, move, rename, delete, directories) and their error reports.
- [ ] #47 (AD10 text) merged: text-encoding and binary-file rules, and the `grep` result format with its location convention.
- [ ] AD5 accepted: application language, executable format and ABI.
- [ ] AD6 accepted: protected process service, so the editor runs on the phase 9 boundary (A5).
- [ ] AD8 accepted: writable filesystem, write confirmation, replace semantics and change detection (R10, R11), permissions if any.
- [ ] AD11 accepted: display, input focus, text rendering and keyboard navigation.
- [ ] Compiler diagnostic location convention agreed between the selected compiler(s) and the #47 search (line base, column unit, path form).
- [ ] AD2 guest events (or its successor) able to drive keys and report editor state for the fixtures.
- [ ] Measured values replace or justify B1 to B8.
- [ ] F1 to F27 run, with the source revision, image identity, logs and outcome per fixture recorded as A4 requires.

## Validation of this preparation

This change adds only this file. Checks run on it: UTF-8 without byte-order mark, LF line endings, no trailing whitespace, relative links resolving to existing files, every cited `extracted/TempleOS/` path and line range present in the original tree, unique requirement, bound and fixture IDs, the coverage check above, and the arithmetic of the bounds table. No Rust, kernel, script, Cargo or shared-document file changed, so no build or VM gate applies. No VM, QEMU or reference machine was started.

Status: dependency-wait on #50, #46, #47 and the services above; #52 stays open, and this preparation uses `Refs #52`.
