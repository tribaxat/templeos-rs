# P7 HID host-tested logic

This slice of [issue #26](https://github.com/tribaxat/templeos-rs/issues/26) adds `klib::hid`, a hardware-independent module that turns USB HID boot-protocol reports into the input the kernel already consumes. It builds on the merged `klib::usb` descriptor types from issue #25. It boots nothing and changes no kernel code. The only shared-source registration is `pub mod hid;` in `klib/src/lib.rs`.

## Design

The keyboard decoder emits the PS/2 scan-code set 1 bytes an i8042 keyboard would send. The kernel feeds them into its IRQ 1 byte path, where `kernel/src/kbd.rs` already passes every byte through `klib::kbd::kbd_build_sc`. Modifier flags, lock keys, the keypad map, `<CTRL-ALT>` handlers and scan-code messages therefore behave exactly as with PS/2. A host test feeds the decoder's output through `kbd_build_sc` and `scan_code2char` and checks the typed characters.

* `Keyboard::report` takes an 8-byte boot report (modifier byte, reserved byte, six usages); extra bytes are ignored and shorter reports return `Error::Invalid` without changing state. It diffs against the previous report and emits key releases, modifier releases, modifier presses and key presses, in that order. A usage repeated in the array is pressed once. Non-US # (0x32) is folded into backslash (0x31), the same key position, so one physical key never gives two makes. Usages without a set 1 code are ignored. Print Screen emits `E0 2A E0 37` and `E0 B7 E0 AA`. Pause is ignored: its PS/2 sequence `E1 1D 45 E1 9D C5` reaches `kbd_build_sc`, which handles only the E0 prefix, as a ctrl release and a num lock toggle. It is emitted once the kernel decoder handles E1.
* A report with ErrorRollOver, POSTFail or ErrorUndefined (usages 1 to 3) in the key array is phantom state: the modifiers are applied and the held keys stay down until a clean report arrives.
* `Keyboard::release_all` emits a release for every held key and modifier. The kernel calls it on detach and before a reconnected device's first report, so no modifier stays held.
* `usb::mouse::Mouse` says where a report holds the buttons, X, Y and the wheel. `Mouse::parse` reads that from the report descriptor: the first report with buttons and relative X and Y of up to 16 bits each, in its first 32 bytes, with or without a report ID. `Mouse::BOOT` is the boot format (buttons, signed dx, signed dy, optional wheel byte), used when the descriptor has no such report or a report is longer than the endpoint's packet. `Mouse::packet` turns a report into `MsPkt`: the five buttons and the dx, dy, dz deltas that `kernel/src/ms.rs` `hndlr` derives from a PS/2 packet and adds to `ms_hard.prescale`. HID y already grows downwards; the wheel sign is inverted to match the PS/2 z axis. A report that ends before the motion, or has another ID, is rejected. In the boot format bits 3 and 4 of the button byte become buttons 4 and 5, and a fourth byte is read as the wheel; boot protocol leaves both device-specific.
* `boot_interfaces` selects class 3, subclass 1 interfaces with protocol 1 (keyboard) or 2 (mouse) from a validated `Configuration`, each with its first interrupt-IN endpoint large enough for its boot report (8 bytes for a keyboard, 3 for a mouse).
* `set_protocol`, `get_report_descriptor`, `set_idle` and `get_report_input` build the 8-byte setup packets for SET_PROTOCOL, GET_DESCRIPTOR(Report), SET_IDLE and GET_REPORT(Input). The merged `usb` module has no setup-packet type, so these are plain arrays; the length passed to `Endpoint::submit` for EP0 is the packet's wLength.

## Kernel use

The kernel consumes this module since #26's integration; see [P7-HID-Integration.md](P7-HID-Integration.md). Two helpers serve it:

* `Keyboard::held` names the key that repeats: the last key with a scan code pressed while it is still held. Pause and unknown usages emit nothing and leave it unchanged. A new modifier press stops the repeat, as on a PS/2 keyboard; phantom-state reports keep it. `Keyboard::repeat` emits its make code again.
* `typematic` turns the byte of PS/2 command 0xF3, which `KbdTypeMatic` sends, into the delay and period a PS/2 keyboard uses.

Pause remains ignored until the kernel's scan-code decoder handles E1, and keyboard LEDs are not driven.

## Validation

Executed on this branch with Rust stable:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test -p klib
cargo build --target x86_64-unknown-uefi
git diff --check
```

`Held` records which keys a byte stream left down and releases them; the kernel uses it for its USB input process, whose messages are in `klib::hidchan` ([input process](P7-USB-Runtime.md#input-process-761)).

The `hid::` tests cover the repeat target and the typematic byte, and typing letters, digits and shifted keys through `kbd_build_sc`, release ordering, E0 keys, duplicate usages, the backslash alias, phantom state, every truncated report, Print Screen, Pause leaving held ctrl, shift and alt flags and num lock unchanged in `kbd_build_sc`, a table check that every usage 4 to 0x65 has a distinct code (backslash and non-US # share 0x2B), a deterministic single-byte mutation sweep that checks every make has one matching break and `release_all` leaves nothing down, the setup packets, and interface selection on a composite keyboard and mouse configuration. The `usb::mouse::` tests cover sign extension and the wheel, the boot format, QEMU's descriptor, one with the fields of the Phase 8 PC's mouse, report IDs, 12-bit axes, malformed descriptors and a mutation sweep. The kernel side is validated by `test_usb.py hid`, described in the integration document.
