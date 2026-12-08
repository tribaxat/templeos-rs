# P7 HID host-tested logic

This slice of [issue #26](https://github.com/AMisljenovic/templeos-rs/issues/26) adds `klib::hid`, a hardware-independent module that turns USB HID boot-protocol reports into the input the kernel already consumes. It builds on the merged `klib::usb` descriptor types from issue #25. It boots nothing and changes no kernel code. The only shared-source registration is `pub mod hid;` in `klib/src/lib.rs`.

## Design

The keyboard decoder emits the PS/2 scan-code set 1 bytes an i8042 keyboard would send. The kernel can insert them into `KBD.fifo2`, where `kernel/src/kbd.rs` already passes every byte through `klib::kbd::kbd_build_sc`. Modifier flags, lock keys, the keypad map, `<CTRL-ALT>` handlers and scan-code messages therefore behave exactly as with PS/2. A host test feeds the decoder's output through `kbd_build_sc` and `scan_code2char` and checks the typed characters.

* `Keyboard::report` takes an 8-byte boot report (modifier byte, reserved byte, six usages); extra bytes are ignored and shorter reports return `Error::Invalid` without changing state. It diffs against the previous report and emits key releases, modifier releases, modifier presses and key presses, in that order. A usage repeated in the array is pressed once. Non-US # (0x32) is folded into backslash (0x31), the same key position, so one physical key never gives two makes. Usages without a set 1 code are ignored. Print Screen emits `E0 2A E0 37` and `E0 B7 E0 AA`. Pause is ignored: its PS/2 sequence `E1 1D 45 E1 9D C5` reaches `kbd_build_sc`, which handles only the E0 prefix, as a ctrl release and a num lock toggle. It is emitted once the kernel decoder handles E1.
* A report with ErrorRollOver, POSTFail or ErrorUndefined (usages 1 to 3) in the key array is phantom state: the modifiers are applied and the held keys stay down until a clean report arrives.
* `Keyboard::release_all` emits a release for every held key and modifier. The kernel calls it on detach and before a reconnected device's first report, so no modifier stays held.
* `mouse` turns a boot mouse report (buttons, signed dx, signed dy, optional wheel byte) into `MsPkt`: the five buttons and the dx, dy, dz deltas that `kernel/src/ms.rs` `hndlr` derives from a PS/2 packet and adds to `ms_hard.prescale`. HID y already grows downwards; the wheel sign is inverted to match the PS/2 z axis. Reports shorter than three bytes are rejected. Bits 3 and 4 of the button byte become buttons 4 and 5, and a fourth byte is read as the wheel; boot protocol leaves both device-specific.
* `boot_interfaces` selects class 3, subclass 1 interfaces with protocol 1 (keyboard) or 2 (mouse) from a validated `Configuration`, each with its first interrupt-IN endpoint large enough for its boot report (8 bytes for a keyboard, 3 for a mouse).
* `set_protocol_boot`, `set_idle` and `get_report_input` build the 8-byte setup packets for SET_PROTOCOL(boot), SET_IDLE and GET_REPORT(Input). The merged `usb` module has no setup-packet type, so these are plain arrays; the length passed to `Endpoint::submit` for EP0 is the packet's wLength.

## Where kernel transport is required

The following needs the xHCI driver of issue #25 and is not implemented:

* Enumeration and configuration of the device, the boot-protocol and idle requests over EP0, and the interrupt-IN polling loop that passes each completed report to `Keyboard::report` or `mouse`.
* Inserting the keyboard bytes into `KBD.fifo2` and applying `MsPkt` to `ms_hard` with `ms.rs`'s `set_pre`/`set_post`. `ms.rs` currently reads PS/2 packets inside `hndlr`; the integration needs a split that applies a decoded packet. That is a change to `ms.rs`, which this slice was told not to make.
* The Pause key, which needs E1 handling in the kernel's scan-code decoder.
* Key repeat. PS/2 keyboards repeat in hardware; HID keyboards do not, and SET_IDLE repeats only the unchanged report, which the decoder ignores. The kernel must resend the last pressed key's make code after the typematic delay.
* Keyboard LEDs. `kbd_build_sc` returns true when a lock key changes; a USB keyboard needs SET_REPORT(Output) with the lock bits.
* The USB-only desktop with PS/2 fallback, and reconnect validation in QEMU.

## Validation

Executed on this branch with Rust stable:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test -p klib
cargo build --target x86_64-unknown-uefi
git diff --check
```

The eleven `hid::` tests cover typing letters, digits and shifted keys through `kbd_build_sc`, release ordering, E0 keys, duplicate usages, the backslash alias, phantom state, every truncated report, Print Screen, Pause leaving held ctrl, shift and alt flags and num lock unchanged in `kbd_build_sc`, a table check that every usage 4 to 0x65 has a distinct code (backslash and non-US # share 0x2B), a deterministic single-byte mutation sweep that checks every make has one matching break and `release_all` leaves nothing down, mouse sign extension and wheel, the setup packets, and interface selection on a composite keyboard and mouse configuration. No VM was booted and no kernel gate was run: no kernel file changed.
