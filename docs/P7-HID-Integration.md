# P7 HID integration contract

This document is the proposed contract for connecting the merged host logic of [issue #26](https://github.com/AMisljenovic/templeos-rs/issues/26) (`klib::hid`, see [P7-HID-Host-Logic.md](P7-HID-Host-Logic.md)) to the kernel's existing keyboard and mouse input. It is a draft plan. USB input does not work yet. The xHCI transport of [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) is not implemented. Its controller integration design ([P7-USB-Integration.md](P7-USB-Integration.md), PR #97) and the shared DMA contract ([P7-DMA-Integration.md](P7-DMA-Integration.md), PR #96) are merged as designs; PR #100 (PCI Command operations) is not merged and is not consumed here. Section 4 reconciles HID with the merged USB design.

The document separates four kinds of statement:

* **Current**: what the code on `main` at `d866c66` does, cited by file and line. Original HolyC paths are inside `extracted/TempleOS/`.
* **Proposal**: what the HID adapter and the shared files should do. Nothing proposed here is implemented.
* **Required from #25 and shared owners**: properties HID needs beyond the merged USB design. They are requirements, not accepted contracts.
* **Validation**: future fixtures and oracles. None was run; no VM was booted for this document.

## 1. Current input paths

### Keyboard

* The IRQ 1 handler `irq_kbd` (`kernel/src/kbd.rs:117`, original `IRQKbd`, `Kernel/SerialDev/Keyboard.HC:411`) calls `pkt_read` (`kernel/src/kbd.rs:126`, original `KbdPktRead`, `Keyboard.HC:388`). `pkt_read` reads port 0x60, runs `kbd_build_sc` on the interrupt-level state `IRQ_LAST` (`kernel/src/kbd.rs:29`), then runs the `<CTRL-ALT>` dispatch with `in_irq = true` (`ctrl_alt_key`, `kernel/src/kbd.rs:152`). It holds an 0xE0 prefix in `KBD.fifo` until its second byte arrives, then moves complete sequences to `KBD.fifo2`.
* The prefix timeout is checked only when the next PS/2 byte arrives: `pkt_read` flushes `KBD.fifo` if `kbd.timestamp` is more than an eighth of a second old (`kernel/src/kbd.rs:131-134`, original `Keyboard.HC:393-394`). A lone 0xE0 followed by silence therefore stays pending indefinitely. The flush also leaves `IRQ_LAST.0` (the last raw byte) at 0xE0, as the original leaves its static `last_raw_byte` (`Keyboard.HC:390`), so the next byte is decoded as E0-prefixed at interrupt level.
* At task level, `ms_hndlr` (`kernel/src/kbd.rs:279`, original `KbdMsHndlr`, `Kernel/SerialDev/Mouse.HC:313`) drains `KBD.fifo2` through `hndlr` (`kernel/src/kbd.rs:193`, original `KbdHndlr`, `Keyboard.HC:441`). `hndlr` decodes each byte again with `build` (`kernel/src/kbd.rs:173`), which runs the `<CTRL-ALT>` dispatch with `in_irq = false` and sets the LEDs when a lock key changed (original `Keyboard.HC:383-384`). New keys go to `KBD.scan_code_fifo` and the down bitmaps, and `kbd.new_key_timestamp` is set from `kbd.timestamp`.
* `msgs_que` (`kernel/src/kbd.rs:317`, original `KbdMsgsQue`, `Keyboard.HC:467`) turns scan codes into `MSG_KEY_DOWN` and `MSG_KEY_UP` messages for `SYS_FOCUS_TASK`. Before the window manager runs, the Adam loop calls `kbd::poll` (`kernel/src/main.rs:462-465`). Afterwards the window manager calls `KbdMsgsQue` (`Adam/WinMgr.HC:241`) and `KbdMsHndlr(FALSE,TRUE)` (`Adam/WinMgr.HC:308-309`); the latter runs only when `ms_hard.install_attempts` is nonzero.
* In the debugger, `get_key` polls with interrupts off: `ms_hndlr(true, false)` and `msgs_que` (`kernel/src/kbd.rs:472-477`, original `Kernel/SerialDev/Message.HC:159-166`). No interrupt delivers keys there.
* `<CTRL-ALT>` letters registered with `in_irq` run only from the interrupt-level decode. The original registers C, D, N, V and X that way (`Kernel/KeyDev.HC:211-218`); `kernel/src/api/desk.rs:84` mirrors it, and `ctrl_alt_cb` (`kernel/src/api/desk.rs:108`) filters on the flag. C, N and X set `sys_ctrl_alt_flags`. The scheduler acts on those flags in `restore_rsi_task` (`kernel/src/task.rs:162-164`), which the timer interrupt reaches (`kernel/src/task.rs:219-244`). That is why `<CTRL-ALT-C>` breaks a task that never yields.
* D places a breakpoint at `cpu::irq_rip()` (`kernel/src/api/desk.rs:136-147`). `IRQ_RIP` is written only by the common interrupt path `cpu::interrupt` for vectors 0x20 and above (`kernel/src/cpu.rs:150-151`). The timer gate is installed directly on `irq_timer` (`kernel/src/task.rs:815-819`), whose assembly saves the interrupted RIP into the task (`kernel/src/task.rs:222-223`) and never passes through `cpu::interrupt`. So during a timer tick `IRQ_RIP` holds the RIP of the last keyboard, mouse or other common-path interrupt, not the tick's. The original equivalent is `keydev.ctrl_alt_ret_addr`, set in `IRQKbd` (`Keyboard.HC:420`) and used by `CtrlAltD` (`Kernel/KeyDev.HC:138-146`).
* `leds_set` (`kernel/src/kbd.rs:76`, original `KbdLEDsSet`, `Keyboard.HC:52`) sends PS/2 command 0xED with bit 0 Scroll, bit 1 Num, bit 2 Caps.
* `type_matic` (`kernel/src/kbd.rs:530`, original `KbdTypeMatic`, `Keyboard.HC:86`) sends PS/2 command 0xF3 with the HolyC caller's byte. `StartOS.HC:44` includes `~/MakeHome`, and the shipped `HomeLocalize.HC:5` calls `KbdTypeMatic(0)`. Whether the RAM image's home directory runs it on this port is unchecked. Key repeat is the keyboard's own: the kernel has no software repeat.
* `kbd_build_sc` (`klib/src/kbd.rs`, original `KbdBuildSC`, `Keyboard.HC:301`) handles only the 0xE0 prefix. Left and right shift, ctrl and alt share one flag each in the scan code.

### Mouse

* IRQ 12 calls `ms::pkt_read` (`kernel/src/ms.rs:68`, original `MsHardPktRead`, `Mouse.HC:78`), which collects raw PS/2 bytes into `ms_hard.fifo2` and records `ms_hard.timestamp`.
* At task level, `ms::hndlr` (`kernel/src/ms.rs:163`, original `MsHardHndlr`, `Mouse.HC:235`) does three things in one function. It removes `pkt_size` bytes from the FIFO (raw transport), decodes buttons and dx, dy, dz (PS/2 format), and applies them between `set_pre` and `set_post` (`kernel/src/ms.rs:109,119`, original `Mouse.HC:196,203`). `set_post` sets `ms_hard.evt` and the speed, which the window manager consumes through `WinMsUpdate` (`Adam/WinMgr.HC:263`).
* `ms_hard.bttns` is absolute: every packet replaces all five buttons.
* `KbdMsEvtTime` (`kernel/src/api/desk.rs:991`, original `Keyboard.HC:486-492`) compares `ms_hard.timestamp` with `kbd.timestamp`. It returns `ms_hard.timestamp` when that is later, and otherwise `kbd.new_key_timestamp`. USB input must therefore advance `ms_hard.timestamp`, `kbd.timestamp` and, through `hndlr`, `kbd.new_key_timestamp`, as PS/2 input does.

### Machines without an i8042

* `bring_up` returns an error when the FADT says there is no 8042 (`kernel/src/main.rs:217-219`). Whether QEMU's `-machine q35,i8042=off` clears that FADT flag is unchecked.
* If the flag stays set but no controller answers, absent ISA ports read 0xFF on real hardware; QEMU's value is unchecked. `read_pending` (`kernel/src/kbd.rs:254`) then sees bit 0 (data ready) and bit 5 (auxiliary) set forever. Once the mouse is marked installed and its IRQ never fired, `ms_hndlr` passes `ms_too = true` (`kernel/src/kbd.rs:297`) and the loop never ends, with interrupts off. `ms::install` marks the mouse installed even when its set-up fails (`kernel/src/ms.rs:367`; the original also tolerates failure). A USB-only machine therefore needs an explicit i8042-absent path, not only the removal of the boot error.

## 2. Proposal: where USB input enters

The merged USB design runs the controller poll-only (`docs/P7-USB-Integration.md:32`) from one scheduled CPU0 service call outside interrupt-disabled or throw-capable HolyC frames (`docs/P7-USB-Integration.md:71,183`). HID therefore splits into two halves:

* The **service half** runs inside that task-level USB service. It copies completed reports into bounded per-device queues and resubmits interrupt-IN transfers. It decodes nothing, calls no HolyC code and holds no owned value across a call that can throw.
* The **drain half** runs in interrupt context on CPU0, from a hook in the timer tick (section 3). It decodes queued keyboard reports with `klib::hid::Keyboard`, injects the bytes into the IRQ 1 path, runs key repeat and manages the PS/2 prefix expiry.

Mouse packets need no interrupt context and are drained at task level by `ms_hndlr`.

### Keyboard queue (service half)

* Each keyboard (generation, interface) has a queue of at most 16 reports of 8 bytes, single producer (service) and single consumer (drain), accessed with interrupts off for the few instructions of an insert or remove.
* A boot keyboard report is an absolute state: modifiers plus the keys now down. When the queue is full, the incoming report replaces the newest queued report. Diffing the next report against `Keyboard`'s state still yields every release, so overflow never leaves a key held. It can lose a press and release that both happened between two kept reports. Each replacement is counted.
* A report shorter than 8 bytes is dropped and counted, and the transfer is resubmitted (`Keyboard::report` rejects it anyway, `klib/src/hid.rs:158`).
* Detach (section 2, "Reconnect") is a per-device flag, not a queue entry, so it cannot be dropped by overflow.

### Keyboard injection (drain half)

The drain injects the set 1 bytes from `Keyboard::report` through the same path as IRQ 1, not directly into `KBD.fifo2`. Writing `fifo2` directly would skip the interrupt-level decode, so `in_irq` `<CTRL-ALT>` handlers would never run and C, D, N, V and X would differ from PS/2.

* Split `pkt_read` into the port read and a byte function, for example `kbd::inject(raw: u8)`, called with interrupts off. `irq_kbd` calls it with `data()`; the drain calls it for each emitted byte. `inject` sets `kbd.timestamp` as `pkt_read` does today.
* One report's bytes are injected in one interrupts-off section, so a PS/2 byte cannot split a USB E0 pair. Afterwards `KBD.fifo` is empty again.
* **Prefix expiry.** Before decoding a report, the drain checks `KBD.fifo`. If it holds a PS/2 byte older than an eighth of a second (the same bound as `kernel/src/kbd.rs:131-134`), the drain flushes it and resets `IRQ_LAST.0` to 0, so the stale 0xE0 neither stays pending nor prefixes the USB byte. Each expiry is counted. If the PS/2 byte is younger, the report stays queued until the next tick. The deferral is therefore bounded by one eighth of a second plus one tick, independent of further PS/2 input, and the queue's overflow rule above bounds its memory.
* The drain never sets `KBD.irqs_working`, which means "IRQ 1 works" to the PS/2 polling path.
* The drain handles at most 4 reports per keyboard per tick, to bound the time spent with interrupts off.
* `<CTRL-ALT>` callbacks run from the drain as they run from `irq_kbd` today: in interrupt context, and possibly as HolyC calls (`kernel/src/api/desk.rs:131-133`). A throw from such a callback unwinds the tick as it would unwind IRQ 1; the drain therefore keeps its state in statics and holds no owned Rust value across `inject` (CLAUDE.md, "The HolyC boundary"). The report is removed from its queue before it is decoded, so a throw cannot replay it.

**`IRQ_RIP` handoff.** Before the drain injects anything, the timer hook must publish the RIP that the tick interrupted. `irq_timer` already loads it from the interrupt frame and stores it in the interrupted task (`kernel/src/task.rs:222-223`); the hook passes that value to a new `cpu::set_irq_rip`. `<CTRL-ALT-D>` then places its breakpoint where the tick stopped the task, as it does for IRQ 1. Until that handoff exists, the drain must not run from the timer: the task-level fallback below applies instead.

**Task-level fallback.** If the timer hook is refused, the drain runs at the end of the USB service. Ordinary keys, modifiers, repeat and the `in_irq = false` callbacks behave as with PS/2. The `in_irq` letters still dispatch, but in task context: `<CTRL-ALT-C>`, N and X cannot preempt a task that never yields, and `<CTRL-ALT-D>` places its breakpoint at a stale `IRQ_RIP`. Oracles 4 and 5 then fail by design, and the regression is reported, not claimed as parity.

**Debugger.** In debug mode interrupts are off and `get_key` polls (`kernel/src/kbd.rs:472-477`). The merged USB service runs only outside interrupt-disabled frames, and timer ticks do not arrive in the debugger. So USB keys do not reach the debugger, and a USB-only machine has no debugger input. That is a documented gap of this contract. Closing it needs a #25 decision on a bounded poll that is safe with interrupts off and refuses to re-enter a service the debugger interrupted.

### Mouse packets

* Split `ms::hndlr` into PS/2 decoding and an apply function, for example `ms::apply(bttns: [i8; 5], dx: i64, dy: i64, dz: i64)`, which does `set_pre`, stores the buttons, adds to `prescale` and calls `set_post`. `hndlr` keeps its FIFO read and PS/2 decoding and then calls `apply`. `klib::hid::MsPkt` (`klib/src/hid.rs:199`) already carries those four values in the same sign convention (`klib/src/hid.rs:208`).
* The USB service sets `ms_hard.timestamp` from the TSC, as `ms::pkt_read` does, and pushes `MsPkt` values into one bounded queue of 64 entries owned by `ms.rs`. `ms_hndlr` drains it after the PS/2 FIFO and calls `apply` for each.
* **Overflow.** When the queue is full, the incoming packet is merged into the newest queued packet: the deltas are added with saturation, and the buttons become the incoming packet's buttons. The last button state is therefore always kept; a press and release that both fall between two kept packets can be lost. Each merge is counted.
* **Release on detach** does not use the queue. The service sets a `ms.rs` flag "USB mouse released". After draining the queue, `ms_hndlr` applies one packet with no buttons and no movement if the flag is set and the last applied USB packet held any button, then clears the flag. A full queue therefore cannot drop the release.
* Without an i8042, `ms::install` must still increment `ms_hard.install_attempts`. Otherwise the window manager never calls `KbdMsHndlr` (`Adam/WinMgr.HC:308-309`), and USB mouse packets are never applied.

### Held state, competing devices and reconnect

* Modifier flags live in the shared scan code, as they do for two PS/2 shift keys. A release from any device clears the flag while another device, or the other shift key, still holds it. This is the existing dual-shift limitation and is accepted, not repaired here.
* Mouse buttons are absolute per packet, so the last packet from any mouse wins. An idle PS/2 mouse sends no packets and does not disturb a USB drag. A PS/2 packet during a USB drag releases the USB-held button. This is accepted for the first integration; per-source button merging is not proposed.
* On a terminal `Disconnected`, `ControllerFault`, `Cancelled` or `Timeout` (section 4), the service sets the device's detach flag and, for a mouse, the release flag. It frees nothing the drain still reads. The drain then, in this order:
  1. decodes the reports already queued for that device;
  2. stops its key repeat;
  3. injects `Keyboard::release_all` (`klib/src/hid.rs:190`) through `inject`;
  4. marks the per-device slot free, after which the service may reuse it.
* A new generation starts with `Keyboard::default()` and repeat stopped. Its first report is diffed against an empty state, so keys held across the replug are pressed again; they are not inherited.
* Phantom-state reports keep held keys, as `Keyboard::report` already does.

### Key repeat

USB keyboards do not repeat. SET_IDLE(0) is requested so that unchanged reports are not resent, and the decoder ignores unchanged reports anyway.

* The repeat target is the most recently pressed key that is still held. Any new make, including a modifier, replaces the target, as on a PS/2 keyboard. A modifier target emits nothing, so in effect it cancels the repeat. Releasing the target cancels it; releasing another key does not.
* While a target is held, the drain re-emits its make bytes (the bytes `key` emits, `klib/src/hid.rs:123`) through `inject`, so `kbd_build_sc` treats them as repeated key-downs with `SCF_NEW_KEY`, as for PS/2. Phantom-state reports leave the target unchanged; detach cancels it.
* Delay and period come from the last `type_matic` byte, decoded as a PS/2 keyboard does: delay = (((byte >> 5) & 3) + 1) × 250 ms; period = (8 + (byte & 7)) × 2^((byte >> 3) & 3) / 240 s. Before any call, the PS/2 default byte 0x2B applies: 500 ms delay, about 91.7 ms period. After `KbdTypeMatic(0)` it is 250 ms and about 33.3 ms.
* `type_matic` records the byte for USB even when the PS/2 controller is absent or rejects it.
* Repeat is driven by jiffies in the drain. `JIFFY_FREQ` is 1000 Hz, so with the timer hook the period error is at most one jiffy. With the task-level fallback it also includes the service interval.
* `klib::hid::Keyboard` does not yet expose the target usage; a small `repeat` method in `klib/src/hid.rs` is the #26 owner's later change.

### LEDs

* When `build` reports a lock change (`kernel/src/kbd.rs:186-188`), the kernel also records the desired USB LED byte from `KBD.scan_code`. HID output bit 0 is Num Lock, bit 1 Caps Lock and bit 2 Scroll Lock, an order that differs from PS/2.
* For each ready keyboard, the service sends SET_REPORT(Output, ID 0): `21 09 00 02 <interface> 00 01 00` plus one data byte, over EP0 when EP0 is idle. It sends only the latest desired value: a newer change replaces an unsent one.
* Timeout is 500 ms, within the 1 to 1000 ms EP0 range (`klib/src/usb/endpoint.rs:110`).
* A STALL or error is logged and not retried until the next change. LEDs are cosmetic; a failure never takes the keyboard offline.
* After attach, the current LED state is sent once, after SET_IDLE.
* `klib::hid` has no SET_REPORT builder yet. The merged `klib::usb::transfer::Setup` (`klib/src/usb/transfer.rs:143`) can carry these fields; adding the builder is the #26 owner's later change.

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
| `kernel/src/kbd.rs` | Split `pkt_read` into the port read and `inject(raw)`; add the prefix-expiry function (flush `KBD.fifo`, reset `IRQ_LAST.0`); let `type_matic` record its byte; let `build` record the desired USB LED byte; gate every port access (`init`'s controller set-up, `read_pending`, `cmd_*`, `leds_set`, `type_matic`) on an i8042-present flag while still allocating the FIFOs. |
| `kernel/src/ms.rs` | Split `hndlr` into PS/2 decode and `apply`; add the 64-entry `MsPkt` queue with its merge rule and counter, and the release flag; drain both from `ms_hndlr`; with no i8042, skip `rst` but still increment `install_attempts`. |
| `kernel/src/cpu.rs` | Add `set_irq_rip(rip)` for the timer hook. |
| `kernel/src/task.rs` (timer owner) | In `irq_timer`, after `tick`, call the HID drain with the interrupted RIP it already holds, on CPU0 only, with interrupts still off. Without this edit the task-level fallback applies. |
| `kernel/src/main.rs` | Replace the error at lines 217-219 with the i8042-absent path. Boot without any keyboard continues; the desktop is then usable only with USB input. |
| `kernel/exports.txt` | No change: `KbdTypeMatic`, `KbdMsHndlr` and `KbdMsgsQue` are already exported, and no new HolyC-visible name is needed. |
| `klib/src/hid.rs` (#26 owner) | `Keyboard::repeat`, the LED SET_REPORT builder, optionally builders that return `transfer::Setup`, and the keyboard report queue and mouse packet queue as hardware-free types with host tests: overflow keeps the last state, a full queue followed by a release or a detach still ends with every key and button up, and the prefix-expiry decision is correct at the one-eighth-second boundary. |

No structure visible to HolyC changes; the new state lives in Rust statics.

## 4. Required from #25 and shared owners

These are requirements for HID beyond the merged USB design; whether their owners accept them is open.

1. **Service context.** The merged design's single CPU0 service (`docs/P7-USB-Integration.md:71,183`) calls the HID service half after processing completions. The service half does no blocking work and never calls HolyC.
2. **Timer hook.** The CPU0 service owner and the timer owner decide on the drain hook and the `IRQ_RIP` handoff of section 2. Refusal selects the task-level fallback and its documented regressions.
3. **Debugger input.** Either a bounded, interrupts-off, non-reentrant poll for the debugger, or an explicit decision that USB-only machines have no debugger input.
4. **Identity.** Each completion carries the `TransferId` (`klib/src/usb/endpoint.rs:11`), whose endpoint identity includes controller, slot and endpoint, and whose generation changes on every reconnect. HID drops a completion whose id is not its outstanding transfer. Attach reports the generation, speed and the validated configuration bytes. Detach for a generation is delivered before any attach that reuses its port or slot.
5. **Completion data.** For `Success(n)` and `ShortPacket(n)`, a copy of exactly the first n received bytes, n at most the submitted length. The merged design exposes IN data only after completion and acquire (`docs/P7-USB-Integration.md:55`), and HID never sees DMA memory.
6. **Terminal results** (`klib/src/usb/endpoint.rs:18`), and what HID does with each:
   * `Success` and `ShortPacket`: queue the report and resubmit.
   * `Stall` and `TransferError`: wait for #25's recovery of the same generation, keep the held state, and resubmit after recovery. If recovery ends `Offline`, treat it as `ControllerFault`.
   * `Timeout`: never valid for interrupt-IN, which has no deadline. Treat it as a protocol fault: detach the device.
   * `Cancelled`: only HID cancels, when it stops using the device. Detach.
   * `Disconnected` and `ControllerFault`: detach, in the order of section 2.
7. **EP0 sharing.** One outstanding control transfer per device. The HID requests and the LED reports are queued behind #25's own EP0 traffic and never preempt it.

## 5. Validation plan

**Status.** Nothing below has run. The VM lease is held by issue #14, and #28 owns exclusive VM validation. The commands are statically checked against `tools/scripts/run_kernel.py`, `docs/P7-USB-Integration.md` and the QEMU 11.1.0 help output.

**Capabilities.** On 2026-12-08, `qemu-system-x86_64 -machine q35,help` listed `i8042=<bool>` and `usb=<bool>`. `-device usb-kbd,help` listed `attached`, `display`, `msos-desc`, `pcap`, `port`, `serial` and `usb_version`; `usb-mouse` lists the same without `display`.

**Input routing.** QMP `input-send-event` takes an optional `device` that names a display device (a console), not an input device; QEMU's `ui/input.c` gives an event for a console to the handler bound to that console, and an event without a console to an unbound handler. Binding a USB keyboard uses its `display` property. This routing is taken from the QEMU source and documentation (`qapi/ui.json`, `ui/input.c`); it has not been observed on this host. Consequences:

* F1 has no PS/2 devices and leaves `usb-kbd` and `usb-mouse` unbound. Every key and mouse event, HMP `sendkey` included, has exactly one possible receiver. QMP events omit `device`.
* F2 binds `usb-kbd` to a named VGA device with `display=vga0`. QMP events with `"device":"vga0"` reach the USB keyboard; HMP `sendkey` and QMP events without `device` reach the unbound PS/2 keyboard. `usb-mouse` has no `display` property, so F2 attaches no USB mouse.

**Runner limits.** `run_kernel.py` appends `TOS_QEMU_ARGS` (`tools/scripts/run_kernel.py:323,329`), uses HMP on standard input, and types keys with `sendkey <name>` (`tools/scripts/run_kernel.py:353`) after two `prompt` lines. QMP control uses the merged USB fixture's method: `-qmp tcp:127.0.0.1:18250,server=on,wait=off` with `run_kernel.run(timeout=120, keys=None)` and the PowerShell QMP client of `docs/P7-USB-Integration.md`. Key hold times, mouse commands and per-device events are sent over that QMP connection.

### Fixtures

Each fixture runs in its own `target/runs/<id>/`, with the `TOS_TREE` and leased QMP port of the merged USB fixture. The machine options follow `docs/P7-USB-Integration.md`.

```sh
# F1 USB-only: no i8042; unbound USB keyboard and mouse; every input event has one receiver.
TOS_QEMU_ARGS="-machine pc-q35-11.1,usb=off,i8042=off -accel whpx -smp 1 -nic none -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off -qmp tcp:127.0.0.1:18250,server=on,wait=off" py -I tools/scripts/run_kernel.py 150
# F2 Both keyboards: PS/2 keyboard and mouse; USB keyboard bound to display vga0. HMP sendkey reaches PS/2.
TOS_QEMU_ARGS="-machine pc-q35-11.1,usb=off -accel whpx -smp 1 -nic none -vga none -device VGA,id=vga0 -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off,display=vga0 -qmp tcp:127.0.0.1:18250,server=on,wait=off" py -I tools/scripts/run_kernel.py 150
# F3 PS/2 fallback: an empty xHCI controller, no USB devices.
TOS_QEMU_ARGS="-machine pc-q35-11.1,usb=off -accel whpx -smp 1 -nic none -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off" py -I tools/scripts/run_kernel.py 150
# F4 Compatibility: no USB at all; the existing gates, unchanged.
py -I tools/scripts/test_kernel.py
```

Whether OVMF and the kernel's GOP path accept `-vga none -device VGA,id=vga0` in place of the built-in VGA is unchecked; F2's first run checks it with oracle 2's PS/2 equivalent before any USB oracle.

**Lone-prefix fixture (F5).** QEMU's PS/2 keyboard sends an E0 pair back to back, and HMP and QMP have no command for a lone 0xE0, so the stale-prefix case is driven by a development selector. It follows the merged `TOS_USB_TEST` mechanism (`docs/P7-USB-Integration.md:79`) with a value reserved here: `v1:hid-lone-e0`. Once the USB keyboard is Ready, the drain calls `inject(0xE0)` once as if from PS/2, logs `injected=1`, and injects nothing else. Run on F1. The selector does not exist yet.

### Oracles

Run them in this order; each needs the ones before it.

1. **Baseline on clean `main`.** F1 must fail today, as the negative control. Record whether it stops at `the machine has no PS/2 keyboard controller` (`kernel/src/main.rs:218`) or times out with the keys untyped. F3 and F4 must pass today, and F2's PS/2 keyboard must reach the desktop with the default keys. If F2, F3 or F4 fails on clean `main`, stop: the fixture or the machine is at fault, not HID.
2. **Desktop.** On F1, the default keys `\x14\x01Reboot;\n` (`tools/scripts/run_kernel.py:53`) open a terminal with `<CTRL-ALT-T>` and reboot. Pass: `run.json` has `keys_typed: true` and `timed_out: false`, and QEMU exited through `-no-reboot`.
3. **Modifiers and text.** On F1, `test_kernel.py`'s `KEYS` (`tools/scripts/test_kernel.py:28-29`) through `run_kernel.run(150, keys=KEYS)` with F1's `TOS_QEMU_ARGS`. Pass: after the third `prompt`, the log has `42` and then `392` (`tools/scripts/test_kernel.py:30-33`). That covers shifted characters, parentheses, quotes, `%`, `*`, braces and backspace.
4. **`<CTRL-ALT-C>` in interrupt context.** On F1, keys `\x14\x01while (TRUE) {}\n\x01\x03\x01Reboot;\n`. Pass: the run ends by reboot, not by timeout, because `<CTRL-ALT-C>` broke a task that never yields. Run it on F2 through `sendkey` too: the PS/2 result is the reference, and a PS/2 failure stops the comparison. Fails by design under the task-level fallback.
5. **`<CTRL-ALT-D>` address.** On F1, keys `\x14\x01U0 Spin() {while (TRUE) {}}\nSpin;\n\x01\x04`. Pass: within the 150 s timeout the log has `Fault:0x03 Breakpoint` followed by `&Spin+`, the format the debugger gate checks (`tools/scripts/test_kernel.py:50-52`). The run then ends by the runner's timeout, because a USB-only machine has no debugger input (section 2); that timeout is expected for this oracle only. A breakpoint reported in another function, or none, fails: it means a stale `IRQ_RIP`. Reference: the same keys on F2 through `sendkey`. Fails by design under the task-level fallback.
6. **Typematic.** On F1, over QMP, send `input-send-event` with key `a` down, wait 1000 ms on the host clock, then send it up, in a terminal whose output the harness reads. The log must show which `type_matic` byte is in effect. Expected characters: 1 + floor((1000 − delay) / period), ±1. That is 23 with byte 0 and 6 with 0x2B. Run under WHPX only: TCG loses ticks (`tools/scripts/test_kernel.py:93-96`). QEMU's PS/2 model does not repeat keys with `-display none`, so there is no PS/2 baseline count.
7. **Mouse buttons.** On F1, a `TOS_TEST_HC` probe prints `ms_hard.bttns` and `prescale` after each `ms_hard.evt`, while QMP sends a relative move of 10, 5, then left button down, then left button up. Pass: one press and one release, and dx/dy equal to the sent deltas with the same signs as PS/2.
8. **Reconnect and held state.** On F1, over QMP: shift down, `device_del` of `usbkbd`, wait for `DEVICE_DELETED` as the merged fixture requires, `device_add` of `usb-kbd` as `usbkbd2` on port 1, then type `a`. Pass: lowercase `a`, and no shift flag left in `KBD.scan_code`. Repeat with the left mouse button held through `device_del` of `usbmouse`: pass is exactly one release. Repeat the cycle 100 times with bounded allocation counters, as the merged USB oracles require.
9. **Lone prefix.** On F5, after the selector's `injected=1` line, type `a` over QMP. Pass: lowercase `a` within one eighth of a second plus 10 ms after the key event, the prefix-expiry counter is 1, and no report was replaced.
10. **PS/2 fallback.** On F2 and F3, PS/2 input reaches the desktop as in oracle 2, and on F2 also after `device_del` of `usbkbd`. On F4, all current gates pass unchanged.

The host tests of section 3 cover the queue overflow cases (a full queue, then a release; a full queue, then a detach) without a VM.

**Stop conditions.**

* Every run has the runner's finite timeout (150 s), and no QEMU outlives its run.
* A failure is rerun once on clean `main` and under WHPX before it is blamed on HID. Two failures of the same oracle stop the series for review.
* Timeouts and bounds are never loosened to pass.
* The first oracle that fails stops the oracles after it, because they depend on it. Oracles 4 and 5 are the exception under the task-level fallback: their failure is recorded and the series goes on.
* A pass of oracles 2 to 10 with the reviewed #25 transport is the evidence for #26's acceptance criteria. This document claims none of them.

## 6. Checkpoint

Implementation of this contract waits for the #25 transport (service, identity, completion delivery and EP0 queueing as in section 4) to be implemented and reviewed, for the timer-hook decision, and for the VM lease. Until then the HID owner may land only the `klib::hid` additions of section 3, with host tests.
