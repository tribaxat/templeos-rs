# AD12: editor and file browser

Status: issue #52 (`AD12-editor`). Implemented and tested: the editor model `klib::edit` on the host, and the editor and file browser application `tools/apps/edit.rs` in QEMU boots of the modern profile, checked by `tools/scripts/test_ad12_editor.py` at scales 1 and 2 without a network device. Decision I72 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The application builds on the shell, widgets and clipboard of [AD12-Shell.md](AD12-Shell.md), the windows of [AD11-Windows.md](AD11-Windows.md) and the file service of [AD7-Services.md](AD7-Services.md), [AD8-Install.md](AD8-Install.md) and [AD10-Files-Contract.md](AD10-Files-Contract.md); every rule there still holds.

## The application

`tools/apps/edit.rs` is one application on the SDK (D15). It includes `klib/src/edit.rs`, `ui.rs`, `look.rs`, `display.rs` and `font.rs` with `#[path]`, and `klib/src/shell/` for the shell's lexical path join, as `files.rs` does. It opens one window of 640 by 400 logical pixels: the directory and the browser on the left, the open file's path, a `*` while it has unsaved changes and the cursor's line and column on top, the editor on the right, and a status line at the bottom. Paths map onto the file service as in the shell (AD9 "Version 1"): `/` is its directory, `/<p>` a project or a file, `/<p>/<name>` a file of a project.

| Start | Behaviour |
|---|---|
| From the launcher, without arguments | Browses `/`, or the current directory `app_launch` gave |
| `Edit <dir>` | Browses that directory, resolved against the current directory |
| `Edit <path>` or `Edit <path>:<line>[:<column>]` (from the shell or with `app_launch`) | Opens that file at that line and column, resolved against the current directory, and browses its directory. A file that does not exist opens empty (`new <path>`) and is made at the first save; a missing file opened from the browser or a location is `cannot open <path>: not-found` |

| Keys | Effect |
|---|---|
| Tab, Shift+Tab | Move the keyboard focus between the browser and the editor, which takes it only once a file is open; the focused one has the 2-pixel accent outline of `klib::ui` |
| Up, Down, Enter (browser) | Select and open an entry: a directory (shown with `/`), `..` or a file, which opens at its first line and takes the focus. A click opens the entry under the pointer |
| Printable keys, Enter, Backspace, arrows | Edit and move; Shift with an arrow selects; a left press and a drag select with the pointer |
| Ctrl+Left, Ctrl+Right, Ctrl+Up, Ctrl+Down | The line's start and end, a page up and down (the keyboard decoder of AD11 has no Home, End or page keys) |
| Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Select all, copy, cut and paste through the clipboard calls; a cut deletes only after its copy succeeded |
| Ctrl+Z | Undoes the last change; a run of typed bytes is one change, up to 256 changes are kept |
| Ctrl+S | Saves: the file is replaced on the disk at the close of one write handle, whole or not at all |
| Ctrl+G | Opens the source location at the start of the cursor's line, resolved against the open file's directory |
| The mouse wheel (GUI9) | Scrolls the browser's list or the text, whichever is under the pointer, by 3 rows a step; the selection and the cursor stay |
| Esc | Ends the application |
| A close request: the title bar's close button, Super+W or Alt+F4 (GUI3) | As Esc |
| Alt+Shift+arrow (the window service's resize) | The browser and the editor are laid out to the new size |
| Any other key with Alt or Super | Nothing: such chords neither type nor edit |

Opening another file, following a location, Esc or a close request while the text has unsaved changes only warns, `unsaved <path>: again to discard`; the same action asked for again (Esc and a close request count as one) discards them, and any other key or click withdraws it. Save feedback: the status line and the top line show the result, and every status message is also the kernel log's `proc <pid>: <message>`: `open <path> line <l> col <c>`, `new <path>`, `saved <path> <n> bytes`, `save failed <path>: <class>`, `no file to save`, `cannot open <path>: <class>`, `cannot list <dir>: <class>`, `no location`, `unsaved <path>: again to discard`, `copy <n>: <result>`, `cut <n>: <result>`, `paste <n>` (the bytes inserted), `paste refused: <class>` for a refused clipboard read, `paste refused: no text or no room` and `undo`; Esc logs `bye`, and a draw the window service refuses logs `draw failed <result>`. The classes are those of `files.rs`: `not-found`, `exists`, `invalid-name`, `permission-denied`, `io-error: over 64 KiB or out of resources` and `io-error`.

## Source locations

`klib::edit::location` reads the location at the start of a line, after leading blanks and an optional `--> `:

| Producer | Form | Example |
|---|---|---|
| `grep -n` (AD10 text commands, [AD10-Text-Contract.md](AD10-Text-Contract.md)) with a file operand | `path:line:text` | `b.txt:3:line 3`, `tree/sub/b space.txt:2:hit B` |
| A compiler's diagnostic, an AD7 diagnostic's location | `path:line:column: text` | `src/main.rs:4:5: error: ...` |
| rustc's location line | `--> path:line:column` | ` --> /w/b.txt:7:5` |

The path ends at the first colon, as no name of the file service holds one; the line is 1 to 9 digits and not 0. A line without that form (`error[E0425]: ...`, or `grep -n` on one file, which prints no path) is `no location`. When a `grep -n` match's own text starts with digits and a colon, those digits are read as a column; the line is still right. Search results and diagnostics are opened as ordinary files: the shell's redirection saves them (`grep -rn x . > hits.txt`), and Ctrl+G on a line opens its file at its line. A relative path is resolved against the directory of the file that holds it, while `grep` and compilers print paths relative to the directory they ran in: the two agree when the results are saved in that directory, as above. Results saved elsewhere (`grep -rn x /w > /out.txt` prints `/w/...`, absolute) or relative paths from another directory resolve differently, and a wrong one is `cannot open <path>: not-found`. A location's path and text are data: nothing runs them, and they are drawn with the 8x8 font byte for byte.

## Scenario

`test_ad12_editor.py` installs onto a QEMU NVMe image (with `Big.TXT`, over 4 MiB, in the file service's directory, as AD7's run makes it) and boots the modern profile of a `KERNEL_NVME=qemu` kernel twice on it, at 1280x800 (scale 1) and with `Display.TXT` asking for 1920x1080 (scale 2), with `-nic none`. `/Modern/Run.TXT` lists the supervisor `tools/fixtures/ad12/edit_sup.rs` and the editor. The supervisor installs the editor as `Edit`, writes the project `w` with `a.txt`, `b.txt` (`line 1` to `line 9`), `hits.txt` (`a.txt:1:alpha` and `b.txt:3:line 3`) and `build.txt` (`error[E0425]: ...` and ` --> /w/b.txt:7:5`), reports `ready editor` and serves the launcher once. The host only types:

| Step | Keys | Oracle in the log, in order |
|---|---|---|
| Launch | Alt+Space, Enter | `shell launch Edit`, window 1 opens, and `launched Edit` in either order with the window (#466) |
| A file over 64 KiB | Down, Down, Enter | `cannot open /Big.TXT: io-error: over 64 KiB or out of resources` |
| Browse and open | Up, Enter (`w/`), Down, Enter | `open /w/a.txt line 1 col 1` |
| Selection, clipboard, undo | Shift+Right five times, Ctrl+C; Down three times, Ctrl+V; `!`, Ctrl+Z | `copy 5: 0`, `paste 5`, `undo` |
| Save | Ctrl+S | `saved /w/a.txt 22 bytes` |
| A search result | Tab, Down three times, Enter; Down, Ctrl+G | `open /w/hits.txt line 1 col 1`, `open /w/b.txt line 3 col 1` |
| A diagnostic | Tab, Up, Enter; Ctrl+G; Down, Ctrl+G | `open /w/build.txt line 1 col 1`, `no location`, `open /w/b.txt line 7 col 5` |
| Cut and unsaved changes | `x`, Shift+Right, Ctrl+X; Tab, Enter (open `build.txt`); Tab, Super+W; Tab, Alt+F4; a click on the close button | `cut 1: 0`, `unsaved /w/b.txt: again to discard` for the open and again for each close request of Super+W and Alt+F4 (each Tab withdrew the one before; a screen dump `target/ad12edit/<size>-asks.ppm` is taken after Super+W), then the close button's request discards: `bye`, `win 1 closed`, the supervisor's `edit exit 0` |
| The files | | `edit.saved`: `a.txt` is `alpha\nbeta\ngamma\nalpha`; `edit.discarded`: `b.txt` is unchanged |
| A location argument | the supervisor launches `Edit hits.txt:2` in `/w`; Ctrl+G | `open /w/hits.txt line 2 col 1`, `open /w/b.txt line 3 col 1` |
| Resize | Alt+Shift+Left and Alt+Shift+Up three times each; Ctrl+G | `size 616x376`, `no location`: the editor still runs and draws at its new size (no `draw failed`); it stays open for the screen dump |

The supervisor's `edit.setup`, `edit.saved` and `edit.discarded` pass. The editor waits on its window and the supervisor on the editor, so between keys the desk is idle and the log has `modern idle: the processor halts until input` (GUI11, I104). Each boot ends at the host's timeout with a screen dump whose size and hash equal the last hash the supervisor logged. Nothing in the run needs a network, an agent or a model: every step is a manual operation.

## Tests

`cargo test -p klib --lib edit`: locations of `grep -n` results with spaces, compiler and rustc diagnostics, and lines that are none (a zero or too long line number, no path, a drive letter); typing, line feeds, Backspace across lines, the length bound, filtered pastes; Up and Down keeping the column, the line's ends and pages, `goto` cut to the text; selection with the keyboard, copy, cut deleted by the owner, paste, typing over a selection, arrows collapsing it; undo of typed runs, of cuts with the selection restored, the bound of 256 records and the modified state across saves and undos; pointer placement, dragging, a press that began outside, extreme positions, scrolling of lines and columns; the drawn selection, cursor, gutter numbers and focus outline, and extreme rectangles that draw nothing.

## Limitations

- Files are at most 64 KiB (`TEXT_MAX`), below the file service's 4 MiB; a larger file is refused, never cut. That bound keeps a file within 65,537 lines, which the five-digit line-number gutter shows; `klib::edit` itself does not bound the line count.
- Text is bytes: a byte shows as its 8x8 glyph, a tab as one cell, and columns count bytes, in the status line and in a location alike; rustc counts characters, so a location's column past a multi-byte character lands earlier on the line. The cursor never rests inside a UTF-8 sequence: moves, Backspace and columns step over a character whole, and a stray continuation byte joins the character before it. Typing and pasting keep printable ASCII, tab, line feed and bytes from 0x80; other control bytes are dropped, carriage returns included.
- Up on the first line and Down on the last keep the cursor on that line. A failed allocation ends the application (the SDK's allocator returns null, which Rust's `alloc` treats as fatal), as for `ui::TextField`; the file on the disk is unchanged until a save completes.
- Tab moves the focus, so it cannot be typed; a tab can be pasted. There is no redo, search inside the editor, Save As, new-file command in the browser, or removal and renaming (the AD10 commands do those).
- Locations open as files: results are saved with the shell's redirection first. Compiler diagnostics come from text files: AD17's local `build` prints rustc's in this form relative to the project ([AD17-Build.md](AD17-Build.md)), so its output saved in the project (`build App 1 > build.txt`) opens at each location. A `grep -n` over one file prints no path and has no location.
- The browser reaches what the file service holds: projects at depth 1 and their files. Each entry is its own allocation, and the SDK's allocator maps a page for each (a shortcut recorded in `tools/sdk/tos.rs`), so a directory of more than about a thousand entries can exhaust the application's memory; the file service's directories hold far fewer. Undo keeps at most 256 changes, each holding the bytes it replaced and inserted, so a long session of whole-file pastes can hold several MiB.
- There is no Delete key (AD11's decoder has none); Backspace deletes. The listing is not refreshed after a save that makes a new file: browsing the directory again shows it.
- Not tested in the guest: the pointer (clicks in the browser and the editor, drag selection), which the host tests of `klib::ui` and `klib::edit` cover; the screen is checked by its hash against the kernel's composition, not by its content.
