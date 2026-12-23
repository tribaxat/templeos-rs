# P7 HID keyboard and mouse input

USB boot-protocol keyboards and mice ([issue #26](https://github.com/tribaxat/templeos-rs/issues/26)) feed the kernel's existing keyboard and mouse paths. They work wherever the xHCI runtime of [P7-USB-Runtime.md](P7-USB-Runtime.md) runs: a debug `KERNEL_USB=qemu` build on QEMU's controller (I45). Every other build keeps PS/2 input only. The decoding is the host-tested `klib::hid` ([P7-HID-Host-Logic.md](P7-HID-Host-Logic.md)); decision I49 records the design. This page describes the compatibility profile; in the modern profile the same transport feeds the desk instead (GUI41, I115, [AD11-Windows.md](AD11-Windows.md)).

## Transport: the USB service task

* After `SET_CONFIGURATION`, `usb.rs` selects the boot interfaces of the validated configuration (class 3, subclass 1, protocol 1 or 2, `klib::hid::boot_interfaces`). To a keyboard it sends SET_PROTOCOL(boot) and SET_IDLE(0) over EP0. From a mouse it reads the report descriptor and sends SET_PROTOCOL(report), or SET_PROTOCOL(boot) when the descriptor has no usable report. The mouse of the Phase 8 PC (`1532:0099`) sent its own format after SET_PROTOCOL(boot) too, with 16-bit motion after the wheel, so its buttons and wheel worked and the pointer stood still. A mouse that refuses either request is set up once more with the boot format only. Any other failure of these requests rejects the device like any other device error, disabling only its slot.
* Each such interface gets a `Pipe`: its interrupt-IN ring of 128 TRBs, with the second half of the ring's page as the report buffer (`RING_TRBS` in `kernel/src/usb.rs`). One Normal TRB is pending per pipe at all times (`submit`).
* The service task receives HID completions wherever it waits for events: in the idle scan, during a command and during a control transfer (`hid_event`). The event's slot, endpoint and pointer must match the pipe's pending transfer; any other transfer event still takes the controller offline. A success or short-packet completion retires the ticket, copies the received bytes out of DMA memory, hands them on and submits the next transfer. Any other completion code logs `usb: hid failed` and releases what the device held. The next scan then disables the slot, logs `usb: hid reset` and enumerates the port again with a new generation, so a transient error does not leave the device unusable. A port is enumerated again at most 3 times in a row (`HID_RESETS`); a delivered report or a status change of the port resets the count. After the third reset the kernel logs `usb: hid given up port=<n> until it changes`, and the port is left alone until it is unplugged or replaced.
* While a HID pipe is live, the task polls every millisecond instead of every 10 ms. QEMU's HID devices queue only 16 key events and deliver one per transfer, so slower polling lost keys in the fixture.
* Removal marks the device as removing, releases what it held, and only then issues Disable Slot. A completion that arrives in between is retired without being delivered or resubmitted. A controller fault releases every device's held state before the controller goes offline.

Input code never touches the controller. The keyboard and mouse queues below are the only interface between the USB task and the input paths.

## Keyboard

`klib::hid::Keyboard` turns each 8-byte report into the PS/2 scan-code set 1 bytes a PS/2 keyboard would send. Those bytes enter the same path as IRQ 1, so `kbd_build_sc`, the lock keys, the keypad, `<CTRL-ALT>` keys and the key messages behave as with PS/2.

* `kbd::usb_attach`, `usb_report` and `usb_detach` (`kernel/src/kbd.rs`) manage up to four keyboard queues of 16 reports each. The USB task changes them with interrupts off. A boot report is the whole keyboard state, so a full queue replaces its newest report: a later state, releases included, is never lost, though a press and release that both fall between two kept reports can be. Detach is a flag, not a queue entry, so it cannot be lost either.
* The timer interrupt drains the queues: after `tick`, `irq_timer` calls `kbd::usb_drain` with the interrupted task's RIP (`kernel/src/task.rs`). The drain first publishes that RIP through `cpu::set_irq_rip` , because the timer gate bypasses `cpu::interrupt`, where `IRQ_RIP` is otherwise set. It then decodes up to four reports per keyboard and feeds each byte to `kbd::inject`, the part of `KbdPktRead` (`Kernel/SerialDev/Keyboard.HC:388`) after the port read. So USB keys are decoded at interrupt level like PS/2 keys: the `in_irq` `<CTRL-ALT>` keys C, D, N, V and X (`Kernel/KeyDev.HC:211-218`) act on a task that never yields, and `<CTRL-ALT-D>` places its breakpoint where the tick stopped the task. As with IRQ 1, an `in_irq` callback must not enable interrupts or yield. A nested tick skips the drain, and if a callback throws, `KbdMsHndlr` clears the drain's busy flag at task level, so USB keys keep working.
* A PS/2 0xE0 prefix waiting in `KBD.fifo` would prefix a USB byte. The drain leaves its reports queued while such a prefix is younger than an eighth of a second. An older one is flushed, and the interrupt-level decoder's last byte is reset, because the PS/2 path itself only expires a prefix when its next byte arrives (`Keyboard.HC:393-394`).
* When a keyboard detaches, its queued reports are decoded, then `Keyboard::release_all` releases every key and modifier it held, and the queue is freed. A reconnected keyboard starts from an empty state.
* Key repeat is done in software, since HID keyboards do not repeat. `Keyboard::held` names the last key with a scan code pressed while it is held; a new modifier press stops the repeat, and Pause or an unknown usage does not. The drain re-injects its make code after the delay and then once per period, both taken from the last `KbdTypeMatic` byte as a PS/2 keyboard decodes it (`klib::hid::typematic`; 0x2B until `KbdTypeMatic` is called). `type_matic` records the byte even without a PS/2 controller. The boot's `HomeLocalize.HC:5` sends 0, which gives 250 ms and about 33 ms.
* USB input sets `kbd.timestamp` like PS/2 input, so `KbdMsEvtTime` (`Keyboard.HC:486-492`) sees it.

## Mouse

* `ms::hndlr` is split: it reads and decodes a PS/2 packet, and `ms::apply` applies a decoded packet between `set_pre` and `set_post` (`MsHardHndlr`, `Kernel/SerialDev/Mouse.HC:235`).
* The USB task turns each report into `MsPkt` (`klib::usb::mouse`) and queues it with `ms::usb_packet`, which also stamps `ms_hard.timestamp`. `KbdMsHndlr` applies the queue through `ms::usb_drain` at task level, from the window manager or the Adam loop. When the queue of 64 is full, a packet merges into the newest one: the movement adds up, and the buttons become the new packet's. The last button state is therefore always applied.
* When a mouse that held a button detaches or fails, the USB task queues a packet with no buttons, so the button is released.
* Buttons are absolute per packet: the last packet from any mouse, PS/2 or USB, sets them.

## Machines without an i8042

A build with the USB development admission (`usb::admitted_build`: debug and `KERNEL_USB=qemu`) boots when the FADT reports no 8042. Every other build still refuses to boot with `the machine has no PS/2 keyboard controller`, since it would have no input. `kbd::init(false)` still allocates the keyboard records and logs `keyboard: no PS/2 controller; USB input only`. Every controller access then fails at once: the command helpers and `read_pending` return without touching ports 0x60 and 0x64. The mouse install task still runs; its set-up fails, as with a missing PS/2 mouse, and it still counts `ms_hard.install_attempts`, which the window manager needs before it calls `KbdMsHndlr` (`Adam/WinMgr.HC:308-309`).

## Limits

* No debugger input from USB. The debugger polls with interrupts off (`Kernel/SerialDev/Message.HC:159-167`), when neither the USB task nor the timer runs. On a USB-only machine the debugger therefore cannot be left with the keyboard.
* Pause is ignored until `kbd_build_sc` handles the E1 prefix (`klib/src/hid.rs:83-85`).
* Keyboard LEDs are not driven.
* Modifier flags are shared, as for two PS/2 shift keys: a release from one device clears a flag that another still holds.
* HID devices without a boot interface are configured but not consumed.
* A SET_IDLE STALL rejects a keyboard. HID 1.11 requires keyboards to accept the request. A mouse may refuse it and reports only on change by default, so it is not sent one.
* The fixture does not drive a USB and a PS/2 keyboard at once, and it checks mouse deltas in `ms_hard`, not the drawn cursor.
* Reports are collected by the USB service task, so a task that does not yield delays them. A real keyboard then reports its current state when polled again; QEMU's HID devices instead queue 16 events and drop the rest. The fixture therefore paces its QMP events at 80 ms, since the terminal's autocomplete can keep the CPU busy between keys.

## Validation

`py -I tools/scripts/test_usb.py hid` boots QEMU q35 with `i8042=off` under WHPX, with `qemu-xhci`, `usb-kbd` and `usb-mouse` as in the other USB fixtures. No PS/2 device exists, so every QMP `input-send-event` (sent without a `device`) reaches a USB device. The fixture requires, in order:

1. `keyboard: no PS/2 controller`, both HID pipes and the desktop's two prompts.
2. `<CTRL-ALT-T>` opens a terminal, and typed shifted and unshifted text runs `RawPrint(500,"hid=%d\n",6*7);`, giving `hid=42`.
3. `x` held for two seconds repeats: the count must be within 4 of 54 (byte 0) or 17 (byte 0x2B). The run at 0551101 gave 53.
4. `while (TRUE) {}`, then `<CTRL-ALT-C>`, then `after=42`. This passes only if the key acts at interrupt level.
5. Shift held while `usbkbd` is removed; a new `usb-kbd` on the same port then types `'a'`, and the output `low=97` shows that no shift stayed held.
6. A relative move of (20, 10) and a left click: `held dx=20`, then `released`. Then the button is held while `usbmouse` is removed, and `released2` shows the release.
7. No `usb: offline`, no `usb: hid failed`, no panic and no CPU fault.

`py -I tools/scripts/test_usb.py hid-fault` builds with `KERNEL_USB_FAULT=hid-error`, which turns the first keyboard completion into a USB transaction error (code 4). It requires `usb: injected hid-error`, `usb: hid failed port=5 code=4`, `usb: hid reset port=5`, the keyboard's second HID pipe, then `<CTRL-ALT-T>` and `hid=42` typed on the re-enumerated keyboard, and no `usb: offline`.

The other `test_usb.py` selectors and the compatibility gates (`test_usb.py compat`: `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` under WHPX) cover PS/2 input and builds without USB. The PR records the commit each gate ran at.

`<CTRL-ALT-D>` on a USB-only machine is not part of the fixture: it would enter a debugger the USB keyboard cannot leave. Its breakpoint address relies on the `IRQ_RIP` handoff, which the fixture does not observe directly; oracle 4 shows only that keys are decoded at interrupt level.
