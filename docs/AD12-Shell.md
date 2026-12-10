# AD12: desktop shell and shared widgets

Status: issue #50 (`AD12-shell`). Implemented and tested: the shared widget set `klib::ui` on the host, and in the window service of the modern profile (`klib::win`, `kernel/src/proc/window.rs`) the panel, the launcher of installed applications, task switching, focus indicators, the agent-panel placeholder and the clipboard, checked in QEMU boots by `tools/scripts/test_ad12_shell.py`. Decision I68 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The shell builds on the windows of [AD11-Windows.md](AD11-Windows.md) and the installed applications of [AD8-Install.md](AD8-Install.md); every rule there still holds. The terminal, editor and file browser of AD12 are not part of this issue.

## The shell in the compositor

The window service draws the shell over the windows, so no application can draw into it and its state changes in the same composition as the windows it lists. The shell has the keyboard focus or one window has it, never both: while a shell element holds it, the window that had it receives `Focus(false)`, and gets it back, with `Focus(true)`, when the shell lets go. If that window has closed meanwhile, the top window takes the focus; with none, nobody has it.

| Part | Behaviour |
|---|---|
| Panel | A strip of 16 logical pixels along the bottom of the screen, drawn over every window. Left to right: `Apps` (the launcher), one task button `win <id>` per window in creation order (as many as fit; Alt+Tab reaches the rest), the panel's notice, and `Agent` at the right edge. The task of the window with the keyboard focus has an amber bar under its name. A window cannot be moved below the top of the panel, and pointer motion over the panel reaches no window |
| Launcher | A list titled `Applications` above `Apps`, of the installed applications in name order (at most 16; 8 rows show at once and the rest scroll), or `(empty)`. Up and Down select, Enter or a click launches, Esc closes. Each opening starts on the first row |
| Launching | The launcher queues the chosen name (at most 4 wait; a fifth shows `launches are waiting`) and closes. The session supervisor takes it with `shell_take`, starts it with `app_spawn` and reports a failure with `shell_notice`; the new window takes the focus when it opens |
| Installed applications | Each directory of `C:/Modern/Apps/` whose manifest and image check as `app_spawn` checks them. The kernel reads the list at start-up and again after each `app_install` and `app_remove`, so an install shows without a restart and a removed application leaves the list. A launch of an entry removed after it was chosen fails in `app_spawn` with `E_NOENT`, which the supervisor shows |
| Agent placeholder | `Agent` opens an area above the panel's right end with the fixed text `Agent: not available`, `Reason: not installed` and `Manual use is unaffected.`, and a `Close` button that has the focus. It accepts no other key, sends nothing anywhere and never opens by itself. Before AD15 the agent is always unavailable, and nothing else in the shell depends on it, the network or a model |

| Keys | Effect |
|---|---|
| Alt+Space | Opens the launcher, or closes it when open |
| Alt+P | Gives the keyboard focus to the panel's `Apps` button; Left, Right, Tab and Shift+Tab move along the panel, Enter or space activates (a task button focuses and raises its window), Esc gives the focus back |
| Alt+Tab | As in AD11: the bottom window comes on top with the focus. It also leaves the shell |
| Alt+Shift+Tab | The top window goes to the bottom and the new top window takes the focus, so it undoes Alt+Tab |
| Esc | Closes the launcher or agent area, or leaves the panel |

A press of the left button on a task button focuses and raises its window; on `Apps` or `Agent` it opens that area or, when it is open, closes it. A press outside an open area closes it and then acts as usual, so a press on a window focuses that window.

Focus indicators: the focused window's frame is amber and its title bar blue, where other frames are grey with a grey-blue title bar, and its task has the amber bar; the focused shell element has the 2-pixel amber outline of `klib::ui`, and inside a window the application's widgets show theirs. The difference is in brightness and shape as well as hue, so a monochrome capture still shows it.

## Clipboard

The kernel holds one clipboard of at most 64 KiB of bytes (text, as AD10 has not settled an encoding). Copy places a snapshot: later changes to the source, or its end, leave it as it was. Only a process with a window that has the keyboard focus may set or read it, so a process in the background can neither read what the user copied nor replace it, and the supervisor or the shell's areas never can. Selection belongs to the application: `klib::ui::TextField` selects with the keyboard and the pointer and returns copy, cut and paste for the application to perform with the calls below.

## Calls

Version 1 of the call table gains four numbers; an application that does not use them sees no change.

| No. | Call | Meaning |
|---|---|---|
| 28 | `clip_set(ptr, len)` | The clipboard becomes a copy of the `len` bytes at `ptr`. `E_RIGHTS` unless a window of the caller has the focus (checked first), `E_LIMIT` past 64 KiB or when the kernel heap has no room, `E_FAULT` for unreadable bytes; on any error the clipboard is unchanged |
| 29 | `clip_get(ptr, cap)` | Copies as much of the clipboard as `cap` bytes hold to `ptr` and returns the clipboard's length, so a caller learns when its buffer was short. `E_RIGHTS` as above, `E_FAULT` for an unwritable buffer |
| 30 | `shell_take(ptr, cap)` | The supervisor only (`E_RIGHTS` otherwise): copies the name of the oldest queued launch to `ptr` and returns its length, or 0 when none waits; `E_LIMIT` when `cap` is too small, and the launch stays queued. The first call shows the desktop: until a session serves the launcher, the status screen of AD11-Display stays until a window opens, as before |
| 31 | `shell_notice(ptr, len)` | The supervisor only: shows at most 64 bytes in the panel, bytes that are not printable ASCII as `?`; `E_INVAL` for more |

The SDK (`tools/sdk/tos.rs`) wraps them as `clip_set`, `clip_get`, `shell_take` and `shell_notice`. The kernel logs `shell focus panel|launcher|agent|none` when the shell's focus changes, `shell launcher: <names>` when the launcher opens, `shell tasks <ids>` when the task list changes, `shell apps: <names>` when the list of installed applications is read, `shell launch <name>` when the supervisor takes a launch, `shell notice <text>`, and `clip set: <n> bytes by proc <pid>` (never the content).

## Shared widgets

`klib::ui` is one widget set for the kernel's shell and for applications. It needs only `alloc` and the 8x8 font `klib::font`, and it calls nothing: a widget returns what the user asked for and its owner performs it. The kernel uses it as `klib::ui`; an application includes `klib/src/font.rs` as `font` and `klib/src/ui.rs` as `ui` with `#[path]`, next to the SDK `tools/sdk/tos.rs`, and draws into the pixels it passes to `window_draw`.

| Item | Behaviour |
|---|---|
| `Canvas` | Rows of `0xRRGGBB` pixels. `fill`, `outline` and `text` clip every write to the canvas, so a widget never draws outside its window's content. A `Rect` cuts its position and size to 2^24 in magnitude, so no rectangle makes the widgets' arithmetic overflow |
| Focus indicator | `Canvas::chrome` draws a widget's background and outline: a 2-pixel outline in `FOCUS` (amber) with the keyboard focus, a 1-pixel outline in `EDGE` (grey) without it. The two differ in shape as well as colour, so a monochrome capture still shows the focus |
| `button` | A button with its text from the left; disabled text is grey. `activates(code)` is true for Enter and space; the owner ignores it for a disabled button |
| `next_focus` | The focus order: the next enabled widget after the current one (before it with `back`), wrapping, skipping disabled ones. Owners bind it to Tab and Shift+Tab |
| `List` | Rows of text in a scroll container: Up and Down move the selection and scroll it into view, Enter or space return it, a click selects and returns the row under it. The selected row is blue with the focus and grey without it; a 2-pixel scroll bar shows the visible part when the rows do not fit; an empty list shows `(empty)`. Its rectangle must be at least 16 pixels high to hold a row |
| `TextField` | One line of printable ASCII up to a fixed length. Printable keys type, Backspace deletes the selection or the byte before the cursor, Left and Right move, with Shift select, and without Shift collapse a selection to the edge they point to; Ctrl+A selects all; the field scrolls to keep the cursor visible. The owner passes it every pointer event of the window: a left press inside puts the cursor under the pointer and moving with that press held selects, while a press that began elsewhere changes nothing until it is released. The selection is drawn blue, and the cursor, an amber bar, only with the focus |

The clipboard actions of `TextField::key`: Ctrl+C with a selection returns `Edit::Copy` with the selected bytes; Ctrl+X with a selection returns `Edit::Cut`, and the owner calls `delete_selection` only after the copy succeeded, so a refused copy loses nothing; Ctrl+V returns `Edit::Paste`, and the owner reads the clipboard and calls `insert`, which replaces the selection, drops bytes that are not printable ASCII and stops at the length bound; a clipboard without a printable byte changes nothing. The SDK's copies of the key codes and modifier bits are checked against `klib::ui` when `tools/fixtures/ad12/notes.rs` is built, which also builds the `#[path]` inclusion. Without a selection, copy and cut return nothing and the clipboard keeps its content.

`klib::win` takes its key codes (`K_UP`, `K_DOWN`, `K_LEFT`, `K_RIGHT`) and modifier bits (`SHIFT`, `CTRL`, `ALT`) from `klib::ui`, so the events a window reads are the codes the widgets expect. Ctrl with a letter arrives as the letter with the `CTRL` bit, which is what `TextField` matches.

## Tests

`cargo test -p klib --lib ui`: clipping of fills, text and widgets hanging off every side, extreme rectangles, and short widgets that would put text over their neighbours; Ctrl+C decoded by `klib::win::Keys`; text against the font's bits; the focus indicator's shape and the disabled colour; the focus order with disabled widgets; list keys, scrolling, clicks, cut selections, the empty state and the drawn selection and scroll bar; text field typing, selection, copy, cut, paste with filtering and the length bound, Backspace, Enter, scrolling, pointer selection and a drag that began outside the field.
