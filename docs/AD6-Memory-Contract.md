# AD6 memory: isolation, user-buffer and handle contract (preparation)

Issue #38 (`AD6-memory`), phase 9. This is a bounded preparation slice. It states observable requirements and fixture oracles for protected user-mode processes; it does not implement them. Nothing here is accepted architecture, and no acceptance box of #38, AD6 or phase 9 is ticked by it.

This document does not select a protection model, privilege mechanism, syscall entry instruction, syscall numbers, handle encoding, structure layout, executable or loader format, address-space layout or address ranges. Issue #37 (`AD6-profile`) owns the protection model and boot-profile selection, and its accepted, merged outcome gates implementation. Issue #36 (AD5) owns the application stack and ABI. Both were open on 2026-12-08. Names such as "copy-in", "handle" and "process" below are semantic roles, not interface names.

## Sources

| ID | Source | What it establishes here |
|---|---|---|
| S01 | [AD6 task](Agent-Desktop-Plan.md#phase-9-modern-application-foundation) and the phase 9 "Done when" paragraph | Accepted requirements: user-mode execution, separate address spaces, validated syscalls, handles, fault containment and cancellation. An application "cannot corrupt another process or kernel memory through its supported interfaces". A ring-0 prototype cannot satisfy the protected-runtime gate. |
| S02 | [Product boundaries](Agent-Desktop-Plan.md#product-boundaries), [D12](RustPort-Plan.md#10-decisions), [CLAUDE.md decision 12](../CLAUDE.md#decisions-already-made) | Unrestricted legacy HolyC stays in a separate compatibility profile; loading it beside protected processes is not isolation. |
| S03 | Issue #38 acceptance criteria | Separate address spaces with controlled kernel mappings; validated syscall numbers, buffers and handle ownership; malformed pointers and memory faults terminate the culprit while kernel and peer stay live. |
| S04 | Original `Doc/Charter.DD:46` and `:50`; `Kernel/Mem/PageTables.HC:102-147` | The compatibility charter is ring 0 only with one identity-mapped address map. Every original page-table entry carries the user bit (`OR EAX,7`, leaves `0x87`). |
| S05 | Original `Kernel/KernelA.HH:348-360` (`CGDT`) and `Demo/Lectures/Ring3.HC:1-10` | The original layout reserves `cs64_ring3`, `ds_ring3` and per-core `tr_ring3` only for a demo that enters ring 3 and faults back. It is not a protection service. |
| S06 | Port [paging.rs:186-215](../kernel/src/paging.rs#L186-L215) | The port reproduces S04: present, writable, user, large identity leaves; no no-execute bit; CR4 `0x6B0` leaves SMEP and SMAP off; EFER sets only LME. Ring 3 code would therefore reach all mapped memory. |
| S07 | Port [cpu.rs:19-35](../kernel/src/cpu.rs#L19-L35) and [cpu.rs:133-209](../kernel/src/cpu.rs#L133-L209) | The port keeps the `CGDT` ring-3 descriptors. Every exception either enters the debugger in the running task, throws `DivZero`, or dumps registers and halts the machine. No exception terminates only a culprit. |
| S08 | Port [task.rs:900-913](../kernel/src/task.rs#L900-L913); [RustPort-Plan.md](RustPort-Plan.md) "Compatibility scheduler" | `kill` sets a flag the cooperative scheduler honours. Task validity is a signature check on a pointer in the shared low identity map, not ownership. Preemption for modern processes is assigned to AD6. |
| S09 | [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md) (lines 10, 116, 164) | The merged AD5 preparation leaves protection to AD6. Its service table is a prototype transport, and a ring-0 prototype fault may stop the run. |

Not consumed: open PR #79 (AD6 protection boundaries) and any other unmerged sibling document. Where #37's accepted outcome later conflicts with this document, #37 wins and this document is revised.

## Baseline gaps

There is no user-mode process, per-process address space, syscall entry, handle table or culprit-only fault path in the kernel today (S06 to S08). Every requirement below is therefore unimplemented and every fixture is not yet runnable. The compatibility profile must keep S04 to S08 behaviour unchanged; none of these requirements applies to it.

## Requirements

Each requirement names its observable result. "Culprit" is the process whose call or instruction triggered the condition. "Peer" is another live modern process. "Refused" means the call returns a distinguishable error, with no effect on kernel or peer state and no partial write visible to the caller beyond what the requirement allows.

| ID | Requirement | Observable result |
|---|---|---|
| M01 | Separate address spaces | A store by process A at any address it can name never changes a byte that process B or the kernel observes, unless the kernel established an explicit shared mapping for both. |
| M02 | Controlled kernel mappings | Kernel code, data, heap, page tables, firmware data, frame buffer and device memory are inaccessible from user mode unless explicitly granted. A user read, write or execute of any such address faults as M10 describes. The S06 user-bit-everywhere identity map is never active while user code runs. |
| M03 | User pages cannot run kernel privilege | Kernel execution never fetches instructions from a user-writable page, and kernel access to user memory happens only inside the validated copy paths of M05 to M08. How this is enforced (hardware features or software checks) is #37's choice; the fixture checks the result. |
| M04 | Syscall number validation | Every unassigned, negative, out-of-range or reserved selector is refused before any argument is read. The refusal is the same for every invalid value and does not depend on stale kernel memory. |
| M05 | Range arithmetic | A user buffer `(base, len)` is rejected when `base + len` overflows 64 bits, when any byte lies outside the caller's user range, or when any byte is non-canonical. `len = 0` is accepted or refused by one documented rule that never dereferences `base`. |
| M06 | Mapping and permission | Every page a buffer touches must be mapped in the caller and carry the needed permission at the time of access: readable for kernel input, writable for kernel output. Read-only, guard, unmapped and kernel pages refuse. A buffer that straddles a page boundary is checked for every page, not only the first and last byte. |
| M07 | Fault-safe copy | A fault during a copy, including one caused by a peer thread unmapping or reprotecting the range during the call, produces a refusal for the culprit. It never panics, halts or faults the kernel, and leaves no kernel lock held. |
| M08 | Single fetch | The kernel copies each input value it validates once and uses only that copy. A user change during the call (another thread rewriting a length, pointer or handle) cannot bypass validation. Output that is partially written before a refusal is either documented as caller-visible scratch or not written at all; it never extends past the validated range. |
| M09 | Handle ownership | A handle is meaningful only in the process that holds it. Refused uses: a forged value, a handle of another process, a closed handle, a stale value whose slot was reused (generation mismatch), a handle of the wrong object type, and a right the handle lacks. Closing twice refuses the second close. Transfer to another process, when it exists, is an explicit operation that leaves exactly the rights it grants. |
| M10 | Fault containment | A user-mode page fault, protection fault, invalid opcode, divide error, alignment or other exception attributable to a process terminates that process (or delivers it a defined user fault, if #37 chooses that) with a recorded cause, faulting address and instruction address. It never enters the compatibility debugger, never halts the machine and never affects a peer. |
| M11 | Kernel and peer liveness | After any M04 to M10 refusal or termination, the kernel keeps scheduling, interrupts keep arriving, and a designated peer continues to make observable progress within a bounded interval. |
| M12 | Cleanup | Terminating a process releases, within a bounded interval, its address space, page frames, page tables, kernel stacks, handle table and the references its handles held. Objects shared with a peer survive with the peer's references intact. Repeating create, fault and exit does not grow kernel memory without bound. |
| M13 | Profile separation | The compatibility profile keeps S04 to S08 behaviour and its tests unchanged. No legacy HolyC code runs in the modern profile's protected domain (S02). |

## Proposed limits

All limits are unmeasured proposals. Each exists only because a requirement must be enforceable and a fixture must probe it. #37 or the implementing change records the chosen value, with its measurement, before a fixture uses it.

| Symbol | Bounds | Enforced by | Probe |
|---|---|---|---|
| `L_copy` | Largest single user buffer one call copies | M05, M06, M07 | `L_copy - 1`, `L_copy`, `L_copy + 1` |
| `L_vec` | Most buffers or handles one call accepts | M04, M08, M09 | same three points |
| `L_handles` | Handles one process holds | M09, M12 | fill to the limit, one more refused; close one, open one succeeds |
| `T_peer` | Peer progress interval after a culprit event | M11 | peer heartbeat gap measured across every fixture |
| `T_cleanup` | Time from termination to release of M12 resources | M12 | resource counters sampled before, after and at `T_cleanup` |
| `N_cycle` | Create, fault and exit repetitions for leak detection | M12 | counters equal at cycle 1 and cycle `N_cycle` |

Arithmetic used by the fixtures, with 4 KiB pages: a buffer at `page_end - 1` of length 2 touches two pages, so it needs two checks. A buffer with `base = 2^64 - 1` and `len = 2` wraps to 1 and must refuse under M05 even though both raw endpoints look small or large.

## Fixture oracles

Every fixture runs two modern processes, the culprit C and the peer P, in a QEMU VM with the modern profile. P owns a sentinel page holding a known 4 KiB pattern and emits a heartbeat. The kernel exposes a sentinel region the culprit can name but must not reach. Common oracle for every fixture: the expected refusal or termination cause for C, P's sentinel bytes and kernel sentinel unchanged, P's heartbeat gap at most `T_peer`, no machine halt or debugger entry, and M12 counters back to baseline after C exits.

| ID | Action by C | Specific oracle | Covers |
|---|---|---|---|
| F01 | Read, write and execute P's sentinel address and every listed kernel region (M02) | Each access terminates C with a page or protection fault at the named address | M01, M02, M10 |
| F02 | Call with each invalid selector class of M04, including the first value past the last assigned one | Identical refusal; no argument read (argument registers point at unmapped memory and cause no fault) | M04 |
| F03 | Pass `(base, len)` that overflows, is non-canonical, spans the user/kernel boundary, or points into kernel memory | Refusal; no kernel fault; kernel sentinel unchanged | M05 |
| F04 | Pass an input buffer on an unmapped page, a guard page, and straddling from mapped into unmapped | Refusal; for the straddle, no byte of the mapped part reaches the kernel object | M06, M07 |
| F05 | Pass a read-only page as an output buffer, and an execute-only or write-only page as input where #37's model allows such pages | Refusal; read-only page bytes unchanged | M06 |
| F06 | Unmap or reprotect a buffer from a second thread while a long copy is running | Refusal or completed copy of the validated range only; no kernel fault, no held lock (a following call succeeds) | M07, M11 |
| F07 | Rewrite a validated length, pointer or handle from a second thread during the call | The kernel acts on the first fetched value only; no write past the validated range | M08 |
| F08 | Use a forged handle, P's handle value, a closed handle, a reused-slot handle, a wrong-type handle and a handle without the needed right; close twice | Each refused; P's object and its state unchanged; second close refused | M09 |
| F09 | Fill handles to `L_handles`, exceed it, then exit without closing | Overflow refused; after exit, every referenced object's count drops by C's references only | M09, M12 |
| F10 | Execute a null dereference, privileged instruction, invalid opcode, divide by zero and a stack overflow into a guard page | C terminated with recorded cause and addresses; no debugger, no halt | M10, M11 |
| F11 | Spin without yielding, with and without interrupts it could try to disable | P's heartbeat continues within `T_peer`; C is terminable by the controller | M11 (preemption itself is #39) |
| F12 | Repeat F01, F03, F08 and F10 `N_cycle` times | Kernel memory, frame, page-table and handle counters equal at first and last cycle | M12 |
| F13 | Boot the compatibility profile and run its existing gates | Gate results equal those on `main`; no protected-profile code path runs | M13 |

Evidence each fixture records: the run directory from `run_kernel.py`, the culprit's termination record (cause, faulting address, instruction address), P's heartbeat timestamps, sentinel hashes before and after, and the M12 counters. A fixture that cannot run because its dependency is missing is recorded as not run, never as passed.

## Integration prerequisites

Implementation of #38 resumes only when all of the following are true. Each is checked against merged `main`, not an open pull request.

1. #37 (`AD6-profile`) is merged and states: the privilege mechanism and kernel-mapping policy (M02, M03), the syscall entry and number space (M04), the handle model and rights (M09), the termination-versus-user-fault choice (M10), and the test entry points it assigns to this issue.
2. #36 (AD5) is merged with a selected application ABI, so F01 to F12 have a buildable culprit and peer. Until then a hand-written test program per fixture is the only option, and it must not become an ABI.
3. A peer heartbeat and termination record reach the host. AD2 guest event emission is not implemented; until it is, fixtures must use a mechanism #37 or AD2 accepts, not ad-hoc serial text.
4. F11 depends on #39 (`AD6-sched`) preemption. Without it, F11 is not run, and M11 is checked only for the non-spinning fixtures.
5. Values for every symbol in "Proposed limits", with how each was measured.
6. VM access: #19 holds the VM lease on 2026-12-08. No fixture is booted by this slice.

At that checkpoint: rebase on `main`, replace semantic names here with #37's interface names, mark each M and F row implemented or deferred, and add the fixtures to "Commands" in `CLAUDE.md`.

## Validation of this document

Docs-only change. Checked: `git diff --check`, LF line endings and UTF-8, relative links resolve to existing files and anchors, every cited source path and line range was read at the stated lines (originals in the main checkout's `extracted/TempleOS/`), M and F IDs are unique and every F row cites existing M IDs, and the page-straddle and overflow arithmetic above. No cargo build, test or VM run was performed or needed.
