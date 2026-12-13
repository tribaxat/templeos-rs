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
| Ctrl+Z | Undoes the last change; a run of typed bytes is one change, up to 256 changes are kept |
| Ctrl+S | Save the current file. |
| Ctrl+G | Follow the location at the start of the current line. |
| Wheel | Scroll the list or text by three rows without moving the selection or cursor. |
| Esc, Super+W, Alt+F4 or the parent close button | Request exit. |
| Alt+Shift+arrow | Resize the focused window. |

Open and Save As start in the current file's directory. The shell's AD9 join resolves absolute and relative paths, repeated separators, dot and parent components. Type a trailing slash to browse a directory. The service checks confinement, eight components, 37 bytes per component and 75 bytes for the whole service name. The dialog lists directories first, then files, in byte order within each group.

Opening a file, following a location or quitting with dirty text offers Save, Discard and Cancel. Cancel has initial focus. Discard permits only that action. A failed open leaves the old buffer in place. Save continues only after success. Repeating a close request cancels the child. A message box reports service errors.

Save compares the current disk bytes with the loaded or saved copy, including absence for a new path. Save As keeps a read handle across Replace and checks it again before writing. A stale read fails. An empty handle can report end of file before the service checks its identity, so Edit reopens the same path and requires an existing empty file. This cannot distinguish two empty files. Both operations submit one file to atomic call 40 and update the path and saved state only on success. The check and write are separate calls. The last writer wins if another write intervenes.

## Source locations

`klib::edit::location` reads the location at the start of a line, after leading blanks and an optional `--> `:

| Producer | Form | Example |
|---|---|---|
| `grep -n` (AD10 text commands, [AD10-Text-Contract.md](AD10-Text-Contract.md)) with a file operand | `path:line:text` | `b.txt:3:line 3`, `tree/sub/b space.txt:2:hit B` |
| A compiler's diagnostic, an AD7 diagnostic's location | `path:line:column: text` | `src/main.rs:4:5: error: ...` |
| rustc's location line | `--> path:line:column` | ` --> /w/b.txt:7:5` |

The path ends at the first colon, as no name of the file service holds one; the line is 1 to 9 digits and not 0. A line without that form (`error[E0425]: ...`, or `grep -n` on one file, which prints no path) is `no location`. When a `grep -n` match's own text starts with digits and a colon, those digits are read as a column; the line is still right. Search results and diagnostics are opened as ordinary files: the shell's redirection saves them (`grep -rn x . > hits.txt`), and Ctrl+G on a line opens its file at its line. A relative path is resolved against the directory of the file that holds it, while `grep` and compilers print paths relative to the directory they ran in: the two agree when the results are saved in that directory, as above. Results saved elsewhere (`grep -rn x /w > /out.txt` prints `/w/...`, absolute) or relative paths from another directory resolve differently, and a wrong one is `cannot open <path>: not-found`. A location's path and text are data: nothing runs them, and they are drawn with the 8x8 font byte for byte.

## Scenario

`test_ad12_editor.py` installs on a QEMU NVMe image and boots the modern profile without networking at 1280x800 and 1920x1080. At each scale the supervisor first launches Edit on a.txt. The host shrinks Open and Save As while idle, typing part of each filename before the resize and the rest afterward. It captures the resized Save As dialog and shrinks the confirmation with Replace focused. Enter must still replace the unchanged empty file named ok.

While two subsequent Replace prompts are open, launcher requests tell the supervisor to write competing bytes to change and delete gone. Both confirmations must fail. Save in the unsaved prompt then writes the preserved draft to ok. The supervisor checks all four paths. The host checks focus, child closure and clean editor shutdown.

In a separate boot at each scale the supervisor prepares project w and starts the selected launcher entry.

1. Refuse oversized Big.TXT, dismiss the error, reopen the picker and navigate into w. Capture Open.
2. Open a.txt, copy alpha, paste, undo a typed exclamation mark and save 22 bytes. Follow hits.txt and build.txt to b.txt at 3:1 and 7:5 respectively.
3. Type x and cut the following space. Cancel a dirty Open, request close with Super+W, click in the parent and type z. Capture the prompt. Alt+F4 closes only that child.
4. Fail Save As under a missing directory, decline replacement of b.txt and create copy.txt. Type y at the restored cursor and explicitly replace the copy. Type q, cancel Alt+F4, click the parent close button and select Discard.
5. Verify all three files byte for byte. The copy contains linexy7 on line seven. Check a stale file read, a child destroyed with its parent and a rejected stale parent.
6. Launch Edit hits.txt:2 in /w. Follow the result, resize to 616 by 376 and check the idle halt, final screen hash and text colours.

## Tests

`cargo test -p klib --lib edit`: locations of `grep -n` results with spaces, compiler and rustc diagnostics, and lines that are none (a zero or too long line number, no path, a drive letter); typing, line feeds, Backspace across lines, the length bound, filtered pastes; Up and Down keeping the column, the line's ends and pages, `goto` cut to the text; selection with the keyboard, copy, cut deleted by the owner, paste, typing over a selection, arrows collapsing it; undo of typed runs, of cuts with the selection restored, the bound of 256 records and the modified state across saves and undos; pointer placement, dragging, a press that began outside, extreme positions, scrolling of lines and columns; the drawn selection, cursor, gutter numbers and focus outline, and extreme rectangles that draw nothing.

## Limitations

- Files are at most 64 KiB (`TEXT_MAX`), below the file service's 4 MiB; a larger file is refused, never cut. That bound keeps a file within 65,537 lines, which the five-digit line-number gutter shows; `klib::edit` itself does not bound the line count.
- Text is bytes: a byte shows as its 8x8 glyph, a tab as one cell, and columns count bytes, in the status line and in a location alike; rustc counts characters, so a location's column past a multi-byte character lands earlier on the line. The cursor never rests inside a UTF-8 sequence: moves, Backspace and columns step over a character whole, and a stray continuation byte joins the character before it. Typing and pasting keep printable ASCII, tab, line feed and bytes from 0x80; other control bytes are dropped, carriage returns included.
- Up on the first line and Down on the last keep the cursor on that line. A failed allocation ends the application (the SDK's allocator returns null, which Rust's `alloc` treats as fatal), as for `ui::TextField`; the file on the disk is unchanged until a save completes.
- A tab can be pasted. The editor has no redo, search, removal or renaming.
- Locations open as files: results are saved with the shell's redirection first. Compiler diagnostics come from text files: AD17's local `build` prints rustc's in this form relative to the project ([AD17-Build.md](AD17-Build.md)), so its output saved in the project (`build App 1 > build.txt`) opens at each location. A `grep -n` over one file prints no path and has no location.
- Each directory entry takes a separate allocation. Undo keeps at most 256 changes. Large listings and whole-file pastes can exhaust application memory.
- The keyboard decoder has no Delete key. Backspace deletes. Host tests cover drag selection.
