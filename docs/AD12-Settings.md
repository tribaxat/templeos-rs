# AD12: the Settings application (GUI29)

Issue #380 is split by page. Display, Appearance, Keyboard and pointer (#388), Date and time, Network, About and [Updates](#updates) (AD19) are implemented. Installed applications with removal follow in a later pull request. Claimed for QEMU only (D16).

| File | What |
|---|---|
| `klib/src/prefs.rs` | The rules, with host tests: typed time zones, their labels, the line of calls 56 and 57, the local clock, what each write result tells the user and what the Updates page says of a slot |
| `tools/apps/settings.rs` | The application, in the desktop and developer images as `Settings` and `/Modern/Settings.ELF` |
| `tools/apps/session.rs` | Starts Settings from its fixed image and grants right 4 |
| `tools/scripts/test_gui29_settings.py` | The QEMU scenario below |

## Who may write

The settings store of [GUI28](AD12-Shell.md#settings-gui28) accepts call 57 only from a process the supervisor granted right 4 (`GRANT_SETTINGS`). The installed session loads `/Modern/Settings.ELF` as fixed image 5, after the four first-use images of I120 (I129). When the launcher asks for `Settings`, the session starts image 5 with `process_spawn`, grants right 4 and logs `launch Settings grant 0`. It never grants the right to an installed package, so an application someone installs or a product agent publishes under the name `Settings` cannot write settings: product sessions refuse such an install with `E_RIGHTS`, and a copy started any other way, for example `Settings` typed in Term, runs without the right. Its writes return `E_RIGHTS` and the page says to open Settings from the launcher. A desktop session still lets the supervisor install a package named `Settings`; it gets no right. Try Eve has no fixed images, so its launcher starts the installed package without the right; its RAM drive C refuses writes anyway. Index 5 means Settings only in the fixed image list: a development build's `/Modern/Run.TXT` lists its own images, and its supervisor decides what index 5 is. If the grant fails, the session shows `Settings cannot save changes. Reopen it` in the panel.

## Pages

The window opens at 600 by 300 logical pixels with a minimum of 560 by 260. A list on the left selects the page: Date and time, Network, About, Appearance, Keyboard and pointer, Display, Shortcuts ([GUI55](AD12-Shell.md#shortcuts-gui55)), [Updates](#updates). Up and Down move through it, Tab and Shift+Tab move between the list and the active page’s controls, Esc closes the window.

**Date and time.** The page shows the local time, UTC and the saved time zone, for example `UTC+05:30`. Tab into the field selects the whole offset, so typing replaces it. The field accepts an optional `UTC`, a sign, one or two hour digits and optional minutes, with or without a colon: `+5:30`, `utc-3`, `0545`. Enter or Apply writes it. A value outside -12:00 to +14:00, or one that does not parse, is refused before any call and the saved value stays. A successful write updates the page, the panel clock and every window that listens for event 7. Each result has one message: saved; not allowed; refused; drive C cannot save; or interrupted, which asks for a restart. The application rereads the store after every attempt and on event 7, so the page always shows what is saved.

Event 7 refreshes the saved label and palette. Once the user edits the field, the draft survives focus changes, refused writes and external changes, even when another writer briefly saves the same text. A successful local Apply ends the edit. A clean field follows external offset changes and stays selected for replacement if it has focus.

**Network.** Whether a network device runs and its received and sent frame counts, from call 45.

**About.** The system name, uptime, free memory, processes and the free and total space of drive C, from call 45.

**Appearance.** Use minus and plus or Tab to a row and press Left or Right. Theme cycles through dark, light and high contrast. Accent cycles through blue, green, orange and purple. Each step saves immediately through call 57. Settings reads the [GUI33 palette](AD12-Look.md#themes-gui33) through call 56 on launch, after each attempt and on event 7. If a write is interrupted, the labels and colours still show the current session values. The page keeps “Interrupted. Restart and check.” for the rest of that Settings instance because [journal recovery](AD12-Shell.md#settings-gui28) can apply the change on restart.

**Keyboard and pointer.** Use the minus and plus buttons or Tab to a row and press Left or Right. Layout cycles through US, UK, German and US International. Repeat delay changes in 250 ms steps, repeat rate by one per second and pointer speed by five percentage points. Shift with an arrow selects the minimum or maximum delay or rate, or moves pointer speed by 50 points. Each change saves immediately. The page reads the [effective values](AD12-Shell.md#keyboard-and-pointer-gui37) after each attempt and on event 7.

## Display

Active shows what the current desktop uses. Saved shows the next request, or Automatic when there is no usable saved request. Edit Resolution and Scale, then press Enter or click Save. For example, `1920x1080` supports scales 1 and 2 when offered by GOP. The setting changes on disk immediately. The running screen stays at its original resolution and scale.

Call 56 with `display_active` or `display` returns the corresponding `key=WIDTHxHEIGHT@SCALE` line with LF, or `E_NOENT` when absent. Call 57 accepts `display=WIDTHxHEIGHT@SCALE` only for a usable resolution recorded at boot and a scale leaving at least 640x480 logical pixels. Invalid or unsupported input returns `E_INVAL`. After checking right 4 and confinement the kernel requires a unique disk admitted by the [boot reader](AD11-Display.md#installed-request), rechecks the disk identity and commits the line without the key to `C:/Modern/Display.TXT`. Missing admission returns `E_IO` even for an unchanged request. The page reports “Display setting not saved.” and keeps the previous Saved value. A successful change sends event 7.

## Updates

The page shows both [system slots](AD19-Update.md#slot-format): the state and the version of each. It reads them when it opens. Choose another page and return to read them again.

Call 56 with `slot.a` or `slot.b` returns `slot.<a|b>=<state> <version>` with LF, without the space and the version when the slot has no readable manifest. A line is at most 82 bytes. The call reads the boot-state record and the slot's header and manifest, and writes nothing. It does not verify the slot, so no state claims that the slot is intact. `klib::update::slot_line` holds the rule and `klib::prefs::slot` the page's words. The first row that applies wins.

| State | Page | When |
|---|---|---|
| `running`, `trial` | Running now, Running on trial | This boot started from the slot; on trial while the record still names it as the trial |
| `pending` | Starts at the next restart | The record names the slot as the trial, with a try left and the stamp the slot holds |
| `confirmed` | Kept, worked before | The slot is confirmed and holds the stamp the record vouches for |
| `failed` | Update failed, not used | The slot is a trial that will not start again, or the last rollback left it and no valid header was written to it since |
| `staged` | Written, not in use | A valid header that the record does not know |
| `empty` | Empty | No valid header |

The two keys need right 4 and an unconfined process, checked before the disk is read: `E_RIGHTS` otherwise. AD19's status is the supervisor's, and the supervisor gives that right only to the fixed Settings image. A boot without the selector's hand-over, Try Eve included, returns `E_NOENT`, and the page says that the system was not started from a slot. `E_IO` means that the disk, the record or the slot cannot be read.

The page changes nothing. Staging, activation and confirmation, the manual return to the other slot included, stay with the supervisor (calls 37 and 38).

## Scenario

The Updates scenario boots a copy of the fresh installation from its own selector. At scale 1 the launcher copy shows slot A running and slot B empty, and the Term copy is refused. The host then writes slot B and a trial record with one try left. At scale 2 the page shows B on trial and A kept. Nothing confirms the trial, so the next boot returns to A and the page shows that the update failed. The last boot starts a development kernel with a probe in slot B. A process without right 4 gets `E_RIGHTS`. One with the right reads both exact lines and is refused for a short buffer, an unwritable buffer, an unreadable key, six malformed names, a write of a slot line and calls 37 and 38's status and confirmation.

The Display scenario boots a copy of the fresh installation from its own selector. It saves 1920x1080 at scale 2 from the default desktop, rejects an impossible scale, an unavailable resolution and the Term copy, then saves scale 1 for the same resolution. A third boot applies that scale. The host checks the on-disk request and the active geometry separately. A direct boot with the same disk and a launcher grant must refuse a save. With a temporary 1024x768 ESP override and the selector, saving scale 2 succeeds. Removing the override applies that choice. The test then saves scale 1 again.

The AD8 commit fault stops a guest write of 1920x1080 at scale 2 after the journal header flush. The recovery boot must use the firmware default (1280x800), replay a nonempty transaction, accept a no-op save of the recovered value and leave the new request on disk with a clear journal. The next clean boot must use scale 2. The tests use only disposable QEMU images.

`test_gui29_settings.py` installs the desktop image on a QEMU NVMe disk. A separate development boot uses `Run.TXT` and a test supervisor. The supervisor grants right 4 to Settings and to short-lived writers. With Apply focused and `UTC+05:30` pending, the writers switch the theme to light and the accent to green, then save 330 and −180 minutes. The supervisor waits for Settings to draw the saved value after each offset change. The draft must survive both events. Enter must save 330 minutes. With the clean field focused, a writer restores zero and the input must follow. Only the probe build reports the field, focus and saved offset to its supervisor.

After the client reports each requested draw, the supervisor composes the screen and logs its hash. The paused Date, Network and About dumps must match those hashes. The host locates the Settings client from its window position and scale, checks the page heading against the reviewed captures and samples the canvas and focused control inside the client.

Three release desktop boots follow on the same disk with `-nic none`.

1. Scale 1. Settings from the launcher reads `+00:00`. The application itself refuses `+15:00` before any call, with the store unchanged (`settings write -8 stored Some(0)`); `test_gui28_settings.py` covers the kernel's own validation of call 57. `+5:30` is saved (`Some(330)`). `Settings` typed in Term reads `+05:30`; its `-3` returns `E_RIGHTS` and the store stays at 330.
2. Scale 2, the same disk. Settings reads `+05:30` after the reboot, saves `-3:30`, and shows the network and about pages.
3. Scale 1. Settings reads `-3:30`.

The probe feeds `E_RECOVERY` followed by `E_IO` to the Appearance result handler and checks that the restart instruction survives event 7. The granted writer checks both the light theme and green accent before and after each invalid name. On boot 1 the Term copy must keep light and green after two refused writes. On boot 2 the launcher copy saves high contrast and orange. Boot 3 checks the same Appearance rows and palette before stepping back to light and green.

The Term copy on boot 1 must also be refused a layout change. On boot 2 the launcher copy saves UK, 750 ms, 12 repeats per second and 105% pointer speed. Boot 3 compares the four displayed values with boot 2. Separately, `test_gui37_input.py` selects settings on blank journaled disks at both scales, then checks the resulting characters, dead keys, USB repeat and pointer movement.

Each release boot requires exactly one grant and the expected write results in order. Print Screen captures the composed surface. The host waits for each save before sending the next input and reads the PPM files from drive C after QEMU exits. It checks the display size, light canvas, green focus outline, heading and the rendered success or denial message, network state or About description. The screenshots are in [docs/screenshots](screenshots/README.md).
