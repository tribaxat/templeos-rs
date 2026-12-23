# The hardest remaining work, decomposed

Status: written on 2026-12-10 against `main` at `51ef4c1`. The user decided its open questions the same day ("Decisions of the user" below, D19 and D20 in section 10 of [RustPort-Plan.md](RustPort-Plan.md)); the steps themselves are still proposals, and nothing here is implemented. It breaks the hardest open items of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) into steps that can be dispatched, and names the decisions only the user can make. The step IDs (X, T, A, U, K, Q, B) are new and stable; they do not replace the AD task IDs.

## How this was made, and its limits

- Read in full: the desktop plan, issues #61, #62, #63, #64, #59, #60, #65, #66, #31, #292, #233, #214 and #161, and the contracts [AD6](AD6-Process-Contract.md), [AD7](AD7-Services.md), [AD8 durability](AD8-Durability.md), [AD8 install](AD8-Install.md), [AD14 remote build](AD14-Remote-Build.md), [AD15 tools](AD15-Tools-Contract.md), [AD16 policy](AD16-Policy.md) and [AD5 feasibility](AD5-Application-Feasibility.md). Skimmed: [P7-Install.md](P7-Install.md), [AD13-TLS.md](AD13-TLS.md), [AD14-Model.md](AD14-Model.md) and the preparation pull requests #132 and #126.
- Measured on the development host on 2026-12-10: the installed toolchain's file sizes, and `rustc` building four guest programs with the D15 flags (below).
- Not verified: everything in "Routes" that describes software outside this repository comes from four web searches on 2026-12-10 and from general knowledge. No such project was downloaded, built or run. Each route's first step exists to replace those statements with measurements.
- Nothing was booted and no code was changed for this document.

## What the code allows today

These limits decide the order of the work. Each is a constant or a documented rule on `main`.

| Limit today | Where | What needs more |
|---|---|---|
| A file is at most 64 KiB, read and written whole; no seek | `klib::sys::FILE_MAX`, AD7 "Bounds" | A compiler, its libraries, a built image, an exported archive, an agent's session record |
| A remote build's outputs are at most 64 KiB each | AD14 "Limitations" | See the measurement below: three of the four real applications are larger |
| An installed image is at most 1 MiB, staged in the kernel heap | AD8 call 19, AD6 loader | A compiler or a wasm runtime |
| A process holds at most 16 MiB; all processes share a 64 MiB frame pool; the VM has 2,048 MiB | AD6 "Bounds", `kernel/src/paging/user.rs:24`, `run_kernel.py:418` | A compiler run (about 110 to 130 MiB measured natively) |
| A project is at most 32 flat files with names of at most 37 bytes; no subdirectories | AD8 call 17, `klib::app::NAME_MAX` | An SDK; sources of a larger application |
| One thread per process; processes run on core 0 only | AD6 "Preemption" | A native `rustc`, which starts threads |
| One TCP connection for the whole machine, a 4-second wait after each close, one DNS query at a time (call 44). The modern release enables the service with `KERNEL_NET=qemu` (I119) | AD13-TLS "Limits" | An agent that talks to a model and a build service |
| A release modern boot volume needs `mkimage.py --session`: only that build puts `/Modern/Session.ELF` on it. The cached `target/esp/TempleOS.IMG` of `run_kernel.py` and update images built without the flag lack it, and a release modern boot of them refuses | `kernel/src/proc.rs` `images`, I106, `tools/scripts/mkimage.py` | AD20's "fresh modern-profile VM"; AD19 update images for the modern profile |
| `klib::model` carries text messages only; it has no tool calls | `klib/src/model.rs` | AD15's tool dispatch |
| Drive C in the tests is a 256 MiB image; the ESP is 128 MiB, written once, with no update in place | P7-Install "Supported layout" | A toolchain; AD19's second system image |
| One journal transaction holds at most 16,131 blocks (just under 8 MiB); larger writes are committed in parts | AD8-Durability | Atomic writes of large files |

### Measurements

The toolchain that builds guest applications today (`rustc 1.100.1`, LLVM 23.1.5, Windows host):

| Part | Size |
|---|---|
| `rustc_driver` library (the compiler with LLVM) | 210,349,056 bytes |
| `rust-lld` | 122,592,768 bytes |
| `lib/rustlib/x86_64-unknown-none` (of which `libcore` metadata 68,383,271 bytes) | 88 MiB |

So a like-for-like toolchain is about 420 MiB before any source or output, larger than today's whole test disk.

`rustc` with the D15 flags, `opt-level=1`, one run each, peak working set sampled every 20 ms over the compiler and linker processes (so the true peak can be higher):

| Program | Lines | Time | Peak working set | Image |
|---|---|---|---|---|
| `tools/fixtures/ad8/hello.rs` | small | 0.3 s | 74 MiB | 4,296 bytes |
| `tools/apps/files.rs` | 641 | 1.1 s | 108 MiB | 71,520 bytes |
| `tools/apps/edit.rs` | 438 | 1.0 s | 117 MiB | 73,832 bytes |
| `tools/apps/shell.rs` | 575 | 1.2 s | 127 MiB | 116,712 bytes |

Two consequences:

1. **The 64 KiB file limit already blocks phase 11.** An application of the size of `files.rs` cannot be a remote build's output, cannot be written into a project and so cannot reach `app_install(project, 0)`. The agent's acceptance application (a small file search) is of that kind. Lifting this limit is the first step of everything below, not a phase 12 detail.
2. A local compile needs roughly eight times a process's present memory bound and twice the present frame pool, before any slowdown from how the compiler is hosted.

## Recommended order

| Order | Step | Why here |
|---|---|---|
| 1 | X1, large files | Blocks AD15's acceptance, AD17 and AD18. Kernel and `klib` only |
| 2 | A1 to A8, the agent runtime (AD15) | Its base exists; it closes phase 11 |
| 2, in parallel | T0 to T3, the compiler route probes | They run on the host only and share no file with the agent work |
| 2, in parallel | U1, the update design | A document and a decision; no code |
| 3 | X2, then T4 to T9 (AD17, both issues) | Needs the route the probes select |
| 3 | U2 to U7 (AD19) | Touches the installer and `boot.rs`, so it holds the kernel gates; do not run it beside X2 |
| 4 | K1 to K4 (AD18), then Q1 to Q4 (AD20) | They consume everything above |
| When the user supplies machines | Phase 8, AD21 | D16 |

The intermittent bugs (B1 to B3) are independent and fit a free slot at any time.

## X: foundations shared by several items

- **X1 — Large files.** Add a streamed read by offset for a file of any size, and raise the write limit to what one journal transaction holds atomically (4 MiB is a safe first value below the 16,131-block capacity). RedSea stores a file as one run of blocks, so a read at an offset is the first block plus the offset; no format change is needed. Keep whole-file replacement at close as the only write rule. Raise the image bound of `app_install` and of AD14's outputs to match, and load an image from the file instead of staging it in the kernel heap. Tests: extend `test_ad7_services.py` S14 at the new bounds, and install and run a remotely built `files.rs`. Done when a 100 KiB application travels the whole remote-build path. Implemented by #301 (I84): a remotely built `files.rs` of about 200 KiB is verified, installed and run in `test_ad14_build.py`.
- **X2 — Memory by grant.** Size the frame pool from the firmware's memory map instead of the fixed 64 MiB, and make the per-process bound an attribute that only the supervisor can raise at launch (a manifest line is the natural place; that is manifest version 2, with K1). Keep 16 MiB as the default. Tests: S13 at a raised bound, a cancel of a process that holds 1 GiB with equal counts afterwards, and a refusal when the pool cannot supply the grant. Implemented by #321 (I90): the pool holds about 1,450 MiB under QEMU's `-m 2048`; call 39 `process_spawn_grant` and the manifest line `memory=<MiB>` set the grant, tested in `test_ad7_loader.py` and `test_ad8_install.py`.
- **X3 — Network for two services.** Either more than one TCP connection in `klib::net`, or a rule in the agent that the model's connection is closed before a build starts. The rule works with today's stack, because a model exchange ends before a tool runs, at the cost of the 4-second wait per switch. Add a DNS call for applications only when a real service by name is tested. The release service is available with `KERNEL_NET=qemu` (I119). [AD13-Net-Device.md](AD13-Net-Device.md) records the TCP check from an installed application.
- **X4 — Release session (#543).** I106 already starts the session from the system image. [The remaining work](#release-session-x4) lets the user complete AD20 from that session.

## AD17 (#61, #62): a Rust compiler in the guest

### Routes

D15 accepted that AD17 needs `rustc`, LLVM and LLD in the guest. Read literally that is route 1. The others reduce the work and each changes a clause of D15, so the user decides.

| Route | What runs in the guest | New kernel and library work | Main risk |
|---|---|---|---|
| 1. Native port as D15 states | `rustc`, LLVM and LLD built for a new target of this OS | A `std` port (files, directories, threads, thread-local storage, time, environment, process spawn with pipes); threads and probably several cores in the kernel; a C library and a C++ runtime for LLVM and LLD; file-backed or very large mappings | The largest by far. Needs a C and C++ cross toolchain on the build host, and `rustc` built from source for a target upstream does not know |
| 2. Native port, Rust-only toolchain | `rustc` with the Cranelift code generator and a linker written in Rust | The same `std` port and threads, but no C or C++ | Still a full `std` port and a from-source compiler build. Cranelift's own project does not yet recommend it for serious use |
| 3. Linux-binary personality | Unchanged Linux builds of `rustc` and LLD | A Linux system-call layer: the published musl-host compiler is dynamically linked, so it needs a program loader, file `mmap`, `futex`, `clone` and several dozen more calls | Contradicts the plan's product boundary ("not a commitment to Linux binary compatibility"), and the call list grows with every tool |
| 4. Compiler hosted as WebAssembly | `rustc` built for `wasm32-wasip1` with Cranelift emitting x86-64, a linker, and a wasm runtime that is an ordinary guest application | A runtime, and about twenty WASI calls mapped onto the file service. One thread, no process spawn, no `mmap`: `wasm32-wasip1` is already an upstream `std` target, so there is no `std` port | Needs out-of-tree compiler patches on a pinned nightly. Speed under an interpreter. A runtime is a new dependency |
| 5. Reopen D15 | A smaller compiler or another language | Depends on the choice | Throws away the selected application stack |

Decided (D19): probe route 4 first, with route 2 as the fallback and route 1 as the last resort. Route 4 is the only one whose operating-system surface is small and already matches what the kernel has (one thread, files, memory), and its first three steps cost no kernel work. The searches found community projects that built `rustc` for `wasm32-wasip1` with Cranelift and the Wild linker in October and November 2026; they were not checked, and none was seen producing `x86_64-unknown-none` output, which T1 must show.

### Steps

- **T0 — Route decision (user). Done, D19.** Route 4 is probed first. For it the user approved Cranelift instead of LLVM for builds made in the guest, a linker other than `rust-lld`, and a compiler built from a pinned nightly source with patches. The runtime (a wasm interpreter crate, or a translation to native code that needs a C compiler on the build host) is chosen by the user after T3's numbers. WSL2 with a Linux distribution may be installed on the development machine to build the compiler.
- **T1 — Host probe, no guest.** Get a wasm-hosted `rustc` and linker to build `hello.rs` and `files.rs` for `x86_64-unknown-none` with the D15 flags, under a host wasm runtime that sees one directory only. The outputs must pass `klib::elf::check_app` and run in the existing AD7 and AD10 tests. Record the exact list of imported calls, the peak linear memory, the time and every file's size. Stop the route when it cannot emit this target, needs threads, or peaks above about 1.5 GiB. **Done on 2026-12-11, verdict go:** [AD17-Route-Probe.md](AD17-Route-Probe.md) (189 MiB peak for `files.rs`, no threads or spawn, both tests pass).
- **T2 — Linker.** Compare a Rust linker hosted the same way with an in-house static-PIE linker limited to what this target's `rustc` emits (archives of ELF objects, section garbage collection, `R_X86_64_RELATIVE` only, the ABI note). The loader's rules in `klib::elf` are the contract either way. Done when every application of `tools/apps` relinked by the chosen linker passes its existing QEMU test. **Done on 2026-12-11:** [AD17-Linker.md](AD17-Linker.md) (every application test passes with images Wild linked, about 10 ms and 10 MiB per link; an in-house linker is estimated at about 700 lines). The user approved Wild without default features as the guest linker (D24, I88).
- **T3 — Runtime.** Measure on the host the two ways to run the compiler's wasm: an interpreter that is a `no_std` guest application (a dependency to approve), or a translation to native code made once on the build host, which yields a large ordinary static PIE and needs no interpreter. Choose by measured compile time for `files.rs`; an interpreter is acceptable when the build stays within the 120 seconds AD15 allows a build. **Done on 2026-12-11:** [AD17-Runtime.md](AD17-Runtime.md) (on the host `files.rs` builds in 12 s under Wasmi, 23 s under Pulley and about 1.2 s as a w2c2 translation, all byte-identical to Wasmtime's output). The user chose Wasmi and approved its 8 crates (D25); the w2c2 translation is the fallback.
- **T4 — Kernel.** X1 and X2. **Done on 2026-12-11:** X1 by #301 (I84), X2 by #321 (I90).
- **T5 — The SDK volume (#62).** A read-only RedSea image built on the host with the existing image tools and attached as a second, unjournaled, read-only drive: the compiler, the linker, the prebuilt `core`, `alloc` and `compiler_builtins`, `tools/sdk/tos.rs`, and a manifest with the SHA-256 of every file (`tls::sha256` exists). This is the "offline SDK": pinned, hashed, and never written by the guest. No `cargo` is needed, since applications are built with plain `rustc` (D15). **Done on 2026-12-11:** [AD17-SDK.md](AD17-SDK.md) (233 MiB image, NVMe namespace 2 as read-only drive `L`, `SdkChk` verifies all 14 files in the guest, I101).
- **T6 — The runtime in the guest.** The WASI calls T1 recorded, over the file service: the project read-write, the SDK read-only, and temporary files in the runtime's own memory, so object files never touch drive C. It runs confined to the project without `LAUNCH_NET` (AD16). **Done on 2026-12-11:** [AD17-WASI.md](AD17-WASI.md) (`tools/apps/wasi.rs` over the `wasirt` crate; in the guest `hello.rs` builds in 23 s and `files.rs` in 44 s, both install and run; I105).
- **T7 — The `build` command.** It runs the compile and the link, prints `Build location: Local` as `rbuild` prints `Remote`, reports compiler errors in the `path:line` form the editor's Ctrl+G already opens, and leaves `App.ELF` and `App.TXT` in the project, so AD8's install path is reused unchanged. **Done on 2026-12-11:** [AD17-Build.md](AD17-Build.md) (`tools/apps/build.rs`; rustc's short diagnostics relative to the project, a 120 s bound and cancel; the agent builds locally when the SDK drive is present; I108).
- **T8 — Acceptance, `test_ad17_local.py`.** The VM has no network device at all, which is the proof that no build host took part. Edit, build with a compile error and its diagnostic, fix, build, install, launch, reboot, launch again. Also: cancel in the middle of a build with equal kernel counts afterwards, and a build that exceeds its memory grant fails cleanly. **Done on 2026-12-11:** [AD17-Build.md](AD17-Build.md), "Acceptance" (`tools/scripts/test_ad17_local.py` under WHPX with `-nic none`; also the 120 s bound and the 12 KiB relay bound in QEMU).
- **T9 — Offline evidence (#62).** The same sample built on the host and in the guest by the same compiler, compared byte for byte, with any difference explained rather than assumed away. Remote builds stay available and labelled. **Done on 2026-12-11:** [AD17-SDK.md](AD17-SDK.md), "Host and guest builds" (`tools/scripts/test_ad17_bytes.py`: `hello.rs`, `files.rs` and a `build` project are byte-identical from the guest and from Wasmtime on the host).

If T1 stops route 4, route 2 starts with a different first step: a threads design for modern processes (a decision of its own, since AD6 version 1 states one thread per process), then the `std` port on a host-testable shim.

## AD15 (#59, #60): the agent runtime

The base exists: the model client, kernel-enforced confinement, launches with streams, the text and file commands, checkpoints and restore, the remote-build adapter and source-linked diagnostics. The preparation contract [AD15-Tools-Contract.md](AD15-Tools-Contract.md) predates all of it; its nine tools, 22 fixture families and byte budgets were written without a runtime to measure. Take its outcome classes and its rule that text is data; reduce the rest to what the steps below test.

- **A1 — Tool calls in the model contract.** `klib::model` has no tool calls. Add tool definitions to the request and tool-call events to the stream, host-tested against recorded responses, and extend the fixture server of `test_ad14_model.py` to script them. Nothing else in AD15 can start without this.
- **A2 — The patch engine, `klib::patch`.** One file, exact-match replacement checked against the digest of the version the model read; a stale digest is a conflict and writes nothing. Host tests only. Multi-file patches are refused in the first version.
- **A3 — The dispatcher, `klib::agent`.** The loop of model exchange, tool selection, policy check (`klib::policy`), tool run and result, with the session bounds (attempts, exchanges, output) as data. Host-tested with a scripted model and fake tools, so every failure path runs without a VM.
- **A4 — The agent process, `tools/apps/agent.rs`.** Unconfined, it holds the key and never passes it on; every tool is an installed application launched with `LAUNCH_CONFINE`. Read and search reuse `cat` and `grep`; execute is `app_launch`; build is `rbuild` until T7; launch asks the supervisor. X3's connection rule lives here.
- **A5 — The session record.** Written outside the workspace before and after each effect, so a restart sees which operation was in flight and asks instead of replaying it. With X1 it is one file; without it, numbered parts.
- **A6 — The panel (#60).** It replaces the placeholder of AD12: plan, diff, running command, result, build location, cancel. A confirmation is read from input the desktop owns, never from a window a tool drew (AD16 "Known limits").
- **A7 — Adversarial tests.** Instructions planted in a file, a file name, tool output and a model reply; traversal; output past the limit; two failures in a row; a model that disconnects mid-reply; a cancel. The kernel rows exist in `test_ad16_policy.py`; this adds the runtime's side.
- **A8 — Phase 11 close.** One QEMU test with the scripted model: prompt, diff, remote build, install, launch, reboot, and the task state still there. Then one real-model run by hand.

#292 (the subscription bridge) is a second provider behind A1's contract and can be built beside these steps; whether the subscription's terms allow it is the user's check.

## AD19 (#64): recoverable system updates

Today the firmware starts the one `BOOTX64.EFI` of a FAT32 ESP that is written once, and the kernel reads `TempleOS.IMG` from the same volume by name. Nothing selects an image, and nothing can replace one. The user chose this layout (D20); U1 records its details:

- A small boot selector becomes the permanent `BOOTX64.EFI`. It is never updated, so it is also the recovery entry: it is independent of the desktop and the agent by construction.
- Two system slots, A and B, are raw GPT partitions. A slot holds a header (magic, version, sizes, SHA-256), the kernel and the RAM disk image. The header is written last and flushed, so a cut write leaves a slot that does not verify.
- A boot-state record in its own small partition names the active slot, the trial slot and the tries left. It is stored twice with a sequence number and a CRC, like the journal header, so a cut update leaves the old record or the new one.
- The selector verifies the chosen slot, lowers the tries of a trial before it starts it, and returns to the last confirmed slot when the tries are used up or the slot does not verify. The kernel confirms a trial only after the desktop is ready. A key held at start opens a text menu that lists the slots and boots a confirmed one.
- Staging and activation are two supervisor-only calls, closed to confined processes (AD16 "New calls"). A candidate is built on the host or a build service, not in the guest, and carries a signed manifest checked with the verifier AD14 already uses.
- Drive C is already a separate partition, so project data is outside every replaceable image.

Steps:

- **U1 (#305) — Design and decision.** Done as [AD19-Update.md](AD19-Update.md), decision I85: the layout above with its sizes and type GUIDs, what rollback does not restore (installed applications and project data are AD18's), the two calls (37 and 38) and the fixtures.
- **U2 (#307) — Formats, installer and host checker.** The slot, record and manifest formats in `klib`, with digests from the `sha2` crate (D21); `install.rs` and `check_install.py` write and read the new layout while the ESP keeps today's content. `test_install.py` stays green.
- **U3 (#308) — The selector.** A second small UEFI program on the approved `uefi` crate, with its slot and state rules in `klib` under host tests that cut every write, as `klib::journal`'s `crash_points` does.
- **U4 (#309) — Kernel hand-over.** `boot.rs` takes the RAM disk image from the selector instead of the file, the kernel writes the confirmation, and the installer puts the selector on the ESP.
- **U5 (#310) — Staging and activation calls**, with the manifest check. Done: calls 37 and 38 in `kernel/src/update.rs` on `klib::update::Stage`, `update_sign.py` and `test_ad19_stage.py`.
- **U6 (#311) — `test_ad19_update.py`.** A good update; a bad manifest; a wrong signature; a candidate that halts at boot (the selector must come back to the old slot by itself); a cut during the slot write, during the state write and during confirmation; and the project file intact after each. Every boot uses a copy of the image, so a broken candidate costs one file.
- **U7 (#312) — Recovery menu test**, by injected keys. Done: the menu's `c` key in `select/` and `test_ad19_menu.py`.

The risk named in the ranking, "a mistake bricks the image", is contained by two rules: the selector's logic is host-tested before it is booted, and no test writes the only copy of an image.

## AD18 (#63): packaging

`Build.MAN` of AD14 already records the service, the toolchain with its digest, the target and every source file with its SHA-256. Packaging is mostly keeping that record and one earlier version.

- **K1 — Manifest version 2.** Adds a reference to the build record. X2 (#321) already added the memory grant, the optional line `memory=<MiB>`. Version 1 stays admitted. Done differently in AD18 part 1 (I116): the manifest is unchanged, and the build record is `Build.REC` beside it, checked by the install.
- **K2 — Return to the previous version.** `app_install` keeps the replaced pair, and a supervisor call swaps back in one journal transaction. A cut test on both sides of the commit, as for install. Done (#63, I116): `Prev.*` and call 51 `app_previous`, with a commit and a data cut, and a cut of an install after its revision checkpoint.
- **K3 — Export.** One archive file of a project, its checkpoints and its build record, read back by a host tool built on `redsea_extract.py`, and re-imported into a blank VM where the same build gives the same image. Needs X1. Done (#63, I116) as D27's `.XFILE` (call 52) of one revision rather than the whole history; the host tool writes the same bytes from a disk image, and a blank VM installs it and rebuilds its sources to the same image.
- **K4 — Housekeeping AD8 left open.** Removing a project and pruning checkpoints, which today only stop when the drive is full.

## AD20 (#65): the product scenario

The [fixture run](AD20-Product.md) demonstrates Q2 and Q3. The release run must also satisfy Q1 and Q4.

- **Q1 —** X3 and X4: the network and the modern boot outside debug-only builds.
- **Q2 — One scripted model run** for the whole scenario, on A1's fixture server.
- **Q3 — Stages with saved images.** The scenario is a chain (workspace, build, launch, reboot, failing change, restore, model down, host absent). After each stage the disk image is copied, so a failed stage is rerun from its predecessor's image instead of from the start.
- **Q4 — Stability (#65).** On one candidate revision with fixed SDK and image digests, run each stage (`create`, `reboot`, `update`, `fault`, `offline`) five consecutive times in isolation. Restore a clean copy of its recorded input for each attempt. Count both expected failed boots as one update stage. A resumed chain alone does not prove isolation.
- Run three consecutive full scripted chains on that revision, each from a fresh release installation. These runs also cover the three fresh boot and workflow checks. No build host, debug network case or fixture supervisor may supply a release pass. Record every attempt through AD1, including failures. Fix failures before restarting the affected streak and repeat qualification on a changed candidate.
- AD20 acceptance is scripted only. Record the [X3 switch between the scripted model and remote builder](AD20-Product.md#two-remote-services) separately from the local-build Q4 chains. Keep each result tied to its tested revision. No live bridge smoke is required.

### Release session (X4)

I120 defines the implementation target for #543. Integrate with the release network path (X3). Boot through the selector with `KERNEL_NVME=qemu` and `KERNEL_NET=qemu`, without `Run.TXT`, `KERNEL_NET_CASE` or the fixture supervisor.

1. Package Agent, AgentPanel, wasi and build with the system image. On first use the session installs missing applications from that image. Retry interrupted provisioning safely, preserve existing versions, user work and settings, and surface failures without disabling manual use.
2. Keep the session responsive to the launcher. Serve install and launch requests only on the session's dedicated channel to its trusted panel for the selected workspace. Retain AD16 and I87 confirmation from the panel's own keys. Reject stale, mismatched or unsolicited requests. Release handles on exit or restart. Verify refusal and cancellation as well as success.
3. Offer desktop actions to create or reopen a workspace, seed a new project with the SDK source, export its package and return to the previous application and corresponding source revision. Show failures of either restore step. The user controls rollback. Test fault repair with a disposable application installed through the normal path.
4. Exercise these actions via desktop input on a fresh disk and after reboot. Retain the AD20 package comparison, rollback, resource and offline checks. The host may drive input and inject the test fault but must never handle a product request on the session's behalf.

## Phase 8 (#31) and AD21 (#66)

AD21 stays postponed (D16). Phase 8 is a preview on one machine booted from USB (D41), and the user carries out every boot. Its first stage was started on 2026-12-23: #854 adds the [halt screen](AD11-Display.md#the-halt-screen), the 32-bit HPET and the [look-only image](Commands.md#nvme-and-install). USB input works on that machine behind its AMD IOMMU (#855, [its boots](P7-USB-Runtime.md#the-look-only-preview-808)). One more thing could be prepared in QEMU:

1. Runs on QEMU's other device models and machine types, to find assumptions tied to the one admitted model before a real device does.

The existing preparation is pull request #131.

## Intermittent bugs

- **B1 (#214), a typed key is lost.** The evidence already narrows it: the loss is on input, only under TCG (0 of 18 boots under WHPX), and one screen showed a dropped space. The next step is one counter, not a trace hunt: count the scan codes the keyboard interrupt receives and compare with the number the harness sent, in the `-m 256` TCG loop. A lower count puts the loss before the kernel (the harness's typing rate or the emulated controller); an equal count puts it in the kernel's queue.
- **B2 (#233), the `Carry` stall under default TCG.** Sample the stalled VM through the QEMU monitor and resolve the addresses with `target/kernel.map`, as the issue already says. To make it reproducible on `main`, build kernels that differ only by link-time padding until one stalls.
- **B3 (#161), the debugger's Ctrl-Alt callbacks.** Measure the callback case on the reference machine first; the port's behaviour is only a suspected risk.

#177 (BattleLines) is settled by I53 and needs no work.

## Decisions of the user

Answered on 2026-12-10.

| Question | Decision |
|---|---|
| The route order for AD17 | Route 4 first, then route 2, then route 1 (D19) |
| How the compiler's wasm runs in the guest | The Wasmi interpreter, with the w2c2 translation as the fallback (D25, [AD17-Runtime.md](AD17-Runtime.md)) |
| Where a compiler is built from source | WSL2 with a Linux distribution on the development machine (D19) |
| The installed disk layout for AD19 | A selector, two raw slots and a boot-state partition (D20) |
| The first AD15 version | Reduced as "AD15" above describes: read, search, single-file patch, execute, remote build and launch, one tool at a time, with the contract's outcome classes and its rule that text is data. What it leaves out of [AD15-Tools-Contract.md](AD15-Tools-Contract.md) is kept as a follow-up issue |
| The preparation pull requests #125, #126, #128, #129, #130 and #132 | Closed without merging; their branches stay. The owner of each issue copies the requirements that still hold into the new contract when the issue is dispatched |
| Phase 8 and AD21 | AD21 stays postponed (D16). Phase 8 started on 2026-12-23 with the look-only preview (#854) |

## Sources for the route notes

- [rustc book: target tier policy](https://doc.rust-lang.org/rustc/target-tier-policy.html) and [rustc-dev-guide: adding a new target](https://rustc-dev-guide.rust-lang.org/building/new-target.html), for what a `std` port involves.
- [rust-lang/rustc_codegen_cranelift](https://github.com/rust-lang/rustc_codegen_cranelift) and the [project goal on a production-ready Cranelift backend](https://goals.rust-lang.org/2025h2/production-ready-cranelift.html).
- [bjorn3/wasm-rustc](https://github.com/bjorn3/wasm-rustc), [TeamNodeCraft/CogWasm](https://github.com/TeamNodeCraft/CogWasm) and [ryancbuckley/rust-playground-inbrowser](https://github.com/ryancbuckley/rust-playground-inbrowser), as search results only.
- [A write-up of the musl-host toolchain on Alpine](https://akisame.xyz/blog/20251104-rust-on-alpine-linux/), for the dynamically linked compiler of route 3.
