# Eve desktop interaction guide

The user approved this design on 2026-12-12 (D30). The [roadmap](Modern-GUI-Roadmap.md) tracks implementation. The [preview checkpoints](Agent-Desktop-Plan.md#eve-developer-preview-1) remain the release criteria. Scope is the modern profile in QEMU. Adam retains its compatibility desktop.

## Try the design

Open the local [HTML prototype](../tools/prototypes/eve.html) in a browser. Click the sword and scales, type `term`, and press Enter. Try `find temple` before and after **Apply & test** in Agent. The result changes from no match to `TempleOS`. Undo reverses the change. Click an app icon in a title bar to cycle through snap positions. Settings switches between the TempleOS and dusk backgrounds.

The prototype runs offline. Its project lives in memory and reload discards edits. The agent, commands and tests are scripted. There is no compiler, model connection or disk access. Browser shortcuts can intercept Super, so the demo also accepts Ctrl+K. Its dimensions illustrate proportions. Native acceptance requires real guest actions and screenshots.

## Appearance

- Keep floating windows, keyboard tiling and a bottom panel. Use light surfaces, centred titles, the app icon at left and three controls at right. A down chevron minimises, an up chevron maximises, a diamond restores and an X requests close. Use a red close hover. Preserve accessible names and keyboard focus. Keep editor source and terminal output dark in the light desktop.
- Use the [TempleOS header](art/TempleOS-wallpaper.svg) by default. Keep the full gold wordmark, sky, birds, sword and scales visible when the desktop is clear. Use the gradient as fallback. Dusk is optional. Convert assets on the host as specified by D23.
- Give the panel a narrow inset and rounded corners. Start at 48 logical pixels with a 40-pixel [transparent launcher](art/TempleOS-mark.svg). Keep the silver blade and two gold pans legible. No coloured badge, Eve label or separate magnifier. This replaces the earlier 40/32 panel and launcher sizing. Reserve panel space when maximising and snapping.
- Use sky blue, steel and gold for the app family. Give Agent the winged shield, Files the bird, Editor the gold pencil and Terminal the gold prompt. Use the prototype as the drawing reference. Keep tray glyphs simple. Show pinned and running apps, an active indicator, workspace, status, notifications, clock, date and show-desktop control. Expose full task titles on focus and hover. Collapse overflow before controls collide. Implemented so far ([GUI56](AD12-Shell.md#pins-and-recent-projects-gui56)): pinned apps with context menus, running, minimised and attention marks, full-title tips and recent projects in the launcher, on the present 28-pixel panel.
- Start with 14–15 logical pixel body text, 12–13 for secondary labels, 32–36 for title bars, 30–34 for buttons, 24/32 for app icons, 8–10 for corner radii and a 2-pixel focus outline. Use 4, 8, 12, 16 and 24 pixel spacing. Verify at both scales and larger text sizes. Never rely on colour alone. Keep light, dark and high-contrast themes, live accent changes and coordinated application colours. Avoid blur and animation in the software compositor.

The dark theme starts with desk `#10141D`, windows `#1B202B`, raised surfaces `#252C39`, fields `#121720`, text `#E7ECF4`, secondary text `#A5B0C2`, accent `#6CA4FF`, success `#59C890`, warning `#E6B85C` and error `#F07878`. Check contrast in actual controls before adopting these values.

## Find and switch

Open the same focused search from the launcher or Super+Space. Browse recent apps and projects, then type to filter. Search installed apps, settings and permitted project files locally. Use arrows, Enter and Esc throughout. Examples include `term`, `main.rs`, `network`, `logs`, `build`, `> restart`, `= 128 * 64` and `?`. Show the target and effect before a consequential action. Selecting `@ fix compiler error` opens an editable draft. Typing never sends a request.

Keep the existing global keys and Alt alternatives. Super+K lists actual bindings with search, categories and focused application actions. Resolve collisions visibly before saving a remap. Provide equivalent menu actions and a reset to defaults. Implemented so far ([GUI55](AD12-Shell.md#shortcuts-gui55)): Super+Enter, E, I and A, the existing window keys, remapping with refused collisions and reset in Settings' Shortcuts page, which also lists the terminal's keys. A remap keeps Super or Alt, so application keys always reach the focused window.

| Target keys | Behaviour |
|---|---|
| Super+Enter, E, I, A | Open Terminal, Files, Settings or Agent. |
| Super+D, Super+Tab, Alt+Tab, Alt+Shift+Tab | Toggle desktop, show workspace overview, switch forward or backward in recent focus order. |
| Super+Left/Right, Up, Down, F | Snap to a side, maximise or restore, minimise, toggle fullscreen. Drag to a corner for quarters with a preview. |
| Super+1–4, Super+Shift+1–4 | Switch desk or move the focused window there. |
| Super+V, N, Esc, Shift+R | Show clipboard history, notifications, power options or the previous session restore choice. |
| Ctrl+Shift+Esc, Print Screen, Alt+Print Screen, Super+Shift+S | Open task manager or capture the screen, window or selected region. |
| Ctrl+N, O, S, Shift+S, Z, Shift+Z, F, H | New, open, save, Save As, undo, redo, find and replace where applicable. |
| Ctrl+A, C, X, V, P, G | Select all, copy, cut, paste, quick-open in Editor and follow a source location. Preserve Terminal's selection-aware Ctrl+C and cancellation. |
| Ctrl+T, W, Tab, F2, F5, F11, Esc | Ctrl+T opens a tab, Ctrl+W closes it and Ctrl+Tab switches tabs. F2 renames, F5 refreshes, F11 toggles fullscreen and Esc dismisses. |

## Work on a project

Files provides breadcrumbs, editable paths, back, forward and parent navigation, tabs, favourites, recent places, list and icon views, sorting, selection, previews, properties, search and progress. Offer Open in Terminal, Editor and Agent. Respect nested directories and workspace limits. Confirm irreversible deletion. Offer Save, Discard and Cancel for unsaved work.

Terminal shows the directory at the caret, command state and exit status. Preserve bounded pipes and cancellation. After D27, extend the command set alongside GUI60 and GUI65. Document examples, limits and errors for each command.

| Order | Commands to deliver |
|---|---|
| D27 first | `echo`, `clear`, `ps`, `kill` belong to GUI50. |
| Everyday | `help`, `history`, `touch`, `rmdir`, `tree`, `which`, `df`, `du`, `free`, `uptime`, `date`, `uname`. |
| Text and environment | `less`, `cut`, `tr`, `tee`, `xargs`, `sleep`, `env`, `export`, `alias`, `source`. |
| Project actions | Expose `build`, `test`, `run`, `install`, `restore` and `logs` through existing services, with the same confirmations and grants as the GUI. |

Agent shows the active project and one current state. Separate the plan, progress, changed files, diagnostics and approval controls from expandable raw output. Label local and remote execution explicitly. Persist history by workspace. Keep approval on the trusted panel under AD16. On disconnect, offer manual editing, tests and local build. Recovery must distinguish retry, resume and rollback.

## Delivery and acceptance

The [distribution images](Distribution.md) already provision Term and shell in minimal, add Edit and basic commands in desktop, and add build and agent packages in developer. GUI53 verifies the complete offline first-use and recovery paths in desktop and developer. Keep the minimal package set small.

1. Deliver offline first boot and manual development. Coordinate GUI53 with [X4](Hard-Work-Decomposition.md#ad20-65-the-product-scenario). Keep GUI48 → GUI30 → GUI49 → GUI50 → terminal colours in GUI35. Include settings, task manager and logs for 13C.
2. Deliver widgets, dialogs, panel, branding, launcher, switching, snapping, notifications and power. Add GUI54–57 around their dependencies.
3. Connect Files, Editor, Terminal, Agent and package management. Prioritise GUI58, GUI59 and GUI61. Add terminal panes, recovery, project search and the build dashboard.
4. Finish workspace restoration, Unicode, layouts, native-resolution text, accessibility, clipboard, utilities and performance work. Apply keyboard and contrast checks throughout. Retain the [explicit exclusions](Modern-GUI-Roadmap.md#left-out-with-the-reason).

For GUI72, boot a fresh image, discover tools without external documentation, create a nested project, edit and save, snap Editor beside Terminal, build, run and follow a diagnostic. Review and approve a change, recover from a failing app, change a setting and restart. Verify files, settings and opted-in session restoration. Repeat manual development with networking absent. Record scale, resolution, configuration and timing samples for both scales. This longer usability scenario supplements D29.

## Design references

The [Plasma 6.8 desktop](https://kde.org/announcements/plasma/6/6.8.0/) informs the window chrome and panel. [KRunner](https://docs.kde.org/trunk_kf6/en/plasma-desktop/plasma-desktop/krunner.html) and [Spotlight](https://support.apple.com/en-gb/guide/mac-help/mh26783/26/mac/26) inform search and actions. [Windows Snap](https://support.microsoft.com/en-us/windows/experience/snap-your-windows), [GNOME Activities](https://help.gnome.org/gnome-help/shell-introduction.html) and [Omarchy hotkeys](https://learn.omacom.io/2/the-omarchy-manual/53/hotkeys) inform grouping, overview and keyboard access.
