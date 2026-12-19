# AD12 editor and file dialogs

The modern editor (#52, GUI15 #366) uses the [shared widgets](AD12-Shell.md#shared-widgets), [modal children](AD11-Windows.md#transient-windows-gui13) and [file service](AD7-Services.md). The 640 by 400 window shows the path, a star for unsaved text, line and column above the full-width text area, and status below. The status also goes to the kernel log.

## The application

Launching Edit without a path opens the current directory in Open. A directory argument starts there. A file argument opens at its first line or at the supplied location. Only a launch argument can open a missing file as an empty buffer. Ctrl+S creates it on disk. Cancelling the initial dialog leaves Ctrl+O available.

| Input | Effect |
|---|---|
| Ctrl+O | Open a file. Use Up and Down, then Enter, or click a row. A trailing slash marks a directory. Tab reaches the path field. |
| Ctrl+Shift+S | Save As. Type a name and press Enter, or choose a row. An existing file requires an explicit Replace. |
| Tab or Shift+Tab in a dialog | Cycle through enabled controls. Enter activates the focused choice. Esc and the child close button cancel. |
| Printable keys, Enter, Backspace, arrows | Edit and move; Shift with an arrow selects; a left press and a drag select with the pointer |
| Ctrl+Left, Ctrl+Right, Ctrl+Up, Ctrl+Down | The line's start and end, a page up and down (the keyboard decoder of AD11 has no Home, End or page keys) |
| Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Select all, copy, cut and paste through the clipboard calls; a cut deletes only after its copy succeeded |
| Tab | Types one tab byte over the selection, like a printable key. Shift+Tab does nothing in the text. |
| Ctrl+Z | Undoes the last change; a run of typed bytes is one change, up to 256 changes are kept |
| Ctrl+Y or Ctrl+Shift+Z | Redoes the last undone change. Any new change clears redo. |
| Ctrl+F | Opens the find bar, or focuses its Find field. See [below](#find-replace-redo-and-tab-gui35). |
| Ctrl+Shift+F, Ctrl+P | Search saved project text or quick-open by relative path. Enter runs the search, Up and Down select a row, Enter opens it and Esc cancels. |
| Ctrl+S | Save the current file. |
| Ctrl+G | Follow the location at the start of the current line. |
| Wheel | Scroll the list or text by three rows without moving the selection or cursor. |
| Esc, Super+W, Alt+F4 or the parent close button | Request exit. Esc first closes an open find bar. |
| Alt+Shift+arrow | Resize the focused window. |

Open and Save As start in the current file's directory. The shell's AD9 join resolves absolute and relative paths, repeated separators, dot and parent components. Type a trailing slash to browse a directory. The service checks confinement, eight components, 37 bytes per component and 75 bytes for the whole service name. The dialog lists directories first, then files, in byte order within each group.

Opening a file, following a location or quitting with dirty text offers Save, Discard and Cancel. Cancel has initial focus. Discard permits only that action. A failed open leaves the old buffer in place. Save continues only after success. Repeating a close request cancels the child. A message box reports service errors.

Save compares the disk bytes with the loaded or last saved copy, including absence. A difference asks before replacing ([GUI71](#drafts-and-recovery-gui71)). Save As asks before replacing an existing file and follows the recovery check for the same path even if the file is missing. Both keep the exact target snapshot taken before the question. [Call 60](AD7-Services.md#conditional-file-changes) compares that snapshot under the publication lock. A competing change refuses the save, keeps the buffer unsaved and reports `target changed` so the next Save can ask about the new version. Cancel never publishes a change.

## Find, replace, redo and tab (GUI35)

Ctrl+F opens a bar between the text and the status line with a Find field and a Replace field, each up to 256 printable bytes. Tab and Shift+Tab switch between the fields. A press in a field or in the text gives it the keys, and the bar stays open. Ctrl+Z, Ctrl+Y, Ctrl+S, Ctrl+Shift+S, Ctrl+O and Ctrl+G act on the editor from the bar. Esc closes the bar. A resize lays out the text and the bar again. A dialog opened from the bar returns the keys to the same field.

- Enter in Find selects the next match after the selection or the cursor, wrapping to the start. The status shows `found line:col` of the match.
- Enter in Replace replaces every match, left to right without overlap, as one undo record. The status shows `replaced N`. Ctrl+Z restores the text and the selection, and Ctrl+Y replaces again.
- An empty pattern, no match, a pattern of control bytes or partial UTF-8, a replacement equal to the pattern, or a result over 64 KiB changes nothing. The status shows `find:` or `replace:` with `empty pattern`, `no match`, `invalid pattern`, `no change` or `no room`, followed by the pattern. Replace stops building its result once it passes 64 KiB.
- A match must start and end on character boundaries. A pattern never matches part of a UTF-8 character.

Undo moves a change to the redo list, and redo moves it back with the cursor after it. Any new change, typed, cut, pasted or replaced, clears the redo list. Ctrl+Y then reports `nothing to redo`. The unsaved marker follows undo and redo exactly while the saved state can still be reached.

Tab types one byte 0x09, replacing any selection, and joins the run of typed bytes for undo. At the 64 KiB bound it changes nothing.

## Project search and Rust highlighting (GUI69)

The project is the first directory of the current file or, with no file, of the starting directory. A file at the service root has no project. The editor lists that project recursively through the file service under the caller's existing grants. Ctrl+Shift+F reports the first literal match per line with its one-based line and byte column. Ctrl+P matches any part of the relative path and accepts an empty query to list files. Both are case-sensitive.

Editing the query or switching modes drops both pending work and the selected result. Esc cancels between directory or file reads and leaves the buffer and cursor alone. Each result retains the file bytes from the search. After any unsaved changes prompt, Editor compares a fresh read with those bytes and loads that same read. A missing or changed file cannot open at an obsolete location. Repeat the search to see new locations.

The scan packs up to 128 pending paths into one vector and schedules at most 256 entries below the project root, including directories and misses. It retains up to 256 result rows and 1 MiB of file bytes. A partial count means the scan omitted entries because of those limits, a read failure or a file over 64 KiB.

In .rs files the editor colours common Rust keywords, numbers, strings, character literals and line comments as it draws each line. It does not parse multiline tokens. Token colours follow the theme and selected text uses the normal foreground. Highlighting leaves the source, undo history and saved bytes intact.

## Drafts and recovery (GUI71)

Edit keeps unsaved text in a draft beside the saved file. A draft never replaces the saved file. Only an explicit Save writes the file, also after Restore. A draft write names only the draft, so a failed one cannot truncate the file.

Installed Edit uses the file-service directory `EditDrafts`. [Call 59, operation 6](AD7-Services.md#files-workspace-operations-gui31) creates it together with `Format` containing exactly `Eve Edit drafts v1`. Edit refuses an existing directory with a missing or different marker. A guard failure on an installed disk never falls back to a root file. Try Eve uses the legacy location when guarded directory creation reports `E_NOSYS`. Confined editors cannot access the service root and run without autosave.

Each installed draft uses `EditDrafts/EditDraft-hh.TXT`, where `hh` is the low byte of the absolute path's FNV-1a hash in lowercase hexadecimal. The 256 possible names bound concurrent creation without a count-then-create race. A colliding path keeps the occupied slot and disables autosave for the newcomer. Legacy `EditDraft-<16 lowercase hex digits>.TXT` files at the root are checked first and recovered in place. Edit never moves one during recovery. The version 1 encoding remains four lines (`edit-draft 1`, `path`, `base`, `text`) followed by the text. The header records the absolute path, the base length and hash or `-`, and the text length and hash. Paths are at most 76 bytes and text at most 64 KiB.

| Event | Effect |
|---|---|
| Unsaved text, then 2 s without input, or 10 s of continuous input | Edit checks monotonic uptime while processing input and caps the idle wait at the remaining deadline. Opening a dialog keeps the same deadline. While the dialog waits, Edit can still save a draft of the underlying document. Autosave writes the draft with conditional call 60 and logs `draft <path> <bytes> bytes`. A competing draft turns autosave off for the file. |
| A new draft while drive C has less free space than twice the draft and 1 MiB | Refused before writing: `draft not saved: low space; <path> unchanged`. Rewriting an existing draft is not refused this way. |
| Autosave fails, for example on a full drive | The status reads `draft not saved: io-error; <path> unchanged`. The window title starts with `(draft not saved)` until a draft is written or removed or Save succeeds. The next change tries again. `E_RIGHTS` turns autosave off. An old draft stays as it was. |
| Save fails with `E_IO` while this editor's draft exists | The last committed draft stays intact. Free space and retry Save. Only a successful Save removes the draft. |
| Save succeeds, or the text is left by Save, Discard, Esc, close or opening another file | Edit removes its own draft if the draft still holds what it wrote. An already absent draft counts as removed. If another writer changed it, Edit keeps the competing draft and reports that outcome before closing or changing documents. Cancel keeps text and draft. Unmodified text that redo can still change, such as a restored draft undone back to the file, keeps the draft. |
| A crash or `cancel` ends Edit | The draft stays. |
| Opening a file with a draft that differs from it | `Recover draft` names the first differing line and column and whether the file is unchanged or changed since the draft, or says that the file no longer exists. Cancel has focus. Restore loads changed text as one unsaved change, so Ctrl+Z shows the file and Ctrl+Y the draft again. Restoring an empty draft when the file is missing marks the file for creation. There is no text change to undo. After a Restore over a changed or missing file, Save asks in `File changed` until it succeeds. Further drafts use `base -` because no saved version is trusted, so another crash cannot clear the warning. Discard removes the draft. Cancel keeps it and turns autosave off while the file stays open. |
| A draft equal to the file | Removed without a question. |
| Autosave is off | The window title starts with `(autosave off)` while Edit keeps another draft or lacks permission to write drafts. The mark stays visible after typing changes the status line. |
| An unreadable draft | Shared slots stay occupied with autosave off. Only a decoded matching path proves ownership. For a legacy draft whose bytes can be read but cannot be decoded, `Draft unreadable` offers Discard. Cancel keeps it. Failed reads never offer deletion. |
| A draft whose path line names another file | A name collision. Edit leaves it alone and turns autosave off for this file. |
| Save after another writer changed or removed the file | `File changed` asks before replacing, with Cancel focused. Replace writes only if the file still holds the version the question saw. |
| Two editors on one file | The second sees the first's draft at opening. While idle with unsaved text and a successful draft, Edit checks the draft every ten seconds. It recreates a missing draft and disables autosave if the bytes changed. If typing beats the idle check, a failed replacement followed by confirmed absence gets one conditional create attempt. Another writer that reclaims the name wins. A crash before the next check can still lose recovery. |
| A file renamed or deleted while it has a draft | The draft keeps the old name. Launching Edit with the old path as an argument offers it as missing. The Open dialog requires an existing file. Restore and Save create the file again. |

Restore checks the offered draft bytes again after the prompt. If they changed or became unreadable, Edit asks the user to reopen. A new autosave expects absence. Replacement and cleanup expect the exact encoded draft last accepted or written, including its header. A competing draft stays untouched and turns autosave off. A successful document save and its subsequent draft cleanup are separate conditional changes. If cleanup fails, the save still stands and the status reports the failure.

When a draft lookup reports absence, Edit checks the complete parent listing. A folder at the name stays untouched. A failed lookup or oversized occupant remains unverified. Neither counts as successful cleanup. The conditional create checks absence again under the disk lock.

Edit remembers a conflict detected before Close or Open even after typing replaces the status. Save and Discard both report the kept draft before leaving. If Edit cannot create, draw or close the cleanup notice, the old document stays open with the message in its status line. A user can acknowledge or dismiss a working notice. Choosing Cancel at the initial recovery prompt keeps the draft by choice and does not trigger a competing-writer notice.

This also applies when Ctrl+S first detects the conflict during cleanup. Edit keeps the warning pending across subsequent edits. The cleanup notice needs at least 344 by 152 logical pixels to show the warning. Esc or Close on the smaller enlargement prompt leaves the document open with the warning in its status line.

On opening or resizing the notice, Edit waits for a successful surface copy and drains input queued during that draw before accepting a fresh reply. A resize invalidates the copy and any pending reply in the same batch, even when the reply came first. Edit tracks pointer presses throughout the drain, so a held button must be released before another press can acknowledge the warning. The [window service](AD11-Windows.md) composites separately. Edit cannot tell whether the compositor has displayed the copied pixels before the next input arrives.

If an idle check cannot read the draft, Edit retains the last verified bytes. The next edit still compares those bytes under the disk lock, so a recovered service can accept an unchanged draft or protect a competing one. Verifying the same bytes or successfully writing the draft clears the retry warning and leaves any newer status alone.

The condition protects content. Two editors can accept the same draft. Removing identical bytes may leave the other editor without a recovery copy until its next idle check. A later independent write can still replace a completed save.

Guarded directory creation (call 59, operation 6) checks the contiguous run needed for the parent move and the new child and marker under the disk lock. [Call 60](AD7-Services.md#conditional-file-changes) checks individual draft writes and deletion. A capacity refusal leaves saved and draft bytes intact and C writable.

### Orphan drafts

Press Ctrl+Shift+D in Edit to list recoverable drafts for missing documents. The list leaves the open document alone. Use Up and Down or click a row, Enter to review removal, N for the next 16 entries and Esc to close. Cancel has initial focus. The list reads one candidate at a time and retains exact bytes for one page. Invalid names, unsupported versions, damaged text, mismatched document paths and unavailable entries do not qualify for deletion.

After confirmation Edit verifies the store again and checks the saved path again. A reappearing file, folder or inconclusive check prevents removal. Call 60 compares the exact listed draft bytes under lock before deleting. The saved-path lookup precedes that call. It cannot prevent a different application from recreating the document after the lookup. No orphan is deleted automatically.

## Source locations

`desktop::edit::location` reads the location at the start of a line, after leading blanks and an optional `--> `:

| Producer | Form | Example |
|---|---|---|
| `grep -n` (AD10 text commands, [AD10-Text-Contract.md](AD10-Text-Contract.md)) with a file operand | `path:line:text` | `b.txt:3:line 3`, `tree/sub/b space.txt:2:hit B` |
| A compiler's diagnostic, an AD7 diagnostic's location | `path:line:column: text` | `src/main.rs:4:5: error: ...` |
| rustc's location line | `--> path:line:column` | ` --> /w/b.txt:7:5` |

The path ends at the first colon, as no name of the file service holds one; the line is 1 to 9 digits and not 0. A line without that form (`error[E0425]: ...`, or `grep -n` on one file, which prints no path) is `no location`. When a `grep -n` match's own text starts with digits and a colon, those digits are read as a column; the line is still right. Search results and diagnostics are opened as ordinary files: the shell's redirection saves them (`grep -rn x . > hits.txt`), and Ctrl+G on a line opens its file at its line. A relative path is resolved against the directory of the file that holds it, while `grep` and compilers print paths relative to the directory they ran in: the two agree when the results are saved in that directory, as above. Results saved elsewhere (`grep -rn x /w > /out.txt` prints `/w/...`, absolute) or relative paths from another directory resolve differently, and a wrong one is `cannot open <path>: not-found`. A location's path and text are data: nothing runs them, and they are drawn with the 8x8 font byte for byte.

## Scenario

The `--drafts` scenario starts from a fresh installation. At each scale it prepares an installed copy with a full one-block Files directory. A separate copy has 2 MiB of isolated free blocks. Edit must refuse creation of the draft directory there and leave the saved bytes intact. The supervisor then replaces an unrelated file on the same mount. On the ordinary copy, Edit autosaves and is interrupted. The next boot restores that draft and reopens a legacy copy. During orphan cleanup the supervisor restores the original document and later replaces the draft during confirmation. Both changes prevent deletion. The test also checks cancellation, confirmed removal from each location and preservation of corrupt and oversized entries.

On separate copies the supervisor cuts power after journal data flush and after commit header flush. Reboots check absence before commit and a complete marker after replay. The same controls cover malformed requests, a substituted unmarked folder, occupied names and a losing creator. A damaged draft for `/w/a.txt` shares slot `91` with `/w/56.txt`. Typing, waiting through autosave and saving the latter must preserve the damaged bytes. A separate unreadable legacy draft can still be discarded.

`test_ad12_editor.py` installs on a QEMU NVMe image and boots the modern profile without networking at 1280x800 and 1920x1080. At each scale the find boot, after the recovery boot below, launches Edit on f.txt, `cat dog cat` and `bird cat`. The host opens the find bar and presses Enter with an empty pattern, then searches and replaces `zzz` without a match. It shrinks the window and cancels Open with the bar open. It finds `cat` at 1:1 and 1:9 and replaces all three with `cow`, capturing the bar. Undo, redo and undo restore the text. After Open is cancelled, the keys typed next go to the bar's field, not to the text. After Esc it types a tab at the line start, and Ctrl+Y reports nothing to redo. Undo and Ctrl+Shift+Z bring the tab back, and Shift+Tab types nothing. Save As to the existing g.txt is refused once with the default Cancel and then replaced. The supervisor checks that f.txt is unchanged and g.txt holds the tab and the original text.

In a second boot at each scale the supervisor first launches Edit on a.txt. The host shrinks Open and Save As while idle, typing part of each filename before the resize and the rest afterward. It captures the resized Save As dialog and shrinks the confirmation with Replace focused. Enter must still replace the unchanged empty file named ok.

While two subsequent Replace prompts are open, launcher requests tell the supervisor to write competing bytes to change and delete gone. Both confirmations must fail. Save in the unsaved prompt then writes the preserved draft to ok. The supervisor checks all four paths. The host checks focus, child closure and clean editor shutdown.

In a third boot at each scale the supervisor prepares project w and starts the selected launcher entry.

1. Refuse oversized Big.TXT, dismiss the error, reopen the picker and navigate into w. Capture Open.
2. Open a.txt, copy alpha, paste, undo a typed exclamation mark and save 22 bytes. Follow hits.txt and build.txt to b.txt at 3:1 and 7:5 respectively.
3. Type x and cut the following space. Cancel a dirty Open, request close with Super+W, click in the parent and type z. Capture the prompt. Alt+F4 closes only that child.
4. Fail Save As under a missing directory, decline replacement of b.txt and create copy.txt. Type y at the restored cursor and explicitly replace the copy. Type q, cancel Alt+F4, click the parent close button and select Discard.
5. Verify all three files byte for byte. The copy contains linexy7 on line seven. Check a stale file read, a child destroyed with its parent and a rejected stale parent.
6. Launch Edit hits.txt:2 in /w. Follow the result, resize to 616 by 376 and check the idle halt, final screen hash and text colours. The supervisor logs the hash until the run ends, so the screen dumped at the timeout must equal one of the last four logged hashes (#749).

At each scale the project boot confines Editor to /w and places a matching file in the sibling Edit project. Only the two matches in /w appear. The test switches modes in both directions, selects the second match in src/main.rs, saves its 64 KiB of CRLF text and checks every byte. The supervisor shifts a result in first.rs before Enter. Editor refuses the stale row and quick-opens both files by path.

The recovery boot runs first at each scale. Edit opens r.txt and the host types X. The supervisor removes that draft to simulate another editor discarding it, verifies the idle editor recreated the same bytes, cancels Edit, changes the file and reopens it. The host captures `Recover draft`, restores, compares with Ctrl+Z and Ctrl+Y and saves through `File changed`, since the file changed after the draft. The supervisor checks the saved bytes and that no draft is left. The file then changes outside, and the host captures `File changed`. Cancel leaves the external bytes. The supervisor changes them again without changing their length while Replace waits. The stale Save fails. A fresh confirmation succeeds. Two further crashes discard one draft and keep the next. Text typed after Cancel writes no draft, and the kept draft survives a Discard of the text. Another editor restores the kept draft, undoes it and closes without a prompt, and the draft survives. Then Edit opens a 65,500-byte file and drafts a typed `!`. The supervisor fills drive C with 4 MiB and then 64 KiB files, so no run of 128 free blocks is left. The host types another key and opens `Unsaved changes`. The next draft fails with `io-error`. The host checks the parent status pixels while the dialog is still open, and the supervisor checks that the file and the old draft are unchanged. Save fails too. The supervisor verifies both files again, frees space and checks that a second Save succeeds and removes the draft. It fills the drive again to exercise the new draft refusal. Once space is available, typing resumes autosave and Save writes 65,504 bytes.

The supervisor reinstates the first draft over changed text. The host restores, replaces the buffer with `Q` and keeps sending Left for over ten seconds. The supervisor interrupts Edit without an idle pause. After reopening and restoring again, cancelling Replace preserves the external bytes and the new draft. The supervisor deletes the file and launches Edit with its path. Cancelling Replace leaves it missing. The supervisor creates an empty file during the next Replace. Confirming cannot overwrite that file, and the draft stays intact. After the supervisor removes that file, the host replaces the buffer with `R`, waits for another autosave and interrupts Edit again. Restore still requires confirmation. Accepting Replace creates the file containing `R` and removes the draft.

The host then selects all, deletes the text and immediately opens `Unsaved changes`. Edit commits the empty draft while the dialog waits. The supervisor interrupts Edit with the dialog open, checks that the saved file still contains `R` and removes the file. After Restore, typing `x` and undoing it each produce a draft. The empty buffer still needs a file. Cancelling Replace in Save As to the same path and interrupting Edit leave the file absent and the empty draft intact. Restoring again and accepting the same Replace creates a zero-byte file and removes the draft. The supervisor then replaces an offered draft while the recovery dialog is open. Edit refuses the stale Restore and leaves the replacement intact. Two more writers change the offered draft before Discard and the restored draft before autosave. Both replacements survive closing Edit. Next the supervisor replaces a draft while Save waits. The document save succeeds, cleanup reports the conflict, and the replacement draft stays intact.

The supervisor removes a draft immediately before typing and again before Save. The first removal triggers one conditional create. After the second, Save succeeds and the next keystroke still produces a draft. The supervisor then replaces a draft during `Unsaved changes` on close with Save and on Open with Discard. In each case Edit waits for acknowledgement of `Competing draft kept` before leaving. The supervisor verifies both documents and the competing draft.

The recovery boot also checks conflicts detected before Close with Discard and before Open with Save. The host acknowledges each notice before the editor exits or loads the next file. The supervisor replaces the draft with a directory before Discard and before typing, then uses an oversized file to force a failed read. All three occupants survive.

In two more sessions the supervisor replaces the draft just before Ctrl+S. After further typing, the host acknowledges the conflict on Close with Discard and on Open with Save. The supervisor checks the competing draft and the saved bytes in each case. It then holds all 16 file slots through three separate idle checks. After the first release Edit verifies the unchanged draft. After the second release the next edit updates the draft. The host checks that both successes clear the retry warning. After the third release the supervisor replaces the draft and Edit keeps the replacement.

The supervisor adds a directory with 129 files. The test cancels an active scan and presses Enter in the document, then undoes that edit. It types a draft, replaces another active query and checks for a partial count with zero matches. The supervisor verifies the saved draft. Host tests also cover a 4,000-entry listing, a sparse search at the scheduling limit and token contrast across all themes and accents.

## Tests

`cargo test -p klib --lib edit`: locations of `grep -n` results with spaces, compiler and rustc diagnostics, and lines that are none (a zero or too long line number, no path, a drive letter); typing, line feeds, Backspace across lines, the length bound, filtered pastes; Up and Down keeping the column, the line's ends and pages, `goto` cut to the text; selection with the keyboard, copy, cut deleted by the owner, paste, typing over a selection, arrows collapsing it; undo of typed runs, of cuts with the selection restored, the bound of 256 records and the modified state across saves and undos; redo after undo, at the saved depth, cleared by a new change and across all 256 records; a typed tab in an empty buffer, at the end, over a selection and at the bound; find wrapping, on character boundaries and on a 64 KiB line; replace-all as one record, without overlap, and its refusals leaving text, cursor, undo and redo unchanged; pointer placement, dragging, a press that began outside, extreme positions, scrolling of lines and columns; the drawn selection, cursor, gutter numbers and focus outline, and extreme rectangles that draw nothing; drafts that round-trip, every truncated prefix refused, extra bytes torn, a flipped byte corrupt, oversize text, bad headers and paths, top-level draft names, the first difference and whether the file is unchanged, changed or missing, and a restore that is one change undone to the file.

## Limitations

- Files are at most 64 KiB (`TEXT_MAX`), below the file service's 4 MiB; a larger file is refused, never cut. That bound keeps a file within 65,537 lines, which the five-digit line-number gutter shows; `desktop::edit` itself does not bound the line count.
- Text is bytes: a byte shows as its 8x8 glyph, a tab as one cell, and columns count bytes, in the status line and in a location alike; rustc counts characters, so a location's column past a multi-byte character lands earlier on the line. The cursor never rests inside a UTF-8 sequence: moves, Backspace and columns step over a character whole, and a stray continuation byte joins the character before it. Typing and pasting keep printable ASCII, tab, line feed and bytes from 0x80; other control bytes are dropped, carriage returns included.
- Up on the first line and Down on the last keep the cursor on that line. A failed allocation ends the application (the SDK's allocator returns null, which Rust's `alloc` treats as fatal), as for `ui::TextField`; the file on the disk is unchanged until a save completes.
- Find is case-sensitive and searches forward only. Patterns are literal bytes. The editor has no removal or renaming.
- Locations open as files: results are saved with the shell's redirection first. Compiler diagnostics come from text files: AD17's local `build` prints rustc's in this form relative to the project ([AD17-Build.md](AD17-Build.md)), so its output saved in the project (`build App 1 > build.txt`) opens at each location. A `grep -n` over one file prints no path and has no location.
- Each directory entry takes a separate allocation. Undo and redo keep at most 256 changes together, counted by change and not by bytes. A change keeps the bytes it removed and added, up to 64 KiB each, so 256 whole-file replacements can hold about 32 MiB. Large listings, whole-file pastes and many whole-file replacements can exhaust application memory.
- The host tests alone cover find and replace in an empty buffer, on a 64 KiB line and at the 64 KiB bound. The QEMU boot covers the small file.
- A window 140 pixels wide or narrower leaves the find bar's fields without width. They then take no pointer presses and keep their text. A focused field still draws its one-pixel cursor, which falls outside the window.
- The keyboard decoder has no Delete key. Backspace deletes. Host tests cover drag selection.
