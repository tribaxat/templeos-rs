# AD12: desktop shell and shared widgets

Status: issue #50 (`AD12-shell`). Implemented and tested: the shared widget set `klib::ui` on the host, and in the window service of the modern profile (`klib::win`, `kernel/src/proc/window.rs`) the panel, the launcher of installed applications, task switching, focus indicators, the agent-panel placeholder and the clipboard, checked in QEMU boots by `tools/scripts/test_ad12_shell.py`. Decision I68 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The shell builds on the windows of [AD11-Windows.md](AD11-Windows.md) and the installed applications of [AD8-Install.md](AD8-Install.md); every rule there still holds. The terminal, editor and file browser of AD12 are not part of this issue.

## The shell in the compositor

The window service draws the shell over the windows, so no application can draw into it and its state changes in the same composition as the windows it lists. The shell has the keyboard focus or one window has it, never both: while a shell element holds it, the window that had it receives `Focus(false)`, and gets it back, with `Focus(true)`, when the shell lets go. If that window has closed meanwhile, the top window takes the focus; with none, nobody has it.

| Part | Behaviour |
|---|---|
| Panel | A strip of 28 logical pixels along the bottom of the screen, drawn over every window. Left to right: `Apps` (the launcher), one task button `win <id>` per window in creation order (as many as fit; Alt+Tab reaches the rest), the panel's notice, and `Agent` at the right edge. The task of the window with the keyboard focus has an accent bar under its name, and the task of a minimised window has dim text (GUI6). A window cannot be moved below the top of the panel, and pointer motion over the panel reaches no window |
| Launcher | A list titled `Applications` above `Apps`, of the installed applications in name order (at most 16; 8 rows show at once and the rest scroll), or `(empty)`. Up and Down select, Enter or a click launches, the mouse wheel over it scrolls the rows (GUI9), Esc closes. Each opening starts on the first row |
| Launching | The launcher queues the chosen name (at most 4 wait; a fifth shows `launches are waiting`) and closes. The session supervisor takes it with `shell_take`, starts it with `app_spawn` and reports a failure with `shell_notice`; the new window takes the focus when it opens |
| Installed applications | Each directory of `C:/Modern/Apps/` whose manifest and image check as `app_spawn` checks them. The kernel reads the list at start-up and again after each `app_install` and `app_remove`, so an install shows without a restart and a removed application leaves the list. Past 16 applications the panel shows `more apps than the launcher lists`. A launch of an entry removed after it was chosen fails in `app_spawn` with `E_NOENT`, which the supervisor shows |
| Agent | When an application named `AgentPanel` is installed, `Agent` queues its launch like a launcher row, and the supervisor starts the agent panel of AD15 ([AD15-Agent.md](AD15-Agent.md), #60). Otherwise it opens the placeholder: an area above the panel's right end with the fixed text `Agent: not available`, `Reason: not installed` and `Manual use is unaffected.`, and a `Close` button that has the focus. The placeholder accepts no other key, sends nothing anywhere and never opens by itself. Nothing else in the shell depends on the agent, the network or a model |

| Keys | Effect |
|---|---|
| Super+Space, Alt+Space | Opens the launcher, or closes it when open |
| Alt+P | Gives the keyboard focus to the panel's `Apps` button; Left, Right, Tab and Shift+Tab move along the panel, Enter or space activates (a task button focuses and raises its window, restoring it when minimised), Esc gives the focus back |
| Alt+Tab | As in AD11: the bottom window comes on top with the focus; minimised windows are skipped (GUI6). It also leaves the shell |
| Alt+Shift+Tab | The top window goes just below the lowest shown window, above the minimised ones under it, and the new top window takes the focus, so it undoes Alt+Tab; minimised windows are skipped |
| Esc | Closes the launcher or agent area, or leaves the panel |

A press of the left button on a task button focuses and raises its window, restoring it when minimised; on `Apps` or `Agent` it opens that area or, when it is open, closes it. A press outside an open area closes it and then acts as usual, so a press on a window focuses that window.

Focus indicators: the focused window has a lighter frame and title bar, bright title text and an accent line under its title bar, where the others have darker ones and dim text, and its task has the accent bar; the focused shell element has the 2-pixel accent outline of `klib::ui`, and inside a window the application's widgets show theirs. The difference is in brightness and shape as well as hue, so a monochrome capture still shows it.

## Session supervisor (GUI24)

A modern boot that reads no `/Modern/Run.TXT` starts the fixed session supervisor `/Modern/Session.ELF` of the boot volume, built from `tools/apps/session.rs` (#375, I106). A release build always does, and ignores `Run.TXT`; a development build (`dev-guest-events`) does when `Run.TXT` is missing. Without `Session.ELF`, or when its image fails the loader's check, the profile is refused as before (`modern profile refused: /Modern/Session.ELF is missing; nothing runs`, `diagnostic error profile.modern`). The kernel logs `modern: session supervisor /Modern/Session.ELF` when it starts it.

On its first start the session starts each installed application that the file `Startup.TXT` of the file service (`C:/Modern/Files/Startup.TXT`) names, one name per line, in order; blank lines and lines starting with `#` are skipped, and at most 4,096 bytes are read. A name it cannot start shows `start-up <name> failed: <reason>` in the panel. Without the file, or without drive C, it starts nothing. Any unconfined process may write the file; a confined one cannot reach it (AD16), and it can only name applications the supervisor installed, which the user could launch anyway. Then the session serves the launcher as AD12's supervisors do: each name `shell_take` returns is started with `app_spawn`, and a failure shows `launch <name> failed: <reason>`. It closes a started application's handles at once, so the application runs on by itself.

When the session ends, by an exit or a fault, the kernel frees it and starts `Session.ELF` again in the same slot, as a new process with a new pid and the one argument `restart`, which makes it skip the start-up list. The applications it started keep running: `app_spawn`'s children do not end with their parent. The kernel logs `modern: session supervisor restarted as proc <pid>`. It restarts the session at most 8 times a boot; the ninth end logs `modern: the session supervisor ended 9 times; not restarted` and emits `diagnostic error proc.session`, and the processes left run on without a supervisor. A restart that cannot load `Session.ELF` again (no room for its frames) logs `modern: the session supervisor cannot restart: <reason>`, emits `diagnostic error proc.session` and leaves slot 0 empty: the started applications keep running, but there is no launcher until the next boot. GUI24 accepts this; GUI44's session restore (#395) revisits it. The supervisor calls check the running process against the supervisor's current pid, so only the newest session holds its rights. A `Run.TXT` supervisor is never restarted: it ends a test run.

`mkimage.py --session` builds a boot volume with `Session.ELF` from `session.rs`, and the installer copies that image, the file included, into the installed disk's slot A. `test_install.py` installs such an image with a release kernel, and the installed disk alone boots the release kernel into the session, whose launcher Super+Space opens (#467). Installed applications and `Startup.TXT` live on drive C, which a fresh install leaves empty, and the `--session` image adds no application, so the session starts nothing and its launcher shows `(empty)` until an application is installed.

`test_gui24_session.py` checks this in five modern boots of a `KERNEL_NVME=qemu` kernel on one installed disk. A `Run.TXT` boot installs `notes.rs` as `Notes` and writes `Startup.TXT` (`Notes`, a comment, a blank line, `Missing`); its supervisor exits and is not restarted, and `Session.ELF`, present on that volume, is not started: the negative control. Two boots without `Run.TXT`, at 1280x800 (scale 1) and 1920x1080 (scale 2), check that the session starts `Notes` from the list, shows that `Missing` failed, and starts a second `Notes` from the launcher opened by Super+Space. A fourth boot lays in `session.rs` built with `--cfg session_test`, a test build only, which exits at its first launch request instead of starting the application: the kernel restarts it with `restart`, it skips the start-up list, and the next launch request starts `Notes` from the restarted session (#467). A fifth boot lays `tools/fixtures/gui24/ends.rs` in as `Session.ELF`: it starts `Notes` and exits 3, and every restarted copy faults; the test requires 8 restarts with the argument `restart`, the refusal of the ninth, and that each restarted copy holds GUI26's end right (I111): its own record shows it, ending itself is `E_INVAL` and ending an unknown pid `E_NOENT`. The first restarted copy ends `Notes`, the first copy's child, whose record still names pid 1 as its parent, and `Notes`' window closes (#469).

## Clipboard

The kernel holds one clipboard of at most 64 KiB of bytes (text, as AD10 has not settled an encoding). Copy places a snapshot: later changes to the source, or its end, leave it as it was. Only a process whose window has the keyboard focus, and has had a key or a button press from the user since it took the focus (`Desk::engaged`), may set or read it. A process in the background therefore can neither read what the user copied nor replace it, and neither can one that only opened a window, although a new window takes the focus by itself. The supervisor cannot use it without a focused, engaged window of its own, and the shell's areas never can. The guarantee is only as strong as the focus: a process that opens a window takes the focus away from the user, and if the user then types into that window, the window may read the clipboard. Selection belongs to the application: `klib::ui::TextField` selects with the keyboard and the pointer and returns copy, cut and paste for the application to perform with the calls below.

## Calls

Version 1 of the call table gains four numbers; an application that does not use them sees no change.

| No. | Call | Meaning |
|---|---|---|
| 28 | `clip_set(ptr, len)` | The clipboard becomes a copy of the `len` bytes at `ptr`. `E_RIGHTS` unless a window of the caller has the focus and the user's input since (checked first), `E_LIMIT` past 64 KiB or when the kernel heap has no room, `E_FAULT` for unreadable bytes; on any error the clipboard is unchanged |
| 29 | `clip_get(ptr, cap)` | Copies as much of the clipboard as `cap` bytes hold to `ptr` and returns the clipboard's length, so a caller learns when its buffer was short. `E_RIGHTS` as above, `E_FAULT` when the bytes it would write are not user memory the caller may write (checked before anything is copied) |
| 30 | `shell_take(ptr, cap)` | The supervisor only (`E_RIGHTS` otherwise): copies the name of the oldest queued launch to `ptr` and returns its length, or 0 when none waits; `E_LIMIT` when `cap` is too small, and the launch stays queued. The first call shows the desktop: until a session serves the launcher, the status screen of AD11-Display stays until a window opens, as before |
| 31 | `shell_notice(ptr, len)` | The supervisor only: shows at most 64 bytes in the panel, bytes that are not printable ASCII as `?`; `E_INVAL` for more |

The SDK (`tools/sdk/tos.rs`) wraps them as `clip_set`, `clip_get`, `shell_take` and `shell_notice`. The kernel logs `shell focus panel|launcher|agent|none` when the shell's focus changes, `shell launcher: <names>` when the launcher opens, `shell tasks <ids>` when the task list changes, `shell apps: <names>` when the list of installed applications is read, `shell launch <name>` when the supervisor takes a launch, `shell notice <text>`, and `clip set: <n> bytes by proc <pid>` (never the content).

## Shared widgets

`klib::ui` is one widget set for the kernel's shell and for applications. It needs only `alloc` and the 8x8 font `klib::font`, and it calls nothing: a widget returns what the user asked for and its owner performs it. The kernel uses it as `klib::ui`; an application includes `klib/src/font.rs` as `font` and `klib/src/ui.rs` as `ui` with `#[path]`, next to the SDK `tools/sdk/tos.rs`, and draws into the pixels it passes to `window_draw`.

| Item | Behaviour |
|---|---|
| `Canvas` | Rows of `0xRRGGBB` pixels. `fill`, `outline` and `text` clip every write to the canvas, so a widget never draws outside its window's content. A `Rect` cuts its position and size to 2^24 in magnitude, so no rectangle makes the widgets' arithmetic overflow |
| Focus indicator | `Canvas::chrome` draws a widget's background and outline: a 2-pixel outline in `FOCUS` (accent blue) with the keyboard focus, a 1-pixel outline in `EDGE` (grey) without it, with rounded corners when the canvas has a `Look` ([AD12-Look.md](AD12-Look.md)). The two differ in shape as well as colour, so a monochrome capture still shows the focus |
| `button` | A button with its text from the left; disabled text is grey. `activates(code)` is true for Enter and space; the owner ignores it for a disabled button |
| `next_focus` | The focus order: the next enabled widget after the current one (before it with `back`), wrapping, skipping disabled ones. Owners bind it to Tab and Shift+Tab |
| `List` | Rows of text in a scroll container: Up and Down move the selection and scroll it into view, Enter or space return it, a click selects and returns the row under it, and the mouse wheel scrolls the rows by 3 a step without moving the selection (GUI9). The selected row is blue with the focus and grey without it; a 2-pixel scroll bar shows the visible part when the rows do not fit; an empty list shows `(empty)`. Its rectangle must be at least 16 pixels high to hold a row |
| `TextField` | One line of printable ASCII up to a fixed length. Printable keys type, Backspace deletes the selection or the byte before the cursor, Left and Right move, with Shift select, and without Shift collapse a selection to the edge they point to; Ctrl+A selects all; a key with Alt or Super neither types nor edits; the field scrolls to keep the cursor visible. The owner passes it every pointer event of the window: a left press inside puts the cursor under the pointer and moving with that press held selects, while a press that began elsewhere changes nothing until it is released. The selection is drawn blue, and the cursor, an accent bar, only with the focus |

The clipboard actions of `TextField::key`: Ctrl+C with a selection returns `Edit::Copy` with the selected bytes; Ctrl+X with a selection returns `Edit::Cut`, and the owner calls `delete_selection` only after the copy succeeded, so a refused copy loses nothing; Ctrl+V returns `Edit::Paste`, and the owner reads the clipboard and calls `insert`, which replaces the selection, drops bytes that are not printable ASCII and stops at the length bound; a clipboard without a printable byte changes nothing. The SDK's copies of the key codes and modifier bits are checked against `klib::ui` when `tools/fixtures/ad12/notes.rs` is built, which also builds the `#[path]` inclusion. Without a selection, copy and cut return nothing and the clipboard keeps its content.

`klib::win` takes its key codes (`K_UP`, `K_DOWN`, `K_LEFT`, `K_RIGHT`) and modifier bits (`SHIFT`, `CTRL`, `ALT`) from `klib::ui`, so the events a window reads are the codes the widgets expect. Ctrl with a letter arrives as the letter with the `CTRL` bit, which is what `TextField` matches.

## Scenario

`test_ad12_shell.py` installs onto a QEMU NVMe image and boots the modern profile of a `KERNEL_NVME=qemu` kernel twice on it, at 1280x800 (scale 1) and with `Display.TXT` asking for 1920x1080 (scale 2), with `-nic none`, so no network exists. `/Modern/Run.TXT` lists the supervisor `tools/fixtures/ad12/shell_sup.rs` and the application `notes.rs`, which includes `klib/src/ui.rs` and draws a text field, a `Clear` button and a disabled `Save` button. The supervisor installs it as `Notes`, `Pad` and `Gone`, checks that it cannot use the clipboard itself, reports `ready ad12`, then serves the launcher. The host types and moves the mouse through the QEMU monitor:

| Step | Input | Oracle in the log, in order |
|---|---|---|
| Launch | Alt+Space, Down, Down, Enter | `shell launcher: Gone Notes Pad`, `shell launch Pad`, `launched Pad`, window 1 opens with the focus; Pad's `clip at start -4` (`E_RIGHTS`: the user has not used it yet) |
| Copy | `hello`, Shift+Left twice, Ctrl+C | Pad: `copy lo: 0` |
| Paste in another application | Alt+Space, Down, Enter; Ctrl+V, `!`, Enter | window 2 (Notes) opens with the focus; Notes: `clip at start -4`, `paste 2`, `text lo!`, then `probe -2 -2 -5 2`: `clip_get` and `clip_set` with a kernel-half buffer give `E_FAULT`, a copy of 64 KiB + 1 bytes gives `E_LIMIT`, and the clipboard still holds 2 bytes. The supervisor's first `shell_take` into a kernel-half buffer gives `E_FAULT` and the launch stays queued (`shell.take_fault`) |
| Task switching | Alt+Tab, Alt+Shift+Tab | `win focus 1`, `win focus 2`; Pad, in the background again, logs `clip in background -4` (`E_RIGHTS`), as every window does at each loss of the focus |
| Panel by keyboard | Alt+P, Right, Enter | `shell focus panel`, `win focus 0`, then `win focus 1` |
| Panel by pointer | a click on task button 2 | `win focus 2` |
| Agent placeholder | a click on `Agent`, `x`, Esc, Enter | `shell focus agent`, `win focus 0`, `shell focus none`, `win focus 2`, and Notes logs `text lo!` again: the `x` reached nobody |
| Focus order | Tab, Enter, Tab, `z`, Enter | Notes: `cleared`, then `text z` (`Save` was skipped) |
| End of an application | Esc | Notes: `bye`; `win 2 closed`; `shell tasks 1` |
| Failed launch | Super+Space (the left Windows key), Enter | the launcher opens (a screen dump `target/ad12shell/launcher-<w>.ppm` is taken, and has the launcher's background at its computed place and anti-aliased text in its box), `shell launch Gone`; the supervisor removes `Gone` first, so `shell apps: Notes Pad` and `shell notice launch Gone failed: not installed` |

The supervisor's `shell.install`, `shell.clipboard_guard` and `shell.take_fault` events pass; the second boot lists `Notes Pad` from the disk before the supervisor installs anything, the installs of the first boot. Each boot ends at the host's timeout with a screen dump whose size and hash equal the last hash the supervisor logged.

## Tests

`cargo test -p klib --lib win` adds to AD11's tests: the launcher's keys, its reset to the first row, the launch queue's bound and the notice; the panel's keys, wrapping, task activation, the agent area that takes no key, Alt+Shift+Tab, the focus given back after the shell, also when that window closed, and a stale panel element after a close; pointer presses on task buttons, `Apps`, launcher rows, `Agent` and `Close`, a press outside an open area, the panel's edge for moves and pointer events; engagement only from the user's keys and presses; the panel's pixels, the focus bar and frame, and composition by damage with the launcher open and closed against a full composition.

`cargo test -p klib --lib ui`: clipping of fills, text and widgets hanging off every side, extreme rectangles, and short widgets that would put text over their neighbours; Ctrl+C decoded by `klib::win::Keys`; text against the font's bits; the focus indicator's shape and the disabled colour; the focus order with disabled widgets; list keys, scrolling, clicks, cut selections, the empty state and the drawn selection and scroll bar; text field typing, selection, copy, cut, paste with filtering and the length bound, Backspace, Enter, scrolling, pointer selection and a drag that began outside the field.

## Limitations

- The terminal, editor, file browser, undo, save feedback and source navigation of AD12 are not part of this issue.
- The shell is claimed for QEMU only (D16), with the polled PS/2 input of AD11.
- The launcher shows names, not icons, and has no search; the panel has no clock or tray. A click on a task button does not yet minimise its window (GUI7), and task buttons that do not fit are not shown (Alt+Tab reaches them).
- The clipboard holds bytes of one kind, text; other content types wait for a later decision. It is lost at a reboot.
- A launch needs a session supervisor that serves `shell_take`. The fixed session of GUI24 serves it; a `Run.TXT` supervisor that does not leaves the launcher queuing up to 4 names and starting nothing.
- The session yields in a loop while no launch waits, as the other supervisors do; a blocking wait is GUI11's.
- The agent placeholder states one reason, `not installed`; the installed panel shows the agent's own state, a missing model included.
