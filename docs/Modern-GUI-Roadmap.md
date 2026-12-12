# Plan: the next GUI features of the modern desktop

Status: accepted by the user on 2026-12-11 with the six decisions below (D23 in section 10 of [RustPort-Plan.md](RustPort-Plan.md)). A row is implemented when its issue is closed. Each row of the tables below is one GitHub issue, named after its ID. The IDs `GUI1` to `GUI52` are stable. The user accepted GUI48 to GUI52 on 2026-12-12 (D27).

This document continues AD11 and AD12 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). It does not change phases 11 to 14, and it can run beside them, because most rows touch only `klib::win`, `klib::ui`, `kernel/src/proc/window.rs` and the applications in `tools/apps/`.

## What the desktop has today

The facts are from [AD11-Windows.md](AD11-Windows.md), [AD12-Shell.md](AD12-Shell.md), [AD12-Look.md](AD12-Look.md), [AD6-Process-Contract.md](AD6-Process-Contract.md), [AD7-Services.md](AD7-Services.md) and the SDK `tools/sdk/tos.rs`.

| Area | Present | Missing |
|---|---|---|
| Windows | Floating windows with a title bar, shadow and rounded frame; move by title bar; resize by every border and corner, with a minimum size an application may set (GUI8); Alt+Tab; at most 16 windows, 4 per process; close, maximise and minimise buttons (GUI3, GUI5, GUI6) | A title (every window reads `win <id> proc <pid>`); snapping; workspaces; dialogs, menus and other child windows |
| Events | Key, pointer, focus, resize and wheel records (the wheel since GUI9); `window_event` never blocks, so every application polls | A blocking wait. A close request (kind 5) exists since GUI3. The Windows (Super) key is a modifier, and the global keys are one table, since GUI2; Super+K lists them since GUI23 |
| Panel | `Apps`, one `win <id>` button per window (dim while minimised, a click restores it), one notice line, `Agent` | Names and icons on task buttons; a click that minimises; a clock; a status area; notifications; a power menu; overflow handling |
| Launcher | A list of at most 16 installed applications by name | Search, icons, recent entries, system actions |
| Applications | Terminal, editor with a file browser inside it, shell, file and text commands, agent panel | A task manager, settings, a file manager of its own, dialogs to open and save, a viewer for logs |
| Widgets | Button, list, one-line text field, focus order | Check box, menu, drop-down, tabs, scroll view, slider, progress bar, tooltip, message box |
| Look | One dark palette as constants, two faces in printable ASCII, a gradient desk, pointer shapes (GUI8) | Themes, icons, a wallpaper, text beyond ASCII |
| System | Processes on core 0, PS/2 keyboard and mouse on interrupts, handed on in the tick (GUI12), USB keyboard and mouse polled between slices in a `KERNEL_USB=qemu` build (GUI41, I115), composition in the tick of core 0, a fixed session supervisor the kernel restarts (GUI24, I106) | A process list call, a power call and sound in the modern profile, keyboard layouts |

## What a modern desktop does

The Omarchy hotkeys below are from its manual, read on 2026-12-11 (<https://learn.omacom.io/2/the-omarchy-manual/53/hotkeys>). The KDE Plasma, Windows 11 and macOS behaviour is described from general knowledge and was not checked against a running system.

| Pattern | KDE Plasma and Windows 11 | Omarchy (Hyprland) | Proposed here |
|---|---|---|---|
| Window model | Floating windows that snap to halves and quarters | Tiling first; Super+T makes one window float | Floating with snapping and keyboard tiling keys (decision 1) |
| Title bar | Title, then minimise, maximise and close at the right; a double click maximises | No buttons; Super+W closes, Super+F fills the screen | Three buttons at the right, and the keys as well |
| Task bar | Icon and title per window; a click on the focused task minimises it; a middle click closes; a context menu; a mark for a window that wants attention | A top bar with workspaces, clock and status icons | Bottom panel as now, with the KDE task behaviour, a clock and a status area (decision 2) |
| Launcher | A menu with search, pinned and recent entries | Super+Space, search as you type, also system actions | Search as you type over applications and system actions |
| Switching | Alt+Tab shows the windows in most-recent order while Alt is held | Alt+Tab in the workspace; Super+1 to 4 for workspaces | An overlay in most-recent order; four workspaces later |
| Notifications | Toasts in a corner, a history, do not disturb | Toasts; Super+comma dismisses | Toasts above the panel's right end, a short history |
| System | A task manager (Ctrl+Shift+Esc), settings, a power menu | A system menu on Super+Escape, themes picked live, Super+K lists the keys | A task manager, settings, a power menu, named themes, a key list |
| Text and scale | Sharp text at any scale, Unicode, keyboard layouts | The same | Window contents at the screen's resolution, then UTF-8 and layouts |

The look keeps the direction of AD12-Look: dark surfaces, one accent colour, rounded corners of 8 pixels, soft shadows, a focus that differs in shape as well as colour. The additions are icons, a real title, title-bar buttons whose close button turns red under the pointer, a clock, and named themes with a light one and a high-contrast one. Translucency, blur and animation are left out: composition is software in a timer tick, and they would cost time that dragging a window at 1920x1080 needs.

## Decisions

The user chose these on 2026-12-11 (D23).

1. **Window model.** Chosen: floating windows with snapping (GUI21) and keyboard tiling keys, as in KDE. An automatic tiling mode in the manner of Hyprland can follow as one more row; it is not listed.
2. **Panel position.** Chosen: keep the bottom panel. A top bar would move the launcher and the agent area and repeat the AD12 screen tests for no new function.
3. **Where the shell lives.** Chosen: frames, the panel, toasts and the switcher stay in the kernel's window service (I68), since no application can then draw into them. The task manager, settings and file manager are ordinary applications.
4. **Modifier key.** Chosen: Super for window management (Super+W, Super+Space, Super+arrows, Super+1 to 4), with Alt+Tab, Alt+F4 and the present Alt keys kept as second bindings.
5. **Icon and image format.** A PNG or SVG decoder is a new dependency and needs approval. Chosen: none. Icons are converted on the host to raw coverage or RGBA at fixed sizes, and a wallpaper to an in-house format, so the guest decodes nothing.
6. **Order against phases 11 to 13.** Chosen: milestone A beside phase 11, since it is small and every later screen test benefits; the others as slots are free.

## Milestone A: windows behave as expected

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI1 (#352) | Window titles | A call sets a window's title (bounded, printable ASCII until GUI38). A window starts with the name of its application. The title bar and the task button show it. Done when the terminal, editor and agent panel show their names and the editor its file | none | S |
| GUI2 (#353) | Super key and one table of global keys | `Keys` decodes the Windows key as a modifier bit. The desk's global keys move into one table that the later rows extend. Done when Super+Space opens the launcher and the present Alt keys still pass `test_ad12_shell.py` | none | S |
| GUI3 (#354) | Close request | A close button at the right of the title bar, Super+W and Alt+F4 queue a new `Close` event (kind 5). The application decides, so the editor can ask about unsaved text. Done when a click closes the terminal and the editor asks first | GUI1 | S |
| GUI4 (#355) | Force close of a window that does not answer | A window whose queue holds an unread `Close` for a set time gets `(not responding)` in its title, and a second close request ends its process as `process_cancel` does. Done when the spinning fixture of AD11 is closed from its button | GUI3 | S |
| GUI5 (#356) | Maximise and restore | A button, a double click on the title bar and Super+Up fill the area above the panel; the old geometry is kept and restored. The application gets `Resize`. Done when the terminal fills the screen and reflows its rows | GUI1 | S |
| GUI6 (#357) | Minimise and restore | A button and Super+Down hide a window: it is not composed, takes no input and loses the focus to the next window. Its task button is dim. Done when a minimised window returns with its content and place | GUI1 | S |
| GUI7 (#358) | Task buttons behave as in KDE | A task button shows the title, cut to its width. A click on the focused task minimises it, on another task raises it, a middle click asks it to close. Buttons shrink to fit, and past a minimum width an overflow button lists the rest | GUI3, GUI6 | M |
| GUI8 (#359) | Resize from every edge and corner, and cursor shapes | All four borders and the corners resize; the pointer shows an arrow, four resize shapes, a text bar and a busy mark. An application may set a minimum size and ask for the text shape over a field | none | M |
| GUI9 (#360) | Mouse wheel | The PS/2 mouse is switched to the IntelliMouse protocol with 4-byte packets; a `Wheel` event (kind 6) reaches the window under the pointer. `ui::List`, the terminal's scrollback and the editor scroll with it. AD11 lists the missing wheel as a limitation | none | M |
| GUI10 (#361) | Window switcher overlay in most-recent order | While Alt is held after Alt+Tab, a box lists the titles and the selection moves; the release focuses the choice. The order is most recently focused first, not bottom to top. Minimised windows are listed and restored | GUI1, GUI6 | M |
| GUI11 (#362) | Blocking wait for window events | `handle_wait` accepts a window handle, and the tick wakes the waiter when an event is queued. The applications in `tools/apps/` stop polling, and an idle desk halts the processor. AD11 lists the polling as a limitation. Done when an idle desktop's host CPU use falls and every AD11 and AD12 test still passes | none | M |
| GUI12 (#363) | Interrupt-driven PS/2 input in the modern profile | Input is read when it arrives, not only at a tick taken in ring 3, so no byte is lost during a long system call (AD11 limitation). GUI11 needs it for a desk whose processes all block | none | M |

## Milestone B: the shell

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI13 (#364) | Child windows: menus, drop-downs, tooltips and dialogs | A window may open a transient child placed relative to it, always above it, closed with it and, for a modal dialog, taking its input. A press outside a menu closes it. This is the base of GUI14, GUI15 and GUI19 | GUI3 | M |
| GUI14 (#365) | More shared widgets | `klib::ui` gains check box, radio group, drop-down, menu and context menu, tabs, scroll view, slider, progress bar, tooltip and a multi-line label, each with keyboard use, a focus indicator and host tests, as the present widgets have | GUI13 for menus | L, split by widget group |
| GUI15 (#366) | Common dialogs | A message box, a confirmation and an open and save file dialog in `klib::ui`. The editor uses them for Save As, unsaved text and opening, in place of its own browser pane | GUI13, GUI14 | M |
| GUI16 (#367) | Clock and calendar in the panel | The panel shows the time and date from the wall clock of call 34, with a time zone offset from the settings file. A click shows the month | none | S |
| GUI17 (#368) | Notifications | A call posts a title and a text (bounded, rate limited per process). The window service draws toasts above the panel's right end, expires them, and keeps the last 32 in a list opened from the panel; one switch silences them. `shell_notice` becomes a notification. The end of an application by a fault posts one with its name and fault | GUI1 | M |
| GUI18 (#369) | Status area | Small indicators before the clock: network state, a pending or unconfirmed system update (AD19), the agent's state, sound volume once GUI42 exists. Each opens its place in the settings | GUI16 | M |
| GUI19 (#370) | Application drawer with search | The launcher becomes a drawer in the manner of the macOS Launchpad: an overlay over the desk with a search field at the top that has the focus, and below it a grid of the installed applications, each an icon with its name (a tile with the first letter until GUI34 exists). Typing filters the grid by name at once, the arrows move the selection, Enter or a click launches, Esc or a press outside closes. Rows past the screen scroll, so the bound of 16 applications goes; recent launches come first. The search also finds system actions: settings, task manager, power, key list. The launcher button of the panel and Super+Space open it | GUI2 | M |
| GUI20 (#371) | Power menu and the power call | A supervisor-only call powers off or restarts through ACPI after the journal of drive C is flushed. Super+Escape and a panel button open `Shut down`, `Restart` and `Restart into the compatibility profile` (it writes the profile choice of I54). Asked first when an application has unsaved state it declared | GUI13 | M |
| GUI21 (#372) | Snapping and keyboard tiling | Dragging a window to the left or right edge shows the half it will take, to a corner a quarter, to the top the whole area. Super+Left and Super+Right do the same; a snapped window restores its size when dragged away | GUI5 | M |
| GUI22 (#373) | Workspaces | Four desks. Super+1 to 4 switch, Super+Shift+1 to 4 move the focused window, and the panel shows the four with the active one marked. Task buttons and Alt+Tab list the active workspace | GUI2, GUI7 | M |
| GUI23 (#374) | Key list overlay | Super+K shows the global key table of GUI2, drawn from the table itself so it cannot go stale | GUI2 | S |
| GUI24 (#375) | Session supervisor of a release build | The modern profile starts a fixed supervisor without `Run.TXT`: it serves the launcher, starts the applications listed for start-up, and is restarted by the kernel if it ends. I54 and AD8-Install record its absence | none | M |
| GUI25 (#376) | Screenshots | Print Screen writes the composed screen, and Alt+Print Screen the focused window, to a file on drive C in an uncompressed format the host tools read, and posts a notification | GUI17 | S |
| GUI48 (#484) | Prompt with the current directory, and a command-end message | The shell's prompt shows its current directory, as in `/t $ `. The shell tells the terminal that a command line has ended with a message of its own, not with the text `$ `, so the prompt's text is free and the two false ends that AD12-Terminal lists as a limitation go. Done when `cd t` changes the prompt, a command that writes `$ ` does not end the line, and the terminal's forced restart still passes. This changes the shell contract of AD9 and needs its own decision entry | none | S |
| GUI49 (#485) | Tab completion and a history kept on disk | Tab completes the first word over the built-ins and the installed applications, and a later word over the file names of the shell's current directory. One match is completed; several are listed. The recalled lines are kept, bounded, in a file on drive C outside every workspace and read at the terminal's start | GUI48 | M |
| GUI50 (#486) | Shell commands `echo`, `clear`, `ps` and `kill` | The shell has only the built-ins `cd` and `unset`, and AD10's command set lacks these four. `echo` writes its arguments. `clear` empties the terminal's scrollback through the message of GUI48. `ps` lists the processes with the process call of GUI26, and `kill <id>` ends one with the right that row defines; a confined shell sees only itself (AD16) | GUI26 for `ps` and `kill`, GUI48 for `clear` | S |
| GUI51 (#487) | Panel items of applications | A call lets an application register one item in the status area: a bounded printable text (and an icon once GUI34 exists), updated at a limited rate, at most one item per process and a fixed number in all. The window service draws the item, so no application draws into the panel and decision 3 holds. A click reaches the application as an event, and the item goes when its process ends. Done when a pomodoro timer fixture shows its countdown in the panel and a click pauses it | GUI18 | M |

## Milestone C: system applications

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI26 (#377) | Process and resource calls | A call lists processes: id, application name, parent, state, processor time, frames, handles, windows. A second returns totals: processor use, free frames, drive C space, network counters. Ending another process needs a right the supervisor grants. The rules of AD16 hold: a confined process sees only itself | none | M |
| GUI27 (#378) | Task manager | An application with a sortable process table, the totals as numbers and short histories, `End task` with a confirmation, and the `(not responding)` state of GUI4. Ctrl+Shift+Esc opens it. Done when it ends the spinning fixture and the desktop stays usable | GUI26, GUI14 | M |
| GUI28 (#379) | Settings store | One text file of settings on drive C outside every workspace, read by the kernel at start-up for the desk's own values and through a call by applications, written only by the settings application's right. A change is announced to windows as an event | none | M |
| GUI29 (#380) | Settings application | Pages for display (resolution and scale through `Display.TXT`, applied at the next boot because GOP modes are chosen before `ExitBootServices`), appearance (GUI33), keyboard and pointer (GUI37), date and time zone, network state, installed applications with removal, system updates and slots (AD19), and an about page | GUI28, GUI14 | L, split by page |
| GUI30 (#381) | Directories in the file service | The file service has one directory and the projects under it (AD7 limitation). Nested directories with the confinement of AD16 unchanged, so a file manager and larger projects are possible. This changes the file contract and needs its own decision entry | none | L |
| GUI31 (#382) | File manager | An application of its own: a directory view with names, sizes and dates, new folder, copy, move, rename, delete with a confirmation, properties, and opening a file with the application registered for its type | GUI15, GUI32; GUI30 for nesting | M |
| GUI32 (#383) | File types and default applications | An application's manifest names the file endings it opens; the launcher's `app_spawn` path passes the file as an argument. The settings choose between several candidates | GUI28 | S |
| GUI33 (#384) | Themes | The palette of `klib::ui` and `klib::win` becomes one value loaded from the settings: dark (the present one), light, and high contrast, each with an accent colour. A change repaints the desk and reaches applications as an event, so no restart is needed | GUI28 | M |
| GUI34 (#385) | Icons | A manifest may carry an icon at two fixed sizes in the format of decision 5; the task buttons, the launcher, the title bar and the switcher show it. A small symbolic set covers the title-bar buttons, the status area and the dialogs | decision 5 | M |
| GUI35 (#386) | Editor and terminal follow-ups | Editor: find and replace, redo, a typed tab, Save As (through GUI15). Terminal: reflow at a new width, colour escape sequences, the draft kept while recalling. All are limitations in AD12-Editor and AD12-Terminal | GUI15 for Save As | M, two issues |
| GUI36 (#387) | System log viewer | A read-only call returns the kernel's recent log lines and diagnostic records (AD7), and an application shows and filters them. The call exists since AD25 (#445): `log_read`, call 48, with `klib::syslog`'s records (I113); the viewer reuses it. It gives the user what the serial log gives the host | GUI26 | S |
| GUI52 (#488) | The agent changes settings and the theme | A tool of the agent runtime (AD15) proposes a change of the settings store: the theme, the accent colour, the wallpaper and the applications started with the session. The agent panel shows the proposal and applies it only after the user's confirmation from its own keys, as for an install, so text from a file or the model cannot change the desk by itself (AD16) | GUI28, GUI33 | S |

## Milestone D: reach and polish

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI37 (#388) | Keyboard layouts, repeat and pointer speed | A layout table chosen in the settings replaces the fixed US table of `klib::kbd` for the modern profile, with dead keys; key repeat rate and pointer speed are settings | GUI28; GUI38 for letters outside ASCII | M |
| GUI38 (#389) | Text beyond ASCII | UTF-8 in the text service, the widgets, the editor and the terminal, with the coverage the two DejaVu faces have before they are cut and `?` for the rest; no shaping. This is the item that keeps AD11 open | none | L |
| GUI39 (#390) | Window contents at the screen's resolution | A window may ask for its content in screen pixels and learns the scale, so application text is as sharp at scale 2 as the frames. AD12-Look lists the soft text as a limitation. Old applications keep logical pixels | none | M |
| GUI40 (#391) | Composition off the timer tick | Composition moves from the tick of core 0 to its own kernel context with a frame pace, so a large damage does not delay scheduling, and its time per frame is counted and logged. Measure first: dragging the 640 by 400 terminal at 1920x1080 | measurement | M |
| GUI41 (#392) | USB keyboard and mouse in the modern profile | The xHCI and HID drivers of phase 7 (I45, I49) feed `Desk` in the modern profile. Without it the modern desktop has no input on a machine without an i8042 | none | M |
| GUI42 (#393) | Sound for applications | A sound service over the HD Audio driver (I50) with a bounded mixing queue, a volume in the status area and optional notification sounds. Coordinate with AD22, which moves that driver into a process | AD22 order | L |
| GUI43 (#394) | Clipboard types and drag and drop | The clipboard carries a type with its bytes (text, file list); dragging a file from the file manager onto a window delivers a drop event under the same focus rule as the clipboard | GUI31 | M |
| GUI44 (#395) | Session restore | Window places and sizes per application are kept in the settings store, and the applications open at shut-down are started again at the next boot when the user chooses so | GUI24, GUI28 | S |
| GUI45 (#396) | Wallpaper | A picture behind the windows in the format of decision 5, scaled once at start-up, chosen in the settings; the gradient stays the default | decision 5, GUI33 | S |
| GUI46 (#397) | Accessibility pass | Every new element reachable and usable by keyboard alone, a text size setting above the screen's scale, the high-contrast theme checked for contrast, and focus never shown by colour alone. A screen reader is not proposed | GUI33 | M |
| GUI47 (#403) | TempleOS header as the default wallpaper and logo as the launcher button | The art of the templeos.org home page, redrawn as smooth vector shapes (`docs/art/TempleOS-wallpaper.svg` and `TempleOS-mark.svg`, which the user approved on 2026-12-11), converted on the host. The header picture (sky, birds, sword and scales, the word `TempleOS`) is the default wallpaper, with the sky as the desk's gradient and the rest as one layer over it, and the cut-down mark alone, 32 logical pixels high, is the launcher button in the panel's left corner, in place of the `Apps` label. The panel grows from 28 to 40 logical pixels for it, with its buttons 28 high. Done when the AD12 screen dumps show both with smooth edges at scales 1 and 2 | GUI45, GUI34 | S |

## Left out, with the reason

- Translucency, blur and animations: software composition in a tick has no time for them, and they add nothing to function.
- User accounts and a lock screen: the main plan excludes several users from the first modern release.
- Several monitors, a change of resolution without a restart, and GPU acceleration: the display is the one GOP mode chosen before `ExitBootServices`.
- A browser, printing, Bluetooth, Wi-Fi, input methods for Asian scripts, and a screen reader: each is larger than this whole list.
- Desktop icons and widgets on the desk: the launcher and the file manager cover their use.
- Modern processes on several cores: this is scheduler work outside the GUI, and it belongs in the main plan if the task manager's numbers show a need.

## Order and gates

Milestone A needs no decision but 4 and has no dependency outside `klib::win`. GUI1, GUI2, GUI8, GUI9, GUI11 and GUI12 can start at once; at most two run together, since all of them edit `klib/src/win.rs`. Milestone B starts with GUI13, which GUI14, GUI15 and GUI20 wait for. Milestone C starts with the two contract rows, GUI26 and GUI28. Milestone D rows are independent of each other.

The user set this order for the terminal and its surroundings on 2026-12-12 (D27): GUI48 first, then GUI30, so that the current directory has depth before the file manager is built, then GUI49, GUI50 and the terminal half of GUI35 (colour escape sequences), ahead of the other open rows of their milestones. GUI51 and GUI52 follow the themes (GUI28, GUI33).

Every row follows the present pattern: the rule in `klib` with host tests, the call in the kernel with a culprit that passes bad arguments, a QEMU scenario at scales 1 and 2 driven through the monitor, and a screenshot added with `shots.py`. A row that adds a call extends the version-1 call table and [AD6-Process-Contract.md](AD6-Process-Contract.md); a row that changes a design choice records an I entry in section 10 of [RustPort-Plan.md](RustPort-Plan.md). Everything is claimed for QEMU only (D16).
