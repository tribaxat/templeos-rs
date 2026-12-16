# Plan: the next GUI features of the modern desktop

The user approved GUI1 to GUI47 under D23, GUI48 to GUI52 under D27, and GUI53 to GUI72 and the [desktop interaction guide](Desktop-Experience.md) under D30. Each ID has one GitHub issue. Check its state and merged QEMU evidence for delivery. The [interactive prototype](../tools/prototypes/eve.html) illustrates the target.

This document continues AD11 and AD12 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). It does not change phases 11 to 14, and it can run beside them, because most rows touch only `klib::win`, `klib::ui`, `kernel/src/proc/window.rs` and the applications in `tools/apps/`.

## What the desktop has today

The facts are from [AD11-Windows.md](AD11-Windows.md), [AD12-Shell.md](AD12-Shell.md), [AD12-Look.md](AD12-Look.md), [AD6-Process-Contract.md](AD6-Process-Contract.md), [AD7-Services.md](AD7-Services.md) and the SDK `tools/sdk/tos.rs`.

| Area | Present | Missing |
|---|---|---|
| Windows | Floating windows with application titles (GUI1), a title bar, shadow and rounded frame; move by title bar; resize by every border and corner, with a minimum size an application may set (GUI8); [Alt+Tab switcher](AD11-Windows.md) with minimised windows in focus order (GUI10); at most 16 windows, 4 per process; close, maximise and minimise buttons (GUI3, GUI5, GUI6), transient children with modal input and menu dismissal (GUI13), [snap previews and keyboard tiling](AD11-Windows.md) (GUI21) | workspaces and shared dialog and menu widgets |
| Events | Key, pointer, focus, resize and wheel records (the wheel since GUI9); `window_event` is nonblocking and `handle_wait` can wait on a window (GUI11). Close requests, Super and the Super+K list work | Configurable shortcuts and application help |
| Panel | `Apps`, task titles cut to fit (dim while minimised), a `More` list, a notice, a clock with a month view (GUI16) and `Agent`. A click minimises or raises a task and a middle click requests close (GUI7) | Full titles on focus and hover, task icons, a status area, notifications and a power menu |
| Launcher | A list of at most 17 installed applications by name | Search, icons, recent entries, system actions |
| Applications | Terminal with reflow and a current-directory prompt (GUI5, GUI48), editor with a file browser inside it, shell, file and text commands, agent panel | A task manager, settings, a file manager of its own, dialogs to open and save, a viewer for logs |
| Widgets | Button, list, one-line text field, focus order | Check box, menu, drop-down, tabs, scroll view, slider, progress bar, tooltip, message box |
| Look | One dark palette as constants, two faces in printable ASCII, a gradient desk, pointer shapes (GUI8) | Themes, icons, a wallpaper, text beyond ASCII |
| System | Processes on core 0, PS/2 keyboard and mouse on interrupts, handed on in the tick (GUI12), USB keyboard and mouse polled between slices in a `KERNEL_USB=qemu` build (GUI41, I115), composition in the tick of core 0, a fixed session supervisor the kernel restarts (GUI24, I106), process and resource calls (GUI26) | A power call and sound in the modern profile, keyboard layouts |

## What a modern desktop does

See the [design references](Desktop-Experience.md#design-references) for the interaction patterns. These are design comparisons. Only the guest tests establish support in Eve.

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

D30 sets the [visual target](Desktop-Experience.md#appearance) for these rows. Keep the dark theme available. The light panel, transparent launcher, themed icons and centred titles in the approved demo supersede earlier visual sketches.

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
| GUI7 (#358) | Task buttons behave as in KDE | A task button shows the title until GUI34 adds icons. Keep the full title available on focus and hover. A click on the focused task minimises it, on another task raises it, a middle click asks it to close. Buttons shrink to fit, and past a minimum width an overflow button lists the rest | GUI3, GUI6 | M |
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
| GUI17 (#368) | [Notifications](AD12-Shell.md) (implemented) | A call posts a title and a text (bounded, rate limited per process). The window service draws toasts above the panel's right end, expires them, and keeps the last 32 in a list opened from the panel; one switch silences them. `shell_notice` becomes a notification. The end of an application by a fault posts one with its name and fault | GUI1 | M |
| GUI18 (#369) | Status area | Small indicators before the clock: network state, a pending or unconfirmed system update (AD19), the agent's state, sound volume once GUI42 exists. Each opens its place in the settings | GUI16 | M |
| GUI19 (#370) | Application drawer with search | The single launcher opens a searchable drawer. It uses an overlay over the desk with a search field at the top that has the focus, and below it a grid of the installed applications, each an icon with its name (a tile with the first letter until GUI34 exists). Typing filters the grid by name at once, the arrows move the selection, Enter or a click launches, Esc or a press outside closes. Rows past the screen scroll, so the bound of 17 applications goes; recent launches come first. The search also finds system actions: settings, task manager, power, key list. The icon-only panel launcher and Super+Space open it. GUI54 extends the same search | GUI2 | M |
| GUI20 (#371) | Power menu and the power call | A supervisor-only call powers off or restarts through ACPI after the journal of drive C is flushed. Super+Escape and a panel button open `Shut down`, `Restart` and `Restart into the compatibility profile` (it writes the profile choice of I54). Asked first when an application has unsaved state it declared | GUI13 | M |
| GUI21 (#372) | Snapping and keyboard tiling | Dragging a window to the left or right edge shows the half it will take, to a corner a quarter, to the top the whole area. Super+Left and Super+Right do the same; a snapped window restores its size when dragged away | GUI5 | M |
| GUI22 (#373) | Workspaces | Four desks. Super+1 to 4 switch, Super+Shift+1 to 4 move the focused window, and the panel shows the four with the active one marked. Task buttons and Alt+Tab list the active workspace | GUI2, GUI7 | M |
| GUI23 (#374) | Key list overlay | Super+K shows the global key table of GUI2, drawn from the table itself so it cannot go stale | GUI2 | S |
| GUI24 (#375) | Session supervisor of a release build | The modern profile starts a fixed supervisor without `Run.TXT`: it serves the launcher, starts the applications listed for start-up, and is restarted by the kernel if it ends. I54 and AD8-Install record its absence | none | M |
| GUI25 (#376) | [Screenshots](AD12-Shell.md#screenshots-gui25) | Print Screen saves the composed screen and Alt+Print Screen saves the focused frame as binary PPM on drive C. A notification names each saved file. | GUI17 | S |
| GUI48 (#484) | Current directory prompt and completion | Delivered under [I121](AD9-Shell-Contract.md#command-completion-gui48-i121). The prompt follows the working directory. A separate completion record prevents output resembling a prompt from ending a command | none | S |
| GUI49 (#485) | Tab completion and a history kept on disk | Tab completes the first word over the built-ins and the installed applications, and a later word over the file names of the shell's current directory. One match is completed; several are listed. The recalled lines are kept, bounded, in a file on drive C outside every workspace and read at the terminal's start | GUI48 | M |
| GUI50 (#486) | Shell commands `echo`, `clear`, `ps` and `kill` | The [four built-ins](AD10-Text-Contract.md#terminal-built-ins-gui50) run with the shell's existing rights. `echo` writes its arguments. `clear` empties the terminal's scrollback through the message of GUI48. `ps` lists the processes with the process call of GUI26, and `kill <id>` ends one with the right that row defines; a confined shell sees only itself (AD16) | GUI26 for `ps` and `kill`, GUI48 for `clear` | S |
| GUI51 (#487) | Panel items of applications | A call lets an application register one item in the status area: a bounded printable text (and an icon once GUI34 exists), updated at a limited rate, at most one item per process and a fixed number in all. The window service draws the item, so no application draws into the panel and decision 3 holds. A click reaches the application as an event, and the item goes when its process ends. Done when a pomodoro timer fixture shows its countdown in the panel and a click pauses it | GUI18 | M |

## Milestone C: system applications

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI26 (#377) | Process and resource calls | A call lists processes: id, application name, parent, state, processor time, frames, handles, windows. A second returns totals: processor use, free frames, drive C space, network counters. Ending another process needs a right the supervisor grants. The rules of AD16 hold: a confined process sees only itself | none | M |
| GUI27 (#378) | Task manager | An application with a sortable process table, the totals as numbers and short histories, `End task` with a confirmation, and the `(not responding)` state of GUI4. Ctrl+Shift+Esc opens it. Done when it ends the spinning fixture and the desktop stays usable | GUI26, GUI14 | M |
| GUI28 (#379) | Settings store | One text file of settings on drive C outside every workspace, read by the kernel at start-up for the desk's own values and through a call by applications, written only by the settings application's right. A change is announced to windows as an event | none | M |
| GUI29 (#380) | Settings application | Pages for display (resolution and scale through `Display.TXT`, applied at the next boot because GOP modes are chosen before `ExitBootServices`), appearance (GUI33), keyboard and pointer (GUI37), date and time zone, network state, installed applications with removal, system updates and slots (AD19), and an about page | GUI28, GUI14 | L, split by page |
| GUI30 (#381) | Directories in the file service | The file service and shell support nested project directories with AD16 confinement (I124, [PR #610](https://github.com/AMisljenovic/templeos-rs/pull/610)). GUI31 covers the file manager. | none | L |
| GUI31 (#382) | [Files](Distribution.md) (implemented) | An application of its own: a directory view with names, sizes and dates, new folder, copy, move, rename, delete with a confirmation, properties, and opening a file with the application registered for its type | GUI15, GUI32; GUI30 for nesting | M |
| GUI32 (#383) | [File types and default applications](AD12-Shell.md#file-types-gui32) (implemented) | An application's manifest names the file endings it opens; the launcher's `app_spawn` path passes the file as an argument. The settings choose between several candidates | GUI28 | S |
| GUI33 (#384) | Themes | The palette of `klib::ui` and `klib::win` becomes one value loaded from the settings: dark (the present one), light, and high contrast, each with an accent colour. A change repaints the desk and reaches applications as an event, so no restart is needed | GUI28 | M |
| GUI34 (#385) | Icons | A manifest may carry an icon at two fixed sizes in the format of decision 5; the task buttons, the launcher, the title bar and the switcher show it. A small symbolic set covers the title-bar buttons, the status area and the dialogs | decision 5 | M |
| GUI35 (#386) | Editor and terminal follow-ups | Editor: find and replace, redo, a typed tab, Save As (through GUI15). Terminal: colour escape sequences and preserving the draft during history recall. Keep the reflow already delivered under GUI5 | GUI15 for Save As | M, two issues |
| GUI36 (#387) | System log viewer | A read-only call returns the kernel's recent log lines and diagnostic records (AD7), and an application shows and filters them. The call exists since AD25 (#445): `log_read`, call 48, with `klib::syslog`'s records (I113); the viewer reuses it. It gives the user what the serial log gives the host | GUI26 | S |
| GUI52 (#488) | The agent changes settings and the theme | A tool of the agent runtime (AD15) proposes a change of the settings store: the theme, the accent colour, the wallpaper and the applications started with the session. The agent panel shows the proposal and applies it only after the user's confirmation from its own keys, as for an install, so text from a file or the model cannot change the desk by itself (AD16) | GUI28, GUI33 | S |

## Milestone D: reach and polish

| ID | Issue | Scope and done-when | Depends | Size |
|---|---|---|---|---|
| GUI37 (#388) | [Keyboard layouts, repeat and pointer speed](AD12-Shell.md#keyboard-and-pointer-gui37) (implemented) | A layout table chosen in the settings replaces the fixed US table of `klib::kbd` for the modern profile, with dead keys; key repeat rate and pointer speed are settings | GUI28; GUI38 for letters outside ASCII | M |
| GUI38 (#389) | Text beyond ASCII | UTF-8 in the text service, the widgets, the editor and the terminal, with the coverage the two DejaVu faces have before they are cut and `?` for the rest; no shaping. This is the item that keeps AD11 open | none | L |
| GUI39 (#390) | Window contents at the screen's resolution | A window may ask for its content in screen pixels and learns the scale, so application text is as sharp at scale 2 as the frames. AD12-Look lists the soft text as a limitation. Old applications keep logical pixels | none | M |
| GUI40 (#391) | Composition off the timer tick | Composition moves from the tick of core 0 to its own kernel context with a frame pace, so a large damage does not delay scheduling, and its time per frame is counted and logged. Measure first: dragging the 640 by 400 terminal at 1920x1080 | measurement | M |
| GUI41 (#392) | USB keyboard and mouse in the modern profile | The xHCI and HID drivers of phase 7 (I45, I49) feed `Desk` in the modern profile. Without it the modern desktop has no input on a machine without an i8042 | none | M |
| GUI42 (#393) | Sound for applications | A sound service over the HD Audio driver (I50) with a bounded mixing queue, a volume in the status area and optional notification sounds. Coordinate with AD22, which moves that driver into a process | AD22 order | L |
| GUI43 (#394) | Clipboard types and drag and drop | The clipboard carries a type with its bytes (text, file list); dragging a file from the file manager onto a window delivers a drop event under the same focus rule as the clipboard | GUI31 | M |
| GUI44 (#395) | Session restore | Window places and sizes per application are kept in the settings store, and the applications open at shut-down are started again at the next boot when the user chooses so | GUI24, GUI28 | S |
| GUI45 (#396) | Wallpaper | A picture behind the windows in the format of decision 5, scaled once at start-up, chosen in the settings; the gradient remains the fallback and GUI47 supplies the default | decision 5, GUI33 | S |
| GUI46 (#397) | Accessibility pass | Every new element reachable and usable by keyboard alone, a text size setting above the screen's scale, the high-contrast theme checked for contrast, and focus never shown by colour alone. A screen reader is not proposed | GUI33 | M |
| GUI47 (#403) | TempleOS wallpaper and launcher | Convert [the header](art/TempleOS-wallpaper.svg) and [transparent launcher](art/TempleOS-mark.svg) on the host. Preserve the full wordmark and birds. The light, inset bottom panel has a single sword and scales launcher with no backing shape, text or duplicate search icon. Follow [D30 sizing](Desktop-Experience.md#appearance) and verify smooth edges, focus and hit targets at both scales | GUI45, GUI34 | S |

## Developer desktop extensions

The [interaction guide](Desktop-Experience.md) defines shared behaviour and acceptance scenarios. Dependencies name related work for integration. Priorities apply within the delivery order below.

| ID | Issue | Priority | Coordinate with | Done when |
|---|---|---|---|---|
| GUI53 ([#561](https://github.com/AMisljenovic/templeos-rs/issues/561)) | First boot with offline development tools | Critical | GUI24, AD20 X4 (#543) | Build on the [desktop and developer images](Distribution.md) for Terminal, Editor and the shell. Open a sample project and save a new file on a clean offline boot. Retry interrupted setup without replacing user data. Explain missing tools and provide recovery from an empty launcher. |
| GUI54 ([#562](https://github.com/AMisljenovic/templeos-rs/issues/562)) | Universal search and command palette | Critical | GUI19, GUI30 | Extend the same launcher to workspace files, settings, applications, commands and calculations. Test keyboard selection, empty results and offline use. Preview actions before execution and require explicit selection and submission for agent requests. |
| GUI55 ([#563](https://github.com/AMisljenovic/templeos-rs/issues/563)) | [Configurable application shortcuts](AD12-Shell.md#shortcuts-gui55) (implemented: launch keys and remapping; the guide's other keys come with their rows, such as GUI22 for workspaces) | High | GUI23, GUI28 | Add the desktop bindings in the interaction guide. List focused application keys, detect conflicts and let the user reset bindings. Verify persistence and keyboard-only operation without stealing terminal input. |
| GUI56 ([#564](https://github.com/AMisljenovic/templeos-rs/issues/564)) | Pinned apps and recent projects | High | GUI7, GUI19, GUI28 | Pin, reorder and unpin apps. Show running, minimised and attention states, full titles on hover, context menus and recent projects. Test overflow, removal, clearing history and reboot. Match the approved panel and window controls. |
| GUI57 ([#565](https://github.com/AMisljenovic/templeos-rs/issues/565)) | Workspace overview and window groups | High | GUI10, GUI21, GUI22 | Preview desks and snap targets. Switch or restore a group of snapped windows after interruption. Test keyboard and pointer paths, closing a group member, showing the desktop and returning to it. |
| GUI58 ([#566](https://github.com/AMisljenovic/templeos-rs/issues/566)) | [Structured agent tasks and recovery](AD15-Agent.md#task-recovery-gui58) | Critical | AD15, AD16 | Show a single authoritative state, current step, location, progress, expandable history and raw details. Persist conversations per workspace with clear controls. Exercise approval, rejection, cancel, retry, resume, rollback and disconnect with a manual route back to work. |
| GUI59 ([#567](https://github.com/AMisljenovic/templeos-rs/issues/567)) | Diff review and source diagnostics | Critical | AD12, AD15 | Review multi-file additions and deletions with file and line navigation. Open diagnostics directly in Editor. Handle stale content and missing paths safely. Test keyboard review and rejection without writing changes. |
| GUI60 ([#568](https://github.com/AMisljenovic/templeos-rs/issues/568)) | Terminal tabs, splits and search | High | GUI35, GUI49 | Support tabs, horizontal and vertical splits, inline editing, reverse history search, scrollback search, zoom and command status with duration. Open paths and diagnostics. Preserve independent directories, selection, drafts and cancellation when switching panes. |
| GUI61 ([#570](https://github.com/AMisljenovic/templeos-rs/issues/570)) | Shared project navigation | Critical | GUI30, GUI31 | Open the same project or directory in Files, Editor, Terminal and Agent. Preserve the current path across handoffs and open a specific line. Test spaces, renamed files, a denied path and offline manual use. Keep workspace grants unchanged. |
| GUI62 ([#571](https://github.com/AMisljenovic/templeos-rs/issues/571)) | Clipboard history and privacy | Medium | GUI28, GUI43 | Provide bounded history with keyboard selection, clear, disable and sensitive-content exclusion. Test focus changes, expiry and disabled collection. Preserve clipboard access rules and keep history out of agent context by default. |
| GUI63 ([#572](https://github.com/AMisljenovic/templeos-rs/issues/572)) | Application and package manager | High | AD18, GUI15 | List installed apps, versions and package origins. Inspect, install, update, export, remove and restore an earlier revision with explicit confirmation. Verify a failed install leaves the previous version launchable. |
| GUI64 ([#573](https://github.com/AMisljenovic/templeos-rs/issues/573)) | System information and resource dashboard | High | GUI26, GUI27, GUI36 | Extend the task manager with system information, disk usage by directory, memory and CPU history, network status and diagnostics. Link to filtered logs. Test unavailable devices, bounded scans and a responsive UI during refresh. |
| GUI65 ([#574](https://github.com/AMisljenovic/templeos-rs/issues/574)) | Offline help and command reference | High | GUI23, AD10 | Provide searchable local help, examples for every shipped command, shortcut lookup and contextual help from applications. Verify offline navigation and useful output for an unknown command. |
| GUI66 ([#575](https://github.com/AMisljenovic/templeos-rs/issues/575)) | Calculator and desktop utilities | Medium | GUI16, GUI54 | Share arithmetic between the launcher and calculator. Add a clock and timer with cancel and expiry feedback. Test invalid expressions, overflow, copying results and timer dismissal. |
| GUI67 ([#576](https://github.com/AMisljenovic/templeos-rs/issues/576)) | Region capture and image viewer | Medium | GUI25, GUI32 | Select or cancel a screenshot region, preview the capture and open supported images with fit and zoom. Reject malformed or excessive dimensions. Use approved formats and verify capture bounds at both scales. |
| GUI68 ([#577](https://github.com/AMisljenovic/templeos-rs/issues/577)) | Trash and file recovery | High | GUI30, GUI31 | Add recoverable deletion, restore with conflict handling, and confirmed permanent deletion. Show progress and handle full storage or interruption without losing the original. Keep recovery within the permitted workspace. |
| GUI69 ([#578](https://github.com/AMisljenovic/templeos-rs/issues/578)) | Editor syntax highlighting and project search | High | GUI30, GUI35 | [Editor](AD12-Editor.md#project-search-and-rust-highlighting-gui69) highlights Rust, searches nested projects and quick-opens files by keyboard. Tests cover large files, cancellation, stale locations and byte-identical saves. |
| GUI70 ([#579](https://github.com/AMisljenovic/templeos-rs/issues/579)) | Build, test and diagnostics dashboard | High | AD17, GUI59 | Run manual local builds and tests offline. Show target, local or remote execution, status, duration, output and navigable diagnostics. Verify failure, cancellation and rerun. Keep install and remote execution explicit. |
| GUI71 ([#580](https://github.com/AMisljenovic/templeos-rs/issues/580)) | Autosave and document recovery | High | GUI15, GUI30 | Keep recoverable drafts separate from saved files. After a crash, compare, restore or discard drafts. Test conflicts, low space and ordinary Save, Discard and Cancel without silently overwriting external edits. |
| GUI72 ([#581](https://github.com/AMisljenovic/templeos-rs/issues/581)) | Desktop usability and responsiveness benchmarks | High | GUI53, GUI61, GUI70 | Exercise the end-to-end workflow in the interaction guide in QEMU at scales 1 and 2. Record input latency, launch time, drag frame times and idle CPU with build and VM configuration. Establish repeatable baselines before setting budgets. |

## Left out, with the reason

- Translucency, blur and animations: software composition in a tick has no time for them, and they add nothing to function.
- User accounts and a lock screen: the main plan excludes several users from the first modern release.
- Several monitors, a change of resolution without a restart, and GPU acceleration: the display is the one GOP mode chosen before `ExitBootServices`.
- A browser, printing, Bluetooth, Wi-Fi, input methods for Asian scripts, and a screen reader: each is larger than this whole list.
- Desktop icons and widgets on the desk: the launcher and the file manager cover their use.
- Modern processes on several cores: this is scheduler work outside the GUI, and it belongs in the main plan if the task manager's numbers show a need.

## Order and gates

Follow the [delivery sequence](Desktop-Experience.md#delivery-and-acceptance) for the new work. D27 and D29 retain precedence.

Milestone A needs no decision but 4 and has no dependency outside `klib::win`. GUI1, GUI2, GUI8, GUI9, GUI11 and GUI12 can start at once; at most two run together, since all of them edit `klib/src/win.rs`. Milestone B starts with GUI13, which GUI14, GUI15 and GUI20 wait for. Milestone C starts with the two contract rows, GUI26 and GUI28. Milestone D rows are independent of each other.

The user set this order for the terminal and its surroundings on 2026-12-12 (D27): GUI48 first, then GUI30, so that the current directory has depth before the file manager is built, then GUI49, GUI50 and the terminal half of GUI35 (colour escape sequences), ahead of the other open rows of their milestones. GUI51 and GUI52 follow the themes (GUI28, GUI33).

Every row follows the present pattern: the rule in `klib` with host tests, the call in the kernel with a culprit that passes bad arguments, a QEMU scenario at scales 1 and 2 driven through the monitor, and a screenshot added with `shots.py`. A row that adds a call extends the version-1 call table and [AD6-Process-Contract.md](AD6-Process-Contract.md); a row that changes a design choice records an I entry in section 10 of [RustPort-Plan.md](RustPort-Plan.md). Everything is claimed for QEMU only (D16).
