# G8-debugkey: Ctrl-Alt-D debugger input

The canonical simultaneous Ctrl-Alt-D trial now matches the reference: no leading
`d`, one execution of `G8Next`, and a successful return through `G2`. The port
finishes decoding buffered raw keys before clearing the task scan code at debugger
entry. Issue #17 remains open for the full kernel gate and independent review.
This is a bounded input fix, not a claim about input rates or every arrival order.

## Buffered-key reset fix

The decisive pair on 2026-12-08 used the unchanged `DbgKeyIRQ.HC` printing loop,
WHPX and one simultaneous `sendkey ctrl-alt-d 100` per machine. The original
5.03 printed `first_d=0`; the unfixed port printed `first_d=1` and its command
line contained `dG8Next;`. Both printed `next_calls=1` and `returned=1`.
The pair is retained under `target/g8/decisive-pair-99e5-1`; its port run is
`20261208-190919-30580-0`, at `b7ee589609e7a36569e3e1b5e608865922603ab2`.

`Kernel/KDbg.HC:551` clears `kbd.scan_code`; the port already did that.
The original clears `SCF_NEW_KEY` for a Ctrl-Alt-letter make in
`Kernel/SerialDev/Keyboard.HC:359-378`. The earlier port trace below establishes
the failing boundary: Ctrl and Alt were decoded before reset, while their `d`
remained in `fifo2`. Decoding that byte after reset loses the modifiers and
turns it into an ordinary character.

`kbd::debugger_reset` now drains only the already-buffered `fifo2` through the
existing `hndlr`, and then clears `scan_code`. Only the FIFO-empty check and
the reset share an interrupt-masked section, so an IRQ cannot enqueue a byte
between those operations. The drain calls `hndlr` outside that section;
HolyC callbacks and LED commands retain the caller's interrupt state, which
in the debugger is IF=0 (see L17-1 below). A callback that throws during the
drain is caught and reported, and the drain goes on. The helper does not read the controller or flush the
raw, decoded or message queues. Ordinary
keys follow the existing `SCF_NEW_KEY` enqueue path into `scan_code_fifo`, with
the same capacity rules; existing decoded keys and task messages stay queued.
The pending chord's `d` follows the existing Ctrl-Alt-letter suppression rule.
Task decoding calls `ctrl_alt_key(sc, false)`, so `ctrl_alt_cb` rejects the D
hook registered with `in_irq=true` (`Kernel/KeyDev.HC:212`); the default D hook
also refuses entry while `IsDbgMode` is set. This decoding cannot re-enter the
default D callback; this argument does not establish non-re-entry for other
HolyC callbacks. The null-FIFO guard preserves early debugger entry.
No owned Rust allocation is held by the new helper across a keyboard callback.

Draining before reset is a port-side ordering adjustment, **not** an operation
performed by original `Dbg2`. The controlled original FIFO cases below remain
valid: the original can show `d` in other arrival orders. Those decoder-only
tests do not exercise the new kernel entry helper. No rate, cadence, observer,
BootRAM or KCfg work forms part of this fix.

The fix starts at main `289f9a10b27c5ae1a32f0735aeeb0abfec73c034`, excluding the
unpublished clock/cadence/trace work preserved on `backlog/g8-debugkey-phase-1`.
The tested post-review runtime head is
`dd22a6f42a53cbe193ba151473e41a63f0666538`. It narrows interrupt masking as
described above. Formatting passed before that commit; the remaining granted
checks below passed on that exact head, in order.
All runtime records report a clean source tree and disabled trace overrides.

| Granted check, in execution order | Result |
|---|---|
| `cargo fmt` | Exit 0 |
| `cargo clippy --all-targets` | Exit 0 |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | Exit 0 |
| `cargo test` | Exit 0; no failed or ignored tests |
| One port-only canonical IRQ trial, 150-second bound | `first_d=0`, `next_calls=1`, `returned=1`; literal `G8Next;`; exit 0, no timeout |
| `test_kernel_ref.py`, WHPX | Exit 0; 52 facts match |
| `test_kernel_diff.py`, WHPX | Exit 0; 45 programs match; QEMU exit 1 is the guest halt, no timeout |

The post-review port run is `20261208-192939-38280-0`; the reference gate's port
run is `20261208-193025-25628-0`; the differential run is
`20261208-193043-40472-0`. The port probe reported `preexisting_msgs=1`, flushed
before readiness by its existing `FlushMsgs`; it still recorded exactly one
`G8Next` call and a return. Raw logs and invocations remain under
`target/g8/repair1-99e5-1`, with full
`run.json`, serial logs and images in each `target/runs/<id>` directory.
The [machine-readable evidence](evidence/G8-Debugkey-keyfix.json) records the
facts, source revisions and hashes. One own VM ran at a time with
`CARGO_BUILD_JOBS=4`; lane 2 and CPU slot 1 were released at
`2026-12-08T18:31:26.7730702Z`, after an audit found zero owned QEMU, Python,
Cargo or rustc processes. The other worker's reference VM was left running.
The earlier fix-head evidence at `64e9dcd` remains in
`target/g8/keyfix-99e5-1` and the evidence JSON; it is separate from this repair.

`test_kernel.py` is deliberately pending a separate all-lane grant. Independent
exact-head re-review and merge are also pending. There is no fixture for the
kernel helper. Queue preservation and default-D non-re-entry are source
arguments, not a test of arbitrary HolyC callbacks, throws, or LED commands.
There is no physical-keyboard or long-held-key validation in this bundle.

## L17-1: task-level Ctrl-Alt callbacks in the debugger (#161)

Running task-level Ctrl-Alt callbacks with IF=0 in the debugger is how the original
works, so it is a supported behaviour and not a port limitation. `GetKey` polls the
keyboard between `PUSHFD CLI` and `POPFD` in debug mode (`Kernel/SerialDev/Message.HC:159-166`).
Its comment says the debugger avoids the interrupt-driven keyboard on purpose.
`Fault3` also runs `Dbg2` between `PUSHFD CLI` and `POPFD` (`Kernel/KDbg.HC:567-592`),
so the debugger runs with IF=0 even when a HolyC `IntEntrySet` has made the
entry a trap gate. `Fault2` sets single-user mode, and `_YIELD` returns at once
in that mode (`Kernel/Sched.HC:157-161`). A callback therefore cannot wait for
another task. The callbacks of the tree do not wait: F, M and Z change a setting.
A, S and T call `Spawn`, and B and G call `PopUp` without a parent, which does
not wait (`Kernel/Job.HC:381-384`). What these callbacks start runs after `G`
or `G2`. A callback that waits for another task would hang on 5.03 too.

`tools/scripts/probes/DbgCtrlAlt.HC` checks this on both machines. It seeds
Ctrl-Alt-L, `CANext;`, Ctrl-Alt-K, `CANext;` and `G2;` into private keyboard
FIFOs, then calls `Dbg`. The L callback records its context, spawns a worker and
yields 100 times. The K callback throws. On 2026-12-11 the original (WHPX,
`tos_ref.py run`) printed the following:

```
ref dbgca.cb_calls=1
ref dbgca.cb_if=0
ref dbgca.cb_dbg_mode=1
ref dbgca.cb_single_user=1
ref dbgca.worker_seen_in_cb=0
ref dbgca.worker_after_return=1
ref dbgca.throws=1
ref dbgca.cmds=2
ref dbgca.cmd_if=0
ref dbgca.caught=0
ref dbgca.if_after_dbg=0
ref dbgca.remaining_msgs=1
ref dbgca.if_restored=1
ref dbgca.complete=1
```

The port at origin/main `d82e351` did not match. It printed `caught=65626F72504143`
(`'CAProbe'`), `cmds=0` and single-user mode still on, and then hung. Run
`20261211-074151-14048-0` timed out with the CPU spinning in `task::sleep_until`.
In that run `kbd::debugger_reset` drained the seeded bytes before `dbg2`'s command
loop and its `job::tried`. The K callback's throw therefore left `Dbg` and skipped
`Fault2`'s restores. In the original, these bytes are decoded only by the
command line's poll, where `UserTaskCont` catches the throw. The reset now runs
each `hndlr` under `job::tried`, reports a throw with `put_except` and goes on
draining. `fault3` now runs with interrupts off, like the original. After this
change, port run `20261211-074708-32192-0` printed the same 14 lines as the
original. The probe tests seeded FIFO bytes. It does not test a callback that waits
or a physical keyboard. With this change, under WHPX, `test_kernel.py` passed,
including its debugger case with a breakpoint, a single step and the return.
`test_kernel_ref.py` matched 54 facts and `test_kernel_diff.py` matched 47
programs. `test_debugkey.py --irq` returned `first_d=0` on both machines, with
`next_calls=1` and `returned=1`.

## Original input path

Paths below are relative to the read-only reference tree at
`C:/Projects/TempleOS/extracted/TempleOS`. Its source tree, ISO and reference base
were copied into the worktree for validation; the root copies were only read.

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
- `kernel/src/task.rs:200-207,1067-1113` handles Del/Tab/X/C events, matching the
  original scheduler; D does not travel through that flag handler.
- `kernel/src/api/dbg.rs:383-402,728-770` installs the breakpoint and enters
  `fault2`/`fault3`. `dbg2` (`:659-680`) resets only `KBD.scan_code`, then runs
  the command loop. NULL `fp_getstr2` selects raw input via
  `kernel/src/api/jobs.rs:280-292`, instead of the original's SysGetStr2 pointer.
- `kernel/src/kbd.rs:254-340,405-435,465-529`: the polling path drains FIFO bytes,
  queues key-down/up messages, discards up messages when `get_key` asks for down,
  and reads nonzero characters into a line. The original uses a 512-byte raw
  line buffer and the port uses 255 bytes; that does not explain a leading d.

Resetting the task scan code loses modifier
history only for bytes already decoded at task level. If Ctrl/Alt/d are all still
pending, replay restores the modifiers and suppresses d. If just Ctrl/Alt have
been decoded, the pending d can become a plain character after the reset. A d
already decoded as a shortcut is suppressed; a later typematic d make can become
a plain character. A d release alone remains KEY_UP and cannot supply the letter.
The reference FIFO runs measured all four outcomes below. Some historical real
IRQ trials matched, including the leading-d case, but the canonical and integrated
comparisons below differ. These bounded trials do not establish real-input
equivalence or identify which phase occurred in each VM.

## Probes and injection commands

`tools/scripts/probes/DbgKeyRef.HC` gives Dbg private FIFOs and seeds set-1 bytes
at four task-decoding boundaries. Each case runs in a **fresh reference VM**.
Before seeding, a neutral Ctrl-up byte primes KbdHndlr's private last_raw_byte to
a known non-E0 state; its generated scan event is flushed. `FlushMsgs` removes
and counts preexisting task messages. After Dbg, synthetic messages are drained
and counted before restoring the keyboard record and focus. The private static
decoder byte is not claimed to be restored: no second case or keyboard test runs
in that VM. This resolves the earlier PR93-F2 isolation limitation. All four
runs reported zero preexisting messages and one remaining message, drained before
return. The fixture waits for mouse installation before disabling interrupts.

The chord bytes are Ctrl down `1D`, Alt down `38`, d down `20`, followed by d up
`A0`, Alt up `B8`, Ctrl up `9D`. The held-repeat case adds another `20` before
releases. The next typed text is `G8Next;` then `G2;`, each with Enter. A leftover
d turns the first command into the valid `dG8Next;`, which records its presence.
Shift make/up events are included for capitals. All cases must record
`next_calls=1`, `returned=1`, and the final `ref dbgkey.complete=1` must exist;
missing output, exceptions or timeout are failures, not an empty-input result.

Measured `ref dbgkey.<case>.first_d` on the original:

| Case | Bytes decoded before Dbg | first_d |
|---|---|---|
| pending | none | 0 |
| modifiers_decoded | Ctrl, Alt | 1 |
| letter_decoded | Ctrl, Alt, d | 0 |
| held_repeat | Ctrl, Alt, d; repeat queued | 1 |

`tools/scripts/probes/DbgKeyIRQ.HC` exercises the real IRQ/hook/breakpoint path.
Its finite loop matches `Demo/DbgDemo.HC:20-26`, printing a dot every 2,000,000
iterations. `test_debugkey.py` drives both machines, checks complete result
fields, and preserves monitor commands, screenshots and source/asset metadata
under `target/g8/<UTC>/`. The guest drains stale messages before signaling ready;
the host sends the next command only after the chord has been released.
The recording commands also live in Adam, pointing at the fixture's live globals,
so they work when the original's documented idle-task path stops Window Mgr.
A reference trial before this repair stopped Window Mgr and could not resolve
the child-only recording command; its failed result and screenshot are retained.

Reproduce from this worktree, with a local copy of `vm/ref-base.img`:

```powershell
$env:TOS_QEMU_ARGS='-accel whpx'
$env:TOS_TREE='C:/Projects/TempleOS/extracted/TempleOS'
$env:TOS_RUNS_KEEP='1000'
py -I tools/scripts/tos_ref.py run tools/scripts/probes/DbgKeyRef.HC 90
py -I tools/scripts/test_debugkey.py --self-test
py -I tools/scripts/test_debugkey.py --fifo
py -I tools/scripts/test_debugkey.py --irq
py -I tools/scripts/test_debugkey.py --irq --staggered
py -I tools/scripts/test_debugkey.py --irq --ref-only
```

For port-side development tracing, set `$env:TOS_DEBUGKEY_TRACE='1'` before the
paired `py -I tools/scripts/test_debugkey.py --irq` run. The runner adds
`dev-debugkey-trace` to its existing `dev-guest-events` feature string and records
the environment value and build command in `run.json`. Only the exact value `1`
enables tracing; unset it for ordinary runs. The reference side and `first_d`
oracle are unchanged. Trace capture can perturb timing, and a port-only trace
cannot establish the reference's internal ordering. Equal outcomes, trace overflow
or missing required trace sites make the admitted single trial inconclusive;
do not retry it. The bounded validation below passed; the attribution trial was
inconclusive because both machines returned the same character outcome.

`--fifo` uses `tos_ref.run` with a generated, single-case prefix for each fresh VM.
The direct tos_ref command runs the default pending case. No KbdHndlr export is
added to the port. `--irq` calls the existing APIs and sends the reference HMP
command **`sendkey ctrl-alt-d 100`**. The port's existing byte-04 mapping sends
`sendkey ctrl-alt-d` (the same 100 ms default). Then the driver types `G8Next;`
and `G2;`, with Enter. This is a usable automated reference injection method,
resolving PR93-F1 without editing tos_ref.py, run_kernel.py or their shared tests.

`--staggered` instead opens a loopback-only QMP connection on a fresh port and
sends `input-send-event` requests with this event shape:

```json
{"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"down":true,"key":{"type":"qcode","data":"ctrl"}}}]}}
```

The exact sequence is Ctrl down, wait 250 ms, Alt down, wait 250 ms, D down,
wait 100 ms, then D/Alt/Ctrl up (`down=false`). It waits another 500 ms before
typing the next command. On the port a task-owned host thread observes this
run's serial readiness/result markers and drives QMP alongside `run_kernel.run`.
The command log contains each request and its monotonic timestamp. Both VMs
must report first_d in {0,1}, next_calls=1 and returned=1. The comparison JSON
records whether first_d matched, without requiring identical scheduling phases.
Missing markers, compiler errors, driver failures or missing results fail the run.

## Results and validation

### Opt-in trace trial

The single admitted canonical paired trial on 2026-12-08 returned reference
`first_d=1` and port `first_d=1`, with `next_calls=1` and `returned=1` on both.
It is **inconclusive**, not proof of equivalence or an explanation of the earlier
divergence. No retry was made. The reference was not instrumented.

Evidence is in `target/g8/20261208T133407332738Z/`; the port run is
`target/runs/20261208-143422-41476-0/`. Source was local HEAD
`0a879c28fdd19a664b07c7a5bbb730ef8b772418` plus the trace/runner changes captured
in that run's `source.diff`. The untracked trace module is published with this
change. `run.json` records `TOS_DEBUGKEY_TRACE=1` and the build features
`dev-guest-events,dev-debugkey-trace`. Kernel SHA256 is
`9152e85ead1b55b97716679515a42bb4ff1793cdde6cca74d4910f06d03c4d3f`;
serial SHA256 is
`7890b3f6231713886a2f415ed622d52e36c4a927a4425818373d72ec55ca7578`.
The port exited with code 0, no timeout, after 31.5 seconds.

The trace contains 93 ordered records, all 12 site kinds, and `overflow=false`.
It identifies this port run's route:

- Sequences 390–395 decode Ctrl and Alt at task level before the D interrupt.
- Sequences 396–397 consume D make (`20`) at IRQ level and select the interrupted
  task `7BCBF028` as the breakpoint target, at RIP `776F8591`.
- Sequences 398–399 reset task scan state from `C3800000C38` to zero, with one
  raw FIFO byte pending. The IRQ state is retained.
- Sequences 404–409 poll release bytes and then decode the pending D make with
  cleared task modifiers, producing scan `802000008020`.
- Sequence 417 creates the D-down message (`raw=64`, hexadecimal ASCII d).
  After a zero-character Alt return at 422, sequences 424–425 read and return
  that queued d. `KeyReturn target=0` means the first scan of that GetKey call;
  the preceding GetKey call's polling created the message. This was not a
  pre-reset queued d or a character obtained from D release.

This is the measured `modifiers_decoded` route on the port. Trace capture masks
interrupts briefly and can affect timing. Nothing here establishes which route
the uninstrumented reference took or why earlier canonical trials differed.

The admitted host/build bundle passed: three standalone ring tests, all 30
`test_run_kernel.py` tests, `cargo fmt` followed by `cargo fmt --check`,
`cargo clippy --all-targets`, kernel UEFI Clippy without features and with
`--features dev-guest-events,dev-debugkey-trace`, the default workspace UEFI
build, and kernel UEFI builds without features and with those features.
Two Clippy static-pointer warnings were corrected before the final feature
lint/build. Standalone ring tests warn about runtime-only unused fields; the
runner suite reports an existing unclosed-file warning in `tos_suite.py`.
The full cargo test suite and three broad VM gates were not rerun in this
bounded grant; their historical results below remain separate.

The trial used WHPX, `CARGO_BUILD_JOBS=4`, `TOS_RUNS_KEEP=1000000` and the
exclusive CPU lease `templeos-issue17-trace-bundle-0b35-1`. The pre-run audit at
13:34:07 UTC and post-run audit at 13:35:03 UTC found zero QEMU/cargo/rustc
processes. The CPU lease and both VM lanes were released at
2026-12-08 13:35:13 UTC. Issue #17 remains open.

### Earlier evidence

Keep the evidence strata separate:

- Historical Demo-style canonical simultaneous chord: reference 0 in **5/5**,
  port 1 in **2/2**. This includes the failed equality-assertion trial and the
  final paired validation, plus three reference-only trials. It is not a single
  anomalous comparison. Raw historical evidence remains in
  `docs/evidence/G8-Debugkey.json`.
- Historical Demo-style staggered chord: reference 1 and port 1 in **2/2 each**.
  Earlier tight-loop controls without dot printing produced 0 on both machines
  with simultaneous and staggered arrival.
- Integrated simultaneous chord on clean
  `29c02c20a211404b742e4d254b8d86fa938096eb`: reference **0**, port **1**,
  one trial each. Evidence: `target/g8/20261208T131408751164Z/`; port run
  `20261208-141423-33168-0`.
- Integrated staggered chord on the same source: reference **0**, port **1**,
  one trial each. Evidence: `target/g8/20261208T131507789009Z/`; port run
  `20261208-141523-31988-0`. This differs from the historical staggered outcomes.

The integrated trials ran serially under WHPX with an exclusive host/CPU lease,
`CARGO_BUILD_JOBS=4`, `TOS_RUNS_KEEP=1000000`, unchanged time bounds and no retries.
Both recorded `next_calls=1`, `returned=1`, no port timeout and QEMU exit 0.
The lease ended at 2026-12-08 13:15:56 UTC with zero QEMU/cargo/rustc processes.
Driver exit 0 validates the bounded result fields and return, **not equivalence**;
`same_first_d=false` remains evidence of the unexplained observed divergence.

The four reference FIFO cases establish that the original can produce either
character outcome in different phases. They do not explain why the machines
reach different phases in the canonical scenario. The buffered-key reset fix
above addresses the observed port boundary without claiming reference timing
attribution or starting another instrumentation study.

The host regression `debugger_reset_preserves_reference_input_orderings` in
`klib/src/kbd.rs` checks all four measured decoder phases and rejects character
input from the release events. The next ordinary key is preserved in each case.

Historical validation at the source recorded below passed: `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets`,
`cargo clippy -p kernel --target x86_64-unknown-uefi`,
`cargo build --target x86_64-unknown-uefi`, and
`cargo build -p kernel --target x86_64-unknown-uefi`. Cargo was invoked from
`%USERPROFILE%/.cargo/bin`. Unlike the early slice, local assets were available:
the corpus and host differential tests ran. `test_kernel.py` passed all 15 cases,
including Dbg/G, a breakpoint, S single-step, G2 and return (`sq=9`).
The final-build 15-case rerun also passed. `test_kernel_ref.py` passed all 52
facts and `test_kernel_diff.py` passed all 45 programs. VM lease released at
2026-12-08 08:36:06 UTC with QEMU process count 0. The later, separately admitted
integrated bundle above reran only the two IRQ comparisons, not these full gates.

Full gate commands, run serially with TOS_TREE set and TOS_RUNS_KEEP=1000:

```powershell
py -I tools/scripts/test_kernel.py
$env:TOS_QEMU_ARGS='-accel whpx'
py -I tools/scripts/test_kernel_ref.py
py -I tools/scripts/test_kernel_diff.py
```

Raw results, source SHAs, QEMU arguments, asset hashes and run IDs are collected
in `docs/evidence/G8-Debugkey.json`; full local logs and screenshots remain in
the referenced target directories. The production source was rebased onto
`e76282a18db62e79642e67fe6e2b01e433106e0a`; later commits on this branch change
only the task probes, driver, a host-only regression and evidence/docs. No unmerged #33 changes were
consumed. The earlier hcbindgen attempt failed before the probe; actual reference
compilation/execution now supersedes that limitation.

F3's historical tally and unsupported no-fix conclusion are corrected here.
Issue #17 is not closed. The coordinator owns independent review and completion
of the pending full kernel gate. No agents, review requests, watches or merges
were started by the implementation owner. Physical-keyboard testing and
real long-held typematic streams remain outside these bounded trials; one repeat
make is covered by the reference FIFO fixture.
