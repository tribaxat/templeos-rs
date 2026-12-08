# G8-debugkey: source slice for issue #17

State: **validation-wait**. This slice adds a reference probe and source evidence;
it does not resolve #17. No QEMU boots, reference runs or production changes were
made. Another task owns the VM lease. The source does not prove a port-only
discrepancy, so the compatible choice is to preserve input handling until measured.

## Original input path

Paths below are relative to the read-only reference tree at
`C:/Projects/TempleOS/extracted/TempleOS` (this worktree has no `extracted/`).

- `Kernel/KeyDev.HC:178-198,211-212`: `CtrlAltCBSet` registers D with a
  non-shift description and `in_irq=TRUE`. `CtrlAltD` at `:138-145` sets a live
  breakpoint at the interrupted return address, or the window manager's saved
  RIP if the idle task was interrupted. It does not call `Dbg` directly.
- `Kernel/SerialDev/Keyboard.HC:411-421`: IRQKbd saves the return-address pointer
  in `keydev.ctrl_alt_ret_addr` and calls `KbdPktRead`. At `:388-408`, that routine
  decodes with private IRQ state, then forwards the raw byte through `kbd.fifo`
  to `kbd.fifo2`; an E0 prefix waits for its following byte. Calling the shortcut
  does **not** remove its raw byte from the FIFO.
- `Kernel/SerialDev/Keyboard.HC:301-385`: `KbdBuildSC` carries Ctrl/Alt in its
  scan flags, mirrors mapped/raw codes into the two 32-bit halves, and sets
  `SCF_KEY_UP` for a break byte. Modifier releases clear their flags (`:327-336`).
  Ctrl-Alt-letter **make** events clear `SCF_NEW_KEY` in both halves, update
  `last_down_scan_code`, and dispatch the hook at its registered level
  (`:359-378`). The suppression also applies during task-level decoding even
  though the D callback is IRQ-only. Releases do not invoke the shortcut.
- `Kernel/SerialDev/Keyboard.HC:441-464`: `KbdHndlr` decodes `fifo2` again using
  `kbd.scan_code`. Only NEW_KEY events enter `scan_code_fifo`. Down events set
  the down bitmaps; up events clear them. `KbdMsgsQue` (`:467-483`) converts the
  FIFO entries to `MSG_KEY_DOWN` or `MSG_KEY_UP` using `ScanCode2Char` (`:136-155`).
- `Kernel/KDbg.HC:368-385,596-633`: the live breakpoint causes fault entry;
  `Fault2` backs RIP up for I_BPT, enables raw/debug mode and calls `Fault3`.
  `Fault3` (`:564-593`) calls `Dbg2`. Explicit `Dbg` instead calls `Panic` and
  `INT I_DBG` (`:638-651`).
- `Kernel/KDbg.HC:547-558`: `Dbg2` focuses the current task, clears only
  `kbd.scan_code`, installs `SysGetStr2` and enters `UserTaskCont`. It does not
  flush either FIFO or the task's queued messages, reset the private IRQ decoder,
  or clear the down bitmaps. `SysGetStr2` (`:337-341`) calls raw `GetS`.
- `Kernel/SerialDev/Message.HC:123-179,182-190,209-243`: `GetKey` accepts only
  KEY_DOWN messages; key-up messages are discarded by the scan. In debug mode
  it polls `KbdMsHndlr(TRUE,FALSE)` and `KbdMsgsQue`. `GetChar` ignores zero
  characters; `GetS` appends nonzero characters until newline. The mouse/keyboard
  handler drains raw `fifo2` at `Kernel/SerialDev/Mouse.HC:330-338`.
- `Kernel/Sched.HC:211-238` handles Ctrl-Alt-Del/Tab/X/C flags. D uses the live
  breakpoint path, not a scheduler D flag.

## Port input path and possible differences

- `kernel/src/kbd.rs:126-168`: `pkt_read` has private `IRQ_LAST` state, dispatches
  the shortcut, then queues the raw bytes. `ctrl_alt_key` (`:152-168`) excludes
  KEY_UP; `build` and `hndlr` (`:173-224`) decode again using `KBD.scan_code`,
  suppress NEW_KEY events and maintain the down bitmaps.
- `klib/src/kbd.rs:128-208`: `kbd_build_sc` implements the same modifier release,
  NEW_KEY suppression and two-half encoding. The raw break bit is converted to
  SCF_KEY_UP explicitly; the original's `BEqu` overwrites bit 7 with the E0
  prefix flag (`Keyboard.HC:310-312`), producing the same representation.
  The existing `ctrl_alt_letter_is_not_a_new_key` test at `:242-254` checks
  suppression, but does not prove debugger-entry ordering or the following line.
- `kernel/src/api/desk.rs:83-99,108-149,325-355`: D is registered IRQ-only;
  the callback sets `BptS(cpu::irq_rip(),...)` or the idle case's window-manager
  breakpoint. `kernel/src/cpu.rs:134-154,264-275` saves the interrupted RIP,
  routes breakpoints into `debug`, and implements explicit `INT I_DBG`.
- `kernel/src/task.rs:200-207,1063-1109` handles Del/Tab/X/C events, matching the
  original scheduler; D does not travel through that flag handler.
- `kernel/src/api/dbg.rs:383-402,728-770` installs the breakpoint and enters
  `fault2`/`fault3`. `dbg2` (`:659-680`) resets only `KBD.scan_code`, then runs
  the command loop. NULL `fp_getstr2` selects raw input via
  `kernel/src/api/jobs.rs:280-292`, instead of the original's SysGetStr2 pointer.
- `kernel/src/kbd.rs:254-340,405-435,458-520`: the polling path drains FIFO bytes,
  queues key-down/up messages, discards up messages when `get_key` asks for down,
  and reads nonzero characters into a line. The original uses a 512-byte raw
  line buffer and the port uses 255 bytes; that does not explain a leading d.

**Inference, not a reference result:** resetting the task scan code loses modifier
history only for bytes already decoded at task level. If Ctrl/Alt/d are all still
pending, replay restores the modifiers and suppresses d. If just Ctrl/Alt have
been decoded, the pending d can become a plain character after the reset. A d
already decoded as a shortcut is suppressed; a later typematic d make can become
a plain character. A d release alone remains KEY_UP and cannot supply the letter.
Both implementations expose these orderings. IRQ timing, scheduler timing,
preexisting messages and repeat delivery still require reference/port measurement.

## Probe and deferred commands

`tools/scripts/probes/DbgKeyRef.HC` gives Dbg fresh private FIFOs, seeds set-1 bytes
at four task-decoding boundaries, and calls the **real** Dbg/GetKey/GetS path. It
restores the keyboard record and focus afterward. It waits for mouse installation
before disabling interrupts. No external keys should be sent during the fixture.
This is an explicit-Dbg fixture: it does not simulate hardware IRQ delivery or
claim to measure the timing of the physical Ctrl-Alt-D shortcut.

The chord bytes are Ctrl down `1D`, Alt down `38`, d down `20`, followed by d up
`A0`, Alt up `B8`, Ctrl up `9D`. The held-repeat case adds another `20` before
releases. The next typed text is `G8Next;` then `G2;`, each with Enter. A leftover
d turns the first command into the valid `dG8Next;`, which records its presence.
Shift make/up events are included for capitals. All cases must record
`next_calls=1`, `returned=1`, and the final `ref dbgkey.complete=1` must exist;
missing output, exceptions or timeout are failures, not an empty-input result.

Expected source prediction for `ref dbgkey.<case>.first_d` (unmeasured):

| Case | Bytes decoded before Dbg | first_d |
|---|---|---|
| pending | none | 0 |
| modifiers_decoded | Ctrl, Alt | 1 |
| letter_decoded | Ctrl, Alt, d | 0 |
| held_repeat | Ctrl, Alt, d; repeat queued | 1 |

After the lease is free, run from the main checkout with `vm/ref-base.img`:

```powershell
$env:TOS_QEMU_ARGS='-accel whpx'
py -I tools/scripts/tos_ref.py run C:/Users/AIITACO/.t3/worktrees/TempleOS/backlog-g8-debugkey-att-fd2aef5b5425a9ba/tools/scripts/probes/DbgKeyRef.HC 120
```

Save the exact command, raw output and source revision. The probe is uncompiled
and unrun in this slice; do not create a reference fixture from the predictions.
Compare the measured fields to the table and investigate any mismatch first.
The port does not export KbdHndlr, so this reference-only fixture is not directly
runnable there; no exports are added in this slice.

The next checkpoint is a real IRQ Ctrl-Alt-D comparison on both machines: use
`Demo/DbgDemo.HC`, press and release Ctrl-Alt-D once, record the first debugger
line before correcting it, then type `G2;` and record successful return. Record
hold/release timing and any repeat. Once this establishes whether behavior differs,
make only the proven fix and add a host regression if the fix belongs in klib.
Then run the existing kernel gates from the port worktree (with the reference
assets available for the reference gate):

```powershell
$env:TOS_TREE='C:/Projects/TempleOS/extracted/TempleOS'
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
py -I tools/scripts/test_kernel_diff.py
```

`test_kernel.py` includes Dbg/G, a breakpoint, S single-step, G2 and successful
return (`sq=9`). Those runs and the real shortcut comparison remain required for
#17. No acceptance box is checked and no merge/issue closure is authorized here.

## Checks for this slice

Passed: `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets`,
`cargo clippy -p kernel --target x86_64-unknown-uefi`,
`cargo build --target x86_64-unknown-uefi`, and
`cargo build -p kernel --target x86_64-unknown-uefi`. Cargo was invoked from
`%USERPROFILE%/.cargo/bin`. Source/ISO-dependent host tests can return early
because the local assets are absent; these passes do not establish corpus or
differential coverage. The changed files pass the LF byte check and
`git diff --check`.

An additional host syntax attempt used `cargo run -p hcbindgen --` with the
read-only tree, `/Kernel/KernelA.HH`, `/Kernel/KernelB.HH`, `/Kernel/KernelC.HH`,
and the absolute probe path (output in ignored `target/g8-probe-host-parse.rs`).
It failed at `/Kernel/KernelB.HH:9: Invalid lval`, before reading the probe. This
is not evidence that the probe compiles. No compiler or header changes were made
to work around it. The required original-machine compile/run is still pending.

The diff was reviewed locally for fixture isolation, valid make/up sequences and
source citations. The coordinator's Opus review of the exact PR head remains
pending. Shared-document edits are reserved for the coordinator and listed in the
PR body; this slice changes only this task document and its probe.
