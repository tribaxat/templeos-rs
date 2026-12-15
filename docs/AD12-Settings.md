# AD12: the Settings application (GUI29)

Status: issue #380, split by page. The date and time, network and about pages are implemented. Display (`Display.TXT`, applied at the next boot), installed applications with removal and system updates and slots (AD19) follow in later pull requests. Settings loads the [GUI33 palette](AD12-Look.md#themes-gui33) on launch and on event 7. Appearance controls and keyboard and pointer controls (#388) remain separate follow-ups. Claimed for QEMU only (D16).

| File | What |
|---|---|
| `klib/src/prefs.rs` | The rules, with host tests: typed time zones, their labels, the line of calls 56 and 57, the local clock and what each write result tells the user |
| `tools/apps/settings.rs` | The application, in the desktop and developer images as `Settings` and `/Modern/Settings.ELF` |
| `tools/apps/session.rs` | Starts Settings from its fixed image and grants right 4 |
| `tools/scripts/test_gui29_settings.py` | The QEMU scenario below |

## Who may write

The settings store of [GUI28](AD12-Shell.md#settings-gui28) accepts call 57 only from a process the supervisor granted right 4 (`GRANT_SETTINGS`). The installed session loads `/Modern/Settings.ELF` as fixed image 5, after the four first-use images of I120 (I129). When the launcher asks for `Settings`, the session starts image 5 with `process_spawn`, grants right 4 and logs `launch Settings grant 0`. It never grants the right to an installed package, so an application someone installs or a product agent publishes under the name `Settings` cannot write settings: product sessions refuse such an install with `E_RIGHTS`, and a copy started any other way, for example `Settings` typed in Term, runs without the right. Its writes return `E_RIGHTS` and the page says to open Settings from the launcher. A desktop session still lets the supervisor install a package named `Settings`; it gets no right. Try Eve has no fixed images, so its launcher starts the installed package without the right; its RAM drive C refuses writes anyway. Index 5 means Settings only in the fixed image list: a development build's `/Modern/Run.TXT` lists its own images, and its supervisor decides what index 5 is. If the grant fails, the session shows `Settings cannot save changes. Reopen it` in the panel.

## Pages

The window opens at 600 by 300 logical pixels with a minimum of 560 by 260. A list on the left selects the page: Date and time, Network, About, Appearance, Keyboard and pointer. Up and Down move through it, Tab and Shift+Tab move between the list, the offset field and Apply, Esc closes the window.

**Date and time.** The page shows the local time, UTC and the saved time zone, for example `UTC+05:30`. Tab into the field selects the whole offset, so typing replaces it. The field accepts an optional `UTC`, a sign, one or two hour digits and optional minutes, with or without a colon: `+5:30`, `utc-3`, `0545`. Enter or Apply writes it. A value outside -12:00 to +14:00, or one that does not parse, is refused before any call and the saved value stays. A successful write updates the page, the panel clock and every window that listens for event 7. Each result has one message: saved; not allowed; refused; drive C cannot save; or interrupted, which asks for a restart. The application rereads the store after every attempt and on event 7, so the page always shows what is saved.

Event 7 refreshes the saved label and palette. Once the user edits the field, the draft survives focus changes, refused writes and external changes, even when another writer briefly saves the same text. A successful local Apply ends the edit. A clean field follows external offset changes and stays selected for replacement if it has focus.

**Network.** Whether a network device runs and its received and sent frame counts, from call 45.

**About.** The system name, uptime, free memory, processes and the free and total space of drive C, from call 45.

## Scenario

`test_gui29_settings.py` installs the desktop image on a QEMU NVMe disk. A separate development boot uses `Run.TXT` and a test supervisor. The supervisor grants right 4 to Settings and to short-lived writers. With Apply focused and `UTC+05:30` pending, the writers switch the theme to light and the accent to green, then save 330 and −180 minutes. The supervisor waits for Settings to draw the saved value after each offset change. The draft must survive both events. Enter must save 330 minutes. With the clean field focused, a writer restores zero and the input must follow. Only the probe build reports the field, focus and saved offset to its supervisor.

After the client reports each requested draw, the supervisor composes the screen and logs its hash. The paused Date, Network and About dumps must match those hashes. The host locates the Settings client from its window position and scale, checks the page heading against the reviewed captures and samples the canvas and focused control inside the client.

Three release desktop boots follow on the same disk with `-nic none`.

1. Scale 1. Settings from the launcher reads `+00:00`. The application itself refuses `+15:00` before any call, with the store unchanged (`settings write -8 stored Some(0)`); `test_gui28_settings.py` covers the kernel's own validation of call 57. `+5:30` is saved (`Some(330)`). `Settings` typed in Term reads `+05:30`; its `-3` returns `E_RIGHTS` and the store stays at 330.
2. Scale 2, the same disk. Settings reads `+05:30` after the reboot, saves `-3:30`, and shows the network and about pages.
3. Scale 1. Settings reads `-3:30`.

Each release boot requires exactly one grant and the expected write results in order. Print Screen captures the composed surface. The host waits for each save before sending the next input and reads the PPM files from drive C after QEMU exits. It checks the display size, light canvas, green focus outline, heading and the rendered success or denial message, network state or About description. The screenshots are in [docs/screenshots](screenshots/README.md).
