# P7 HID integration contract

This document is the proposed contract for connecting the merged host logic of [issue #26](https://github.com/AMisljenovic/templeos-rs/issues/26) (`klib::hid`, see [P7-HID-Host-Logic.md](P7-HID-Host-Logic.md)) to the kernel's existing keyboard and mouse input. It is a draft plan. USB input does not work yet. The xHCI transport of [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) is not implemented. Its integration design (PR #97), PCI Command operations (PR #100) and DMA proposal (PR #96) are unreviewed and unmerged; this contract states what HID needs from #25 and does not consume those interfaces.

The document separates four kinds of statement:

* **Current**: what the code on `main` at `14d1ea5` does, cited by file and line. Original HolyC paths are inside `extracted/TempleOS/`.
* **Proposal**: what the HID adapter and the shared files should do. Nothing proposed here is implemented.
* **Required from #25**: service, identity and completion properties the transport must provide. They are requirements, not an accepted transport contract.
* **Validation**: future fixtures and oracles. None was run; no VM was booted for this document.

## 1. Current input paths

### Keyboard

* The IRQ 1 handler `irq_kbd` (`kernel/src/kbd.rs:117`, original `IRQKbd`, `Kernel/SerialDev/Keyboard.HC:411`) calls `pkt_read` (`kernel/src/kbd.rs:126`, original `KbdPktRead`, `Keyboard.HC:388`). `pkt_read` reads port 0x60, runs `kbd_build_sc` on the interrupt-level state `IRQ_LAST` (`kernel/src/kbd.rs:29`), then runs the `<CTRL-ALT>` dispatch with `in_irq = true` (`ctrl_alt_key`, `kernel/src/kbd.rs:152`). It holds an 0xE0 prefix in `KBD.fifo` until its second byte arrives, then moves complete sequences to `KBD.fifo2`. A prefix older than an eighth of a second is flushed (`kernel/src/kbd.rs:131-134`).
* At task level, `ms_hndlr` (`kernel/src/kbd.rs:279`, original `KbdMsHndlr`, `Kernel/SerialDev/Mouse.HC:313`) drains `KBD.fifo2` through `hndlr` (`kernel/src/kbd.rs:193`, original `KbdHndlr`, `Keyboard.HC:441`). `hndlr` decodes each byte again with `build` (`kernel/src/kbd.rs:173`), which runs the `<CTRL-ALT>` dispatch with `in_irq = false` and sets the LEDs when a lock key changed (original `Keyboard.HC:383-384`). New keys go to `KBD.scan_code_fifo` and the down bitmaps.
* `msgs_que` (`kernel/src/kbd.rs:317`, original `KbdMsgsQue`, `Keyboard.HC:467`) turns scan codes into `MSG_KEY_DOWN` and `MSG_KEY_UP` messages for `SYS_FOCUS_TASK`. Before the window manager runs, the Adam loop calls `kbd::poll` (`kernel/src/main.rs:456-459`); afterwards the window manager calls `KbdMsgsQue` (`Adam/WinMgr.HC:241`) and `KbdMsHndlr(FALSE,TRUE)` (`Adam/WinMgr.HC:308-309`), the latter only when `ms_hard.install_attempts` is nonzero.
* In the debugger, `get_key` polls with interrupts off: `ms_hndlr(true, false)` and `msgs_que` (`kernel/src/kbd.rs:472-477`, original `Kernel/SerialDev/Message.HC:159-166`). No interrupt delivers keys there.
* `<CTRL-ALT>` letters registered with `in_irq` run only from the interrupt-level decode. The original registers C, D, N, V and X that way (`Kernel/KeyDev.HC:211-218`); `kernel/src/api/desk.rs:84` mirrors it and `ctrl_alt_cb` (`kernel/src/api/desk.rs:108`) filters on the flag. C, N and X set `sys_ctrl_alt_flags`. The scheduler acts on those flags in `restore_rsi_task` (`kernel/src/task.rs:162-164`), which the timer interrupt reaches (`kernel/src/task.rs:219-244`). That is why `<CTRL-ALT-C>` breaks a task that never yields. D places a breakpoint at `cpu::irq_rip()` (`kernel/src/api/desk.rs:136-147`), the address the current interrupt stopped at (`kernel/src/cpu.rs:147-148`, original `keydev.ctrl_alt_ret_addr`, `Keyboard.HC:420`, `KeyDev.HC:138-146`).
* `leds_set` (`kernel/src/kbd.rs:76`, original `KbdLEDsSet`, `Keyboard.HC:52`) sends PS/2 command 0xED with bit 0 Scroll, bit 1 Num, bit 2 Caps.
* `type_matic` (`kernel/src/kbd.rs:530`, original `KbdTypeMatic`, `Keyboard.HC:86`) sends PS/2 command 0xF3 with the HolyC caller's byte. `StartOS.HC:44` includes `~/MakeHome`, and the shipped `HomeLocalize.HC:5` calls `KbdTypeMatic(0)`. Whether the RAM image's home directory runs it on this port is unchecked. Key repeat is the keyboard's own: the kernel has no software repeat.
* `kbd_build_sc` (`klib/src/kbd.rs`, original `KbdBuildSC`, `Keyboard.HC:301`) handles only the 0xE0 prefix. Left and right shift, ctrl and alt share one flag each in the scan code.

### Mouse

* IRQ 12 calls `ms::pkt_read` (`kernel/src/ms.rs:68`, original `MsHardPktRead`, `Mouse.HC:78`), which collects raw PS/2 bytes into `ms_hard.fifo2` and records `ms_hard.timestamp`.
* At task level, `ms::hndlr` (`kernel/src/ms.rs:163`, original `MsHardHndlr`, `Mouse.HC:235`) does three things in one function: it removes `pkt_size` bytes from the FIFO (raw transport), decodes buttons and dx, dy, dz (PS/2 format), and applies them between `set_pre` and `set_post` (`kernel/src/ms.rs:109,119`, original `Mouse.HC:196,203`). `set_post` sets `ms_hard.evt` and the speed, which the window manager consumes through `WinMsUpdate` (`Adam/WinMgr.HC:263`).
* `ms_hard.bttns` is absolute: every packet replaces all five buttons.
* `KbdMsEvtTime` (original `Keyboard.HC:486`) compares `ms_hard.timestamp` with `kbd.new_key_timestamp`; both must advance for USB input as for PS/2.

### Machines without an i8042

* `bring_up` returns an error when the FADT says there is no 8042 (`kernel/src/main.rs:211-213`). Whether QEMU's `-machine q35,i8042=off` clears that FADT flag is unchecked.
* If the flag stays set but no controller answers, absent ISA ports read 0xFF on real hardware (QEMU's value is unchecked). `read_pending` (`kernel/src/kbd.rs:254`) then sees bit 0 (data ready) and bit 5 (auxiliary) set forever. Once the mouse is marked installed and its IRQ never fired, `ms_hndlr` passes `ms_too = true` (`kernel/src/kbd.rs:297`) and the loop never ends, with interrupts off. `ms::install` marks the mouse installed even when its set-up fails (`kernel/src/ms.rs:367`; the original also tolerates failure). A USB-only machine therefore needs an explicit i8042-absent path, not only the removal of the boot error.

## 2. Proposal: where USB input enters

### Keyboard bytes

The adapter injects the set 1 bytes from `Keyboard::report` (`klib/src/hid.rs:158`) through the same path as IRQ 1, not directly into `KBD.fifo2`. Writing `fifo2` directly would skip the interrupt-level decode, so `in_irq` `<CTRL-ALT>` handlers would never run and C, D, N, V and X would differ from PS/2.

* Split `pkt_read` into the port read and a byte function, for example `kbd::inject(raw: u8)`, called with interrupts off. `irq_kbd` calls it with `data()`; the USB adapter calls it for each emitted byte. Nothing else in the byte path changes.
* One report's bytes are injected inside one interrupts-off section, so a PS/2 byte cannot split a USB E0 pair.
* If `KBD.fifo` holds a PS/2 prefix (count nonzero), the adapter defers the whole report to its next service call. Otherwise the pending 0xE0 would prefix the USB byte in both `IRQ_LAST` and the task-level decoder. The prefix clears within one eighth of a second; the adapter drops a report it has deferred for longer than that and counts the drop.
* The adapter never sets `KBD.irqs_working`, which means "IRQ 1 works" to the PS/2 polling path.
* Order on each completion: record the completion, resubmit the interrupt-IN transfer, then inject. Injection can call HolyC `<CTRL-ALT>` callbacks (`kernel/src/api/desk.rs:131-133`) that may throw. A throw then cannot leave the endpoint idle, and no owned Rust value is held across the call (CLAUDE.md, "The HolyC boundary").
* The adapter keeps one `hid::Keyboard` per (device generation, interface). Multiple USB keyboards interleave at report boundaries.

**Context requirement.** The `in_irq` handlers match PS/2 only if injection runs in interrupt context: an xHCI interrupt or the timer interrupt, on CPU0, with vector 0x20 or above, so `IRQ_RIP` is set (`kernel/src/cpu.rs:147-148`). If #25 chooses a task-level polled service, these keys cannot interrupt a task that never yields; `<CTRL-ALT-C>` on such a task then hangs, and `<CTRL-ALT-D>` places its breakpoint at a stale address. That would be a documented regression against PS/2, not parity. This is the main open service decision; see section 4.

**Debugger.** In debug mode interrupts are off and `get_key` polls (`kernel/src/kbd.rs:472-477`). USB keys reach the debugger only if `ms_hndlr(true, …)` also calls a bounded USB poll (at most 256 events, the #25 backlog bound in `docs/P7-USB-Host-Logic.md`). That poll must refuse to run when it re-enters an xHCI service that the debugger interrupted, so a fault inside the service leaves only PS/2 input in the debugger instead of corrupting the rings. The refusal is logged once per debugger entry.

### Mouse packets

* Split `ms::hndlr` into PS/2 decoding and an apply function, for example `ms::apply(bttns: [i8; 5], dx: i64, dy: i64, dz: i64)`, which does `set_pre`, stores the buttons, adds to `prescale` and calls `set_post`. `hndlr` keeps its FIFO read and PS/2 decoding and then calls `apply`. `klib::hid::MsPkt` (`klib/src/hid.rs:199`) already carries those four values in the same sign convention (`klib/src/hid.rs:208`).
* The xHCI service does not call `apply` itself. `apply` runs at task level today with interrupts on; calling it from an interrupt would race with `hndlr`. The service sets `ms_hard.timestamp` from the TSC (as `ms::pkt_read` does) and pushes `MsPkt` values into a bounded queue owned by `ms.rs` (proposal: 64 entries). `ms_hndlr` drains that queue after the PS/2 FIFO and calls `apply` for each.
* When the queue is full, a packet whose buttons equal the newest queued packet is merged into it by adding the deltas, which loses no transition. Any other packet is dropped and counted in a logged overflow counter.
* Without an i8042, `ms::install` must still increment `ms_hard.install_attempts`. Otherwise the window manager never calls `KbdMsHndlr` (`Adam/WinMgr.HC:308-309`), and USB mouse packets are never applied.

### Held state, competing devices and reconnect

* Modifier flags live in the shared scan code, as they do for two PS/2 shift keys. A release from any device clears the flag while another device, or the other shift key, still holds it. This is the existing dual-shift limitation and is accepted, not repaired here.
* Mouse buttons are absolute per packet, so the last packet from any mouse wins. An idle PS/2 mouse sends no packets and does not disturb a USB drag. A PS/2 packet during a USB drag releases the USB-held button. This is accepted for the first integration and recorded as a limitation; per-source button merging is not proposed.
* On a terminal `Disconnected`, `ControllerFault`, `Cancelled` or `Timeout` (section 4), in this order:
  1. stop the device's key repeat;
  2. inject `Keyboard::release_all` (`klib/src/hid.rs:190`) through the normal interrupts-off path;
  3. if the device's last mouse packet held any button, queue an `MsPkt` with no buttons and no movement;
  4. drop the per-device state.
* A new generation starts with `Keyboard::default()` and repeat stopped. Its first report is diffed against an empty state, so keys held across the replug are pressed again; they are not inherited.
* Phantom-state reports keep held keys, as `Keyboard::report` already does.

### Key repeat

USB keyboards do not repeat. SET_IDLE(0) is requested so that unchanged reports are not resent, and the decoder ignores unchanged reports anyway.

* The repeat target is the most recently pressed key that is still held. Any new make, including a modifier, replaces the target, as on a PS/2 keyboard. A modifier target emits nothing, so in effect it cancels the repeat. Releasing the target cancels it; releasing another key does not.
* While a target is held, the adapter re-emits its make bytes (the same bytes `key` emits, `klib/src/hid.rs:123`). It injects them through `kbd::inject`, so `kbd_build_sc` treats them as repeated key-downs with `SCF_NEW_KEY`, as for PS/2. Phantom-state reports leave the target unchanged; detach cancels it.
* Delay and period come from the last `type_matic` byte, decoded as a PS/2 keyboard does: delay = (((byte >> 5) & 3) + 1) × 250 ms; period = (8 + (byte & 7)) × 2^((byte >> 3) & 3) / 240 s. Before any call, the PS/2 default byte 0x2B applies: 500 ms delay, about 91.7 ms period. After `KbdTypeMatic(0)` it is 250 ms and about 33.3 ms.
* `type_matic` records the byte for USB even when the PS/2 controller is absent or rejects it.
* Repeat runs in the same service context as injection and is driven by jiffies. `JIFFY_FREQ` is 1000 Hz, so the period error is at most one jiffy plus the service interval.
* `klib::hid::Keyboard` does not yet expose the target usage; a small `repeat` method in `klib/src/hid.rs` is the #26 owner's later change.

### LEDs

* When `build` reports a lock change (`kernel/src/kbd.rs:186-188`), the kernel also records the desired USB LED byte from `KBD.scan_code`. HID output bit 0 is Num Lock, bit 1 Caps Lock and bit 2 Scroll Lock, an order that differs from PS/2.
* For each ready keyboard, the adapter sends SET_REPORT(Output, ID 0): `21 09 00 02 <interface> 00 01 00` plus one data byte, over EP0 when EP0 is idle. It sends only the latest desired value: a newer change replaces an unsent one.
* Timeout is 500 ms, within the 1 to 1000 ms EP0 range (`klib/src/usb/endpoint.rs:110`).
* A STALL or error is logged and not retried until the next change. LEDs are cosmetic; a failure never takes the keyboard offline.
* After attach, the current LED state is sent once, after SET_IDLE.
* `klib::hid` has no SET_REPORT builder yet. The merged `klib::usb::transfer::Setup` (`klib/src/usb/transfer.rs:141`) can carry these fields; adding the builder is the #26 owner's later change.

### Attach sequence

After #25 reports a configured device with a validated configuration:

1. `boot_interfaces` (`klib/src/hid.rs:30`) selects the interfaces.
2. For each interface, SET_PROTOCOL(boot) (`klib/src/hid.rs:66`). A STALL or error marks the interface unusable; it is logged and skipped.
3. SET_IDLE(0) (`klib/src/hid.rs:71`). A STALL is tolerated, since mice may not support it.
4. Keyboards only: the LED report.
5. Submit one interrupt-IN transfer of the endpoint's `packet_size` (at most 1024, `klib/src/usb/endpoint.rs:110`).

GET_REPORT (`klib/src/hid.rs:76`) is not on this path; it remains a diagnostic helper. The `[u8; 8]` setup arrays map field for field onto `transfer::Setup`.

### Pause

Pause stays ignored (`klib/src/hid.rs:83-85`) until `kbd_build_sc` decodes the E1 prefix. Adding E1 decoding changes the shared `klib/src/kbd.rs` and its reference test (`tools/scripts/probes/KbdRef.HC`). It is outside this contract.

## 3. Shared edits to reserve for the integration

None of these are made now. Each needs its file's owner and the kernel gates.

| File | Edit |
|---|---|
| `kernel/src/kbd.rs` | Split `pkt_read` into the port read and `inject(raw)`; add a "PS/2 prefix pending" query; let `type_matic` record its byte; let `build` record the desired USB LED byte; have `ms_hndlr` drain the USB mouse queue and, when `poll_kbd` is set, call the bounded USB poll; gate every port access (`init`'s controller set-up, `read_pending`, `cmd_*`, `leds_set`, `type_matic`) on an i8042-present flag while still allocating the FIFOs. |
| `kernel/src/ms.rs` | Split `hndlr` into PS/2 decode and `apply`; add the bounded `MsPkt` queue and its overflow counter; with no i8042, skip `rst` but still increment `install_attempts`. |
| `kernel/src/main.rs` | Replace the error at lines 211-213 with the i8042-absent path. Boot without any keyboard continues; the desktop is then usable only with USB input. |
| `kernel/src/task.rs` or the #25 service owner | Run the xHCI service, HID injection and repeat in interrupt context on CPU0 (section 4). |
| `kernel/exports.txt` | No change: `KbdTypeMatic`, `KbdMsHndlr` and `KbdMsgsQue` are already exported, and no new HolyC-visible name is needed. |
| `klib/src/hid.rs` (#26 owner) | `Keyboard::repeat`, the LED SET_REPORT builder, and optionally builders that return `transfer::Setup`. |

No structure visible to HolyC changes; the new state lives in Rust statics.

## 4. Required from #25

These are requirements for HID; whether #25 accepts them is open.

1. **Service context and ownership.** One owner (CPU0) mutates the controller. The HID adapter is called by that service, never by ring-processing callbacks, with interrupts off and in interrupt context (xHCI vector or timer tick, vector 0x20 or above). Per call it handles at most the 256-event backlog bound, and it is bounded in time: no wait on hardware inside the HID step. If #25 can only offer task-level polling, it must say so; HID then documents the `<CTRL-ALT>` regression above as a failing oracle instead of claiming parity.
2. **Debugger poll.** A bounded entry point callable with interrupts off from `ms_hndlr`. It returns at once when the service is already active on the stack.
3. **Identity.** Each completion carries the `TransferId` (`klib/src/usb/endpoint.rs:11`), whose endpoint identity includes controller, slot and endpoint, and whose generation changes on every reconnect. HID drops a completion whose id is not its outstanding transfer. Attach reports the generation, speed and the validated configuration bytes. Detach for a generation is delivered before any attach that reuses its port or slot.
4. **Completion data.** For `Success(n)` and `ShortPacket(n)`, a copy of exactly the first n received bytes (n at most the submitted length). HID never sees DMA memory. A keyboard report shorter than 8 bytes or a mouse report shorter than 3 is dropped and counted, and the transfer is resubmitted.
5. **Terminal results** (`klib/src/usb/endpoint.rs:18`), and what HID does with each:
   * `Success` and `ShortPacket`: decode, resubmit, inject.
   * `Stall` and `TransferError`: wait for #25's recovery of the same generation, keep the held state, and resubmit after recovery. If recovery ends `Offline`, treat it as `ControllerFault`.
   * `Timeout`: never valid for interrupt-IN, which has no deadline. Treat it as a protocol fault: release all held state and stop using the device.
   * `Cancelled`: only HID cancels, when it stops using the device. Release all.
   * `Disconnected` and `ControllerFault`: release all, in the order of section 2.
6. **EP0 sharing.** One outstanding control transfer per device. The HID requests and the LED reports are queued behind #25's own EP0 traffic and never preempt it.

## 5. Validation plan

**Status.** Nothing below has run. VM use is leased (issue #14), and #28 owns exclusive VM validation. The commands are statically checked against `tools/scripts/run_kernel.py` and the QEMU 11.1.0 help output.

**Capabilities.** On 2026-12-08, `qemu-system-x86_64 -machine q35,help` listed `i8042=<bool>` and `usb=<bool>`. `-device usb-kbd,help` listed `attached`, `display`, `msos-desc`, `pcap`, `port`, `serial` and `usb_version`; `usb-mouse` lists the same without `display`.

**Runner limits.** `run_kernel.py` appends `TOS_QEMU_ARGS` (`tools/scripts/run_kernel.py:323,329`), uses HMP on standard input, and can only type keys with `sendkey <name>` (`tools/scripts/run_kernel.py:353`) after two `prompt` lines. `test_kernel.py` overwrites `TOS_QEMU_ARGS` for each set-up (`tools/scripts/test_kernel.py:81`). Mouse commands, key hold times, `device_del`/`device_add` and per-device event targeting need a harness that writes arbitrary monitor or QMP lines; that belongs to the VM/harness owner (#28, #32).

### Fixtures

These are the exact environment and commands. Each runs in its own `target/runs/<id>/`.

```sh
# F1 USB-only: no i8042; xHCI with a keyboard and a mouse; HMP sendkey can only reach usb-kbd.
TOS_QEMU_ARGS="-accel whpx -machine q35,i8042=off -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off" py -I tools/scripts/run_kernel.py 150
# F2 Both: PS/2 present, the same USB devices attached.
TOS_QEMU_ARGS="-accel whpx -machine q35 -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off" py -I tools/scripts/run_kernel.py 150
# F3 PS/2 fallback: an empty xHCI controller, no USB devices.
TOS_QEMU_ARGS="-accel whpx -machine q35 -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off" py -I tools/scripts/run_kernel.py 150
# F4 Compatibility: no USB at all; the existing gates, unchanged.
py -I tools/scripts/test_kernel.py
```

The `msi=off,msix=off` choice follows the readiness fixture (`docs/P7-USB-Readiness.md`) and must match whatever interrupt mode #25 implements. Which keyboard receives HMP `sendkey` in F2 is unchecked; F2 oracles that must name a device use QMP `input-send-event` with `"device":"usbkbd"`, which needs the harness extension.

### Oracles

Run them in this order; each needs the one before it.

1. **Baseline on clean `main`.** F1 must fail today, as the negative control. Record whether it stops at `the machine has no PS/2 keyboard controller` (`kernel/src/main.rs:212`) or times out with the keys untyped. F3 and F4 must pass today. If F3 or F4 fails on clean `main`, stop: the fixture or the machine is at fault, not HID.
2. **Desktop.** On F1, the default keys `\x14\x01Reboot;\n` (`tools/scripts/run_kernel.py:53`) open a terminal with `<CTRL-ALT-T>` and reboot. Pass: `run.json` has `keys_typed: true` and `timed_out: false`, and QEMU exited through `-no-reboot`.
3. **Modifiers and text.** On F1, `test_kernel.py`'s `DBG_KEYS` (`tools/scripts/test_kernel.py:47-49`) via `run_kernel.run(150, keys=DBG_KEYS)` with F1's `TOS_QEMU_ARGS`. This needs a harness entry point, since importing `test_kernel.py` runs every gate. Pass: the `DBG` steps appear in order (`tools/scripts/test_kernel.py:50-52`). That covers shifted characters, `<CTRL-ALT-T>`, and typing into the debugger through the debugger poll.
4. **`<CTRL-ALT>` in interrupt context.** On F1, keys `\x14\x01while (TRUE) {}\n\x01\x03\x01Reboot;\n`. Pass: the run ends by reboot, not by timeout, because `<CTRL-ALT-C>` broke a task that never yields. This oracle fails by design if the service is task-level (section 4). Run it on F3 too: the PS/2 result is the reference, and a PS/2 failure stops the comparison.
5. **Typematic.** On F1, with the harness's raw monitor line `sendkey a 1000` (a hold time in milliseconds), in a terminal whose output the harness reads; the log must show which `type_matic` byte is in effect. Expected characters: 1 + floor((1000 − delay) / period), ±1. That is 23 with byte 0 and 6 with 0x2B. Run under WHPX only: TCG loses ticks (`tools/scripts/test_kernel.py:93-96`). The PS/2 reference is the original keyboard's own repeat, which QEMU's PS/2 model does not emulate with `-display none`, so there is no PS/2 baseline count.
6. **Mouse buttons.** On F1, a `TOS_TEST_HC` probe prints `ms_hard.bttns` and `prescale` after each `ms_hard.evt`, while the harness sends `mouse_move 10 5` and `mouse_button 1`, then `mouse_button 0`. Pass: one press and one release, and dx/dy equal to the deltas QEMU reports for the device, with the same signs as PS/2.
7. **Reconnect and held modifiers.** On F1, through QMP: press shift down on `usbkbd` (`input-send-event` with `down: true`), `device_del usbkbd`, wait for `DEVICE_DELETED`, `device_add usb-kbd,id=usbkbd2,bus=xhci.0,port=1`, then type `a`. Pass: lowercase `a`, and no shift flag left in `KBD.scan_code`. Repeat with the left mouse button held through `device_del usbmouse`: pass is exactly one release. Repeat the cycle 100 times with bounded allocation counters, per the readiness matrix.
8. **PS/2 fallback.** On F2 or F3, PS/2-only input reaches the desktop as in oracle 2, and in F2 after `device_del usbkbd`. On F4, all current gates pass unchanged.

**Stop conditions.**

* Every run has the runner's finite timeout (150 s), and no QEMU outlives its run.
* A failure is rerun once on clean `main` and under WHPX before it is blamed on HID. Two failures of the same oracle stop the series for review.
* Timeouts and bounds are never loosened to pass.
* The first oracle that fails stops the oracles after it, because they depend on it.
* A pass of oracles 2 to 8 with the reviewed #25 transport is the evidence for #26's acceptance criteria. This document claims none of them.

## 6. Checkpoint

Implementation of this contract waits for a reviewed and merged #25 transport (service context, identity, completion delivery and EP0 queueing as in section 4) and for the VM lease. Until then the HID owner may land only the two `klib::hid` helpers of section 3, with host tests.
