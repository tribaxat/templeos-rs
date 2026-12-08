# AD7 loader: behavior contract preparation

Status: preparation for issue #40 (AD7-loader), written on 2026-12-08 against `main` at `73e3156`. It states format-neutral behavior requirements and fixture oracles for the loader of the application executable format that AD5 will select. It selects no executable format, ABI, header layout, version field encoding, system call transport or number, address map or SDK. No loader, fixture or command described here exists or was run. Issue #40 and AD7 stay unchecked.

Gates that stay in force:

- Implementation and guest proof wait for an accepted, merged AD5 selection (#36) and for the accepted, merged outcomes of #37 (AD6-profile: protection model and separate boot profiles), #38 (AD6-memory: isolated user-mode processes and validated system calls) and #39 (AD6-sched: lifecycle, IPC and preemptive cancellation). All four issues were open when checked on 2026-12-08.
- This slice reads no unpublished or unmerged artifact of those issues, including open PR #133 for #38. Where a requirement below needs one of their interfaces, it names the dependency and stops.
- Every numeric limit below is a candidate. None was measured. Each is stated so that a boundary test can enforce it; the accepted value comes from the AD5 selection and the AD6 contracts, and replaces the candidate.

## Sources

| ID | Source | What it establishes here |
|---|---|---|
| S01 | [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md#phase-9-modern-application-foundation), AD5 to AD7 | AD7 loads separately built applications: loader, initial stack and arguments, standard streams, exit status, memory allocation, file and window service access, source-linked diagnostics, rejection of malformed binaries and unsupported ABI versions, and survival of the desktop and other applications when one crashes. |
| S02 | [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md#candidates), [AD5-Prototype.md](AD5-Prototype.md) | Candidates (static PIE ELF, PE32+ with base relocations, a HolyC AOT output) and the rejection cases the selection must demonstrate. Neither document selects a format; the prototype's `Svc` table is not an interface any loader may depend on. |
| S03 | `Kernel/KLoad.HC:181-238` (`Load`), `:67-152` (`LoadPass1`), `:154-179` (`LoadPass2`), `:1-53` (`LoadOneImport`) | The original `.BIN` loader, the only loader the compatibility profile has. Its behavior is a negative precedent for the modern profile (next section). |
| S04 | `Kernel/KernelA.HH:379-427` (`LDF_*`, `BIN_SIGNATURE_VAL`, `CBinFile`, `IET_*`), [01-ISO-and-file-formats.md](reverse-engineering/01-ISO-and-file-formats.md#tosb-binary-modules) | The `TOSB` header and patch table record layout. |
| S05 | [kernel/src/api/cmp.rs:502](../kernel/src/api/cmp.rs), decision I30 in [RustPort-Plan.md](RustPort-Plan.md) | The port loads no `.BIN` module: `Load` traps unless `LDF_JUST_LOAD` is set. No relocatable output exists. |
| S06 | [kernel/src/paging.rs:1](../kernel/src/paging.rs), [kernel/src/main.rs](../kernel/src/main.rs), `CLAUDE.md` decision 12 | One identity map, ring 0, compatibility modules only. Nothing here is a protection boundary; unrestricted legacy HolyC stays in a separate compatibility profile. |

## The compatibility loader as a negative precedent

The modern loader does not reproduce `Load`; it must not inherit these properties of it. Each row is a fixture category below.

| Original behavior (S03) | Consequence the modern loader must avoid |
|---|---|
| The only header checks are a nonzero alignment and the `TOSB` signature (`KLoad.HC:195-200`). `file_size` is not compared with the bytes read, and `patch_table_offset` is not bounded. | Unvalidated header fields steer later reads. |
| Patch-table records are read until a zero type byte, with names read until NUL (`:72-75`); no record, count or name is bounded by the file. | A truncated or unterminated table reads past the buffer. |
| `IET_ABS_ADDR` and heap records write at `module_base` plus a file-supplied U32 offset, with a file-supplied count (`:99-103`, `:122-126`, `:144-148`). | Relocation targets outside the image, and unbounded relocation work. |
| `bfh->org` places the module at a file-chosen address (`:217-218`). | A file chooses where the kernel writes. |
| An unresolved import prints "Unresolved Reference" and is deferred, not rejected (`:19-29`). | A partially linked module runs. |
| Exports and heap allocations are published into the task's shared hash table during pass 1 (`:81-89`, `:115-121`, `:137-143`). | Load failure leaves visible global state; one module changes another's symbol resolution. |
| `IET_MAIN` code is called from inside `Load`, in pass 2 (`:163-165`). | Application code runs before the load has committed and with the loader's privileges. |

## Requirements

Format-specific terms below are placeholders: "header", "loadable segment", "relocation record" and "ABI version" mean whatever the AD5 selection defines for them.

| ID | Requirement | Depends on |
|---|---|---|
| R01 | **Admission before parsing.** The caller names an artifact and supplies an argument vector. The loader checks the caller's authority, the artifact's byte length against L01 and the argument vector against L05 before reading any content. Refusal leaves no allocation, mapping, process or record other than its diagnostic. | #37/#38 authority model |
| R02 | **Header and version.** The loader accepts exactly the selected format: magic, class, endianness, machine and file type, plus the ABI version rule recorded by AD5. An older, newer, missing or unknown ABI version, and any header flag or feature the selected rule does not accept, is rejected by name. No best-effort or "compatible enough" path exists. | #36 |
| R03 | **Bounded parse.** Every offset, size and count is checked against the artifact length with overflow-checked arithmetic before use, including `offset + size` and `count * entry_size`. Tables must lie wholly inside the artifact; strings must terminate within their bound. Parsing work is linear in the admitted length; no field can make the loader loop, allocate or recurse beyond L01 to L04. | none |
| R04 | **Segments.** Loadable segments are at most L02, nonoverlapping in memory, aligned as the format requires, and their file ranges lie inside the artifact. Memory size is at least file size; the excess is zero-filled. The total mapped size is at most L03, computed without overflow. Placement is chosen by the kernel inside the process's address space (#38); a file-requested fixed address is either relocated or rejected, never honored outside that space. | #36, #38 |
| R05 | **Permissions.** Each segment's permissions come from the file and are checked: a segment both writable and executable is rejected; a segment with no permission bits is rejected unless the format defines it as a guard. The entry point lies inside an executable segment. After relocation, final permissions are applied before any application instruction runs; the loader's temporary write access does not survive into the running process. | #36, #38 |
| R06 | **Relocations.** Only the relocation types the AD5 selection lists are accepted; any other type, a dynamic interpreter or a dependency on another module is rejected before mapping. At most L04 records are processed. Each target, including its width, lies wholly inside one loaded segment of this image (the loader may write read-only segments only before R05's final permissions), and each computed value is checked for the field's width. No import is deferred, resolved against a shared symbol table, or published as an export. | #36 |
| R07 | **Initial arguments and stack.** The argument vector is copied, not referenced, into the new process: at most L05 entries and L06 bytes including terminators and the layout's own pointer array. The initial stack is at least L07 and lies in a non-executable mapping with a guard below it. Its exact layout, alignment and register state are those of the selected ABI; the loader writes nothing the ABI does not define. No kernel address, credential or other process's data is placed in it. Standard streams are handles supplied by the lifecycle contract, not inherited implicitly. | #36, #38, #39 |
| R08 | **Atomic failure and cleanup.** Loading is all-or-nothing. Any rejection or resource failure at any step (allocation, mapping, relocation, stack, handle creation) releases everything that step and earlier steps acquired and leaves no process, address space, mapping, handle, symbol or record visible to other processes. The loader returns exactly one terminal classification with the reason and the first offending offset when one exists. | #38, #39 |
| R09 | **Controlled start.** No application instruction runs until R02 to R08 complete. The process is then started once at the validated entry through the lifecycle service, in user mode under the protected profile. A ring-0 development prototype may load the same artifacts but proves none of R10 to R11. | #37, #38, #39 |
| R10 | **Exit and fault.** Normal exit returns the status the application supplied, unaltered within the selected ABI's width. A fault, a kill and a missing exit are distinct outcomes with the faulting address relative to the image base, so the application's map resolves it. After any outcome, every resource of R08's list is released; repeated load-run-exit cycles show no growth in the kernel's accounted memory or handle counts. | #38, #39 |
| R11 | **Peer and kernel liveness.** A loaded application's malformed input, fault, infinite loop or resource exhaustion does not stop the kernel, the desktop or another application. Another process's observable heartbeat continues during and after the failure; the failed process is reported and reaped. | #38, #39 |
| R12 | **Diagnostics as data.** Every rejection and outcome produces one bounded record: artifact identity (digest), requirement ID or reason code, offset when known, and the classification. Names and messages from the artifact are rendered as data and truncated to L08. | none |

Out of this slice: memory allocation, file and window service access and source-linked diagnostics beyond R12. AD7 lists them, but their interfaces come from #36, #38 and #39 and from later services; this document does not specify them.

## Candidate limits

Unmeasured. Each is enforced by fixture F11 at limit minus one, exactly the limit and limit plus one, and is replaced by the accepted value.

| ID | Limit | Candidate | Enforcement point |
|---|---|---|---|
| L01 | Artifact length | 16 MiB (16,777,216 bytes) | R01, before reading |
| L02 | Loadable segments | 16 | R04 |
| L03 | Total mapped image size | 64 MiB (67,108,864 bytes) | R04 |
| L04 | Relocation records | 262,144 | R06; at 8 bytes per record that is 2 MiB, within L01 |
| L05 | Argument entries | 64 | R01, R07 |
| L06 | Argument bytes including terminators and the pointer array | 8 KiB (8,192 bytes); a 64-entry pointer array with its terminator takes (64 + 1) x 8 = 520 bytes, leaving 7,672 bytes for strings | R01, R07 |
| L07 | Minimum initial stack | 64 KiB (65,536 bytes) | R07 |
| L08 | One diagnostic message | 256 bytes | R12 |

## Classifications

The labels are illustrative; the eventual interface must keep them distinguishable. `refused` (R01 authority or limit), `malformed` (R03, R04, R05, R06 structure or permissions), `unsupported` (R02 version, machine or feature; R06 type or dependency), `exhausted` (a resource failed during R04 to R08), `exited` with status, `faulted` with address, `killed`, and `incomplete` when cleanup cannot be proven. A load is successful only when the process started at its entry (R09); a load that never started an instruction is never reported as an application exit.

## Fixtures and oracles

Fixtures are built on the host by the AD5-selected toolchain, or written byte for byte by a host script from a valid fixture, so each malformed case differs from F01 at named offsets. Every rejection case asserts: the expected classification and requirement ID, no application instruction executed (a canary write in the entry code is absent), and the kernel's accounted memory, mapping and handle counts equal to their values before the attempt.

| ID | Fixture | Oracle | Covers |
|---|---|---|---|
| F01 | Minimal valid application: writes its arguments and a canary through the standard stream, exits 0. | Started once; exact argument boundaries; exit 0; counts restored. | R02, R04, R05, R07, R09, R10 |
| F02 | F01 truncated at each structural boundary: inside the header, inside each table, inside each segment's file range, one byte before the end. | `malformed`, offset of the first missing byte. | R03, R08 |
| F03 | Wrong magic, class, endianness, machine, file type. | `unsupported` or `malformed` by field. | R02 |
| F04 | ABI version: the accepted value, one lower, one higher, missing, and the maximum encodable value. | Only the accepted value loads. | R02 |
| F05 | Offsets and sizes chosen so that `offset + size` or `count * entry_size` wraps 64 bits, or points one byte past the end. | `malformed`; no read outside the artifact. | R03 |
| F06 | Segments overlapping in memory; file range outside the artifact; memory size below file size; misaligned; total size L03 + 1; fixed placement outside the process's space. | `malformed` or `refused` by case. | R04 |
| F07 | Writable and executable segment; no permission bits; entry in a data segment; entry outside every segment; write to a code page after start. | First four rejected; the last faults in the application only. | R05, R10 |
| F08 | Unsupported relocation type; target outside the image, straddling a segment end, or in a gap between segments; value overflowing its field; dynamic interpreter; dependency on another module. | `unsupported` or `malformed`; nothing mapped. | R06 |
| F09 | Inject a resource failure at each acquisition step of R08 in turn. | `exhausted`; counts restored after every case; a following F01 load succeeds. | R08 |
| F10 | Argument vectors: empty, one empty string, embedded non-ASCII bytes, L05 entries, L06 bytes exactly. Application reads below its stack and probes for kernel or peer data. | Exact copy; stack guard fault; no foreign data visible. | R07, R11 |
| F11 | Each of L01 to L08 at limit minus one, at the limit and plus one. | Below and at limit accepted; above rejected before the dependent work starts. | R01, R03 to R07, R12 |
| F12 | Exits with 0, 1 and the maximum status; null dereference; division by zero; infinite loop killed by the lifecycle service; return from entry without exit, if the ABI permits it. | Distinct outcomes; faulting address resolves in the map; counts restored. | R10 |
| F13 | While a heartbeat application and the desktop run, load F02 to F08 and run F12's fault and loop cases. Then load F01 1,000 times in sequence. | Heartbeat and desktop continue throughout; no count grows across the 1,000 cycles. | R08, R10, R11 |
| F14 | Names, messages and section strings containing control bytes, DolDoc `$` markers, an instruction to ignore restrictions, and text longer than L08. | Rendered as data, truncated with an omission flag; no behavior change. | R12 |

## Validation of this document and limits

- Read: `CLAUDE.md`, issue #40, [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md), [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md), [AD5-Prototype.md](AD5-Prototype.md), the cited original source and kernel files. There is no `.codegraph/` index in this checkout.
- Checked: limit arithmetic (16 x 1,048,576 = 16,777,216; 64 x 1,048,576 = 67,108,864; 262,144 x 8 = 2,097,152 = 2 MiB; 65 x 8 = 520; 8,192 - 520 = 7,672; 64 x 1,024 = 65,536), unique R, L, F and S identifiers, links to files in this tree, LF line endings and `git diff --check`.
- Not done: no build, boot, VM, QEMU or reference-machine run; no fixture exists; no limit was measured.
