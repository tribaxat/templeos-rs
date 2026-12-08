# Plan: an agent-first desktop built on the TempleOS port

## Goal and status

Accepted direction on 2026-12-07: expand the existing host-assisted development workflow and build toward an agent operating inside the OS. The desktop should let its user describe an application, inspect the agent's changes, build and test it, launch it, and retain it after reboot. KDE is an inspiration for desktop interaction and presentation. The user's Omarchy reference describes the desired integrated development workflow; this plan does not claim compatibility with either project's implementation.

The kernel and HolyC compiler remain Rust. The language, GUI toolkit and runtime for new tools and applications are selected by demonstrated fit, not a Rust-only or HolyC-only requirement. No new dependency, toolkit, model provider or application ABI is selected by this document.

Current baseline: phases 0 to 4 are complete and phase 5 is underway. Host agents already edit, build and test through the existing repository tools. The guest boots the original Adam desktop, runs on one core, and uses a volatile RAM disk. It does not yet have the modern desktop, protected application runtime, networking, guest agent or native Rust development toolchain described below. All unchecked items are future work.

This extends [RustPort-Plan.md](RustPort-Plan.md), decisions D10 to D14. [Implementation-Plan.md](Implementation-Plan.md) remains the phase index; the stable AD task IDs below are the source of truth for this track's detailed completion status.

## Product boundaries

The modern environment is a new desktop and tool layer over the project's own kernel. It is not a Linux distribution, a KDE port, or a commitment to Linux binary or full POSIX compatibility. UNIX-style command composition is in scope.

Keep the original Adam/HolyC environment as a separately selectable compatibility boot profile initially. Its source, calling conventions and reference tests remain intact. The modern profile may change display, networking and protection assumptions without changing what compatibility tests mean. Do not load unrestricted legacy HolyC code alongside protected modern processes and call that isolation. Simultaneous legacy applications in the modern desktop require a later isolation design; separate boot profiles are the initial boundary.

A useful minimal desktop includes a panel and launcher, terminal, editor, file browser, agent panel, movable and resizable windows, keyboard navigation and readable scalable text. Themes and richer window management follow a functioning development loop. GPU acceleration, local model inference, a browser engine, Wi-Fi, a package ecosystem and broad hardware support are not prerequisites for the first milestone.

## Three levels of development capability

1. **Host-assisted development, already used:** the agent and toolchains run on the development machine and exercise the OS in QEMU. AD1 to AD4 strengthen this workflow.
2. **Guest-native agent with external services:** the UI, conversation orchestration, workspace tools and execution of generated applications run inside the OS. A remote model supplies inference; an explicit build service may supply compilation. The UI states where each build runs. A chat window that merely forwards everything to a host agent does not meet this level.
3. **Guest-native development toolchain:** at least one selected application language can compile and link inside the OS with the build host disconnected. Remote inference is still allowed. Local model inference is a separate future feature.

Level 2 is the first integrated product milestone. Level 3 is required before describing the environment as locally self-hosted for application development; rebuilding the entire OS inside itself is a later goal.

## Dependencies and delivery order

Phases 5 to 8 retain their existing acceptance criteria. Phase 6 adds multicore, phase 7 supplies storage and modern input, and phase 8 validates the compatibility port on physical machines. Modernization can progress in QEMU before phase 8; success of the compatibility profile on hardware does not validate the modern profile.

| Track or phase | Tasks | Prerequisites | Exit evidence |
|---|---|---|---|
| Host workflow extension | AD1 to AD4 | Existing host tools | Reproducible edit, build, boot, test and revert run with a saved evidence bundle |
| 9: modern application foundation | AD5 to AD8 | Host workflow; phase 7 storage for persistence gate | A separately built program loads, runs, faults safely, installs and survives reboot |
| 10: tools and desktop | AD9 to AD12 | Phase 9 contracts; graphics prototypes can start earlier | Usable desktop and command pipeline with an editor and file browser |
| 11: connectivity and native agent | AD13 to AD16 | Phase 9 isolation and storage; phase 10 UI | Agent in the guest reads, edits, builds, tests and launches an application |
| 12: native builds and recovery | AD17 to AD19 | Phase 11; selected toolchain port | Application builds without the build host and a bad update is recoverable |
| 13: integrated release | AD20 to AD21 | Phases 9 to 12 | Repeatable end-to-end acceptance in QEMU, followed by the explicitly supported hardware |

Multicore improves capacity but is not required for desktop prototypes. Phase 7's complete driver scope need not block experiments; a durable storage path is required for installation and reboot acceptance. Networking is new phase 11 work, not an existing phase 7 deliverable.

## Expand host-assisted development

- [x] **AD1 — Record reproducible runs.** Extend the existing scripts rather than introduce a second orchestration framework. Record source revision and dirty diff, toolchain versions, build configuration, QEMU arguments, firmware identity, boot image hash and results. Give each run its own output directory and boot-image copy so simultaneous work cannot replace a running VM's files. Done in `tools/scripts/run_kernel.py`: each boot writes `target/runs/<id>/` with its own `esp/`, firmware variable store, serial log, `kernel.map`, `source.diff` and a `run.json` manifest, and `--replay` boots a recorded run's kernel, image and firmware again with its recorded QEMU arguments and keys after checking their recorded hashes. A failure at any stage is recorded in the manifest. Pruning follows every run, failed or not, skips records without a valid end time, and never removes a run that is still booting; an operating-system file lock, released when its process ends, keeps it from removing a replay's source while that is copied. The test scripts inherit this through `run_kernel.run`; `test_kernel_suite.py` boots its own image instead of replacing the shared cache, but its `target/suite/` output is shared, so one suite runs at a time per checkout. Concurrent builds with different `KERNEL_FAULT` or `KERNEL_TRACE` settings still share `target/x86_64-unknown-uefi` and need separate worktrees. `tools/scripts/test_run_kernel.py` tests retention, replay checks and failure records without booting. The reference machine (`tos_ref.py`) already copied its disk per run and is not recorded.
- [ ] **AD2 — Add a bounded guest test interface.** Reuse serial logging and QEMU control for boot readiness, input injection, screenshots, diagnostics, timeouts and termination. Add structured events where text scraping is ambiguous. If a guest command or transfer channel becomes necessary, limit it to an explicit development profile; it must not become an unauthenticated network shell in release builds. [Development events, structured readiness and host recording](AD2-Guest-Events.md) have [kernel/reference/differential and focused VM evidence](evidence/AD2-2026-12-08.md); fresh review and coordinator completion remain pending.
- [ ] **AD3 — Automate the development loop.** Establish a repeatable recipe: change in a branch, inspect the diff, build, run relevant host tests, boot a disposable VM, exercise the feature, collect evidence and keep or revert. Preserve original reference-machine comparisons for compatibility behavior. Modern behavior gets explicit specifications and tests rather than invented original-TempleOS expectations.
- [ ] **AD4 — Exercise recovery and failures.** Prove that build errors, boot hangs and failed acceptance checks produce actionable diagnostics without overwriting the last working image or unrelated work. Save a sample run containing a successful change and a deliberately failed change with recovery.

Done when AD1 to AD4 can be repeated from their recorded inputs. This expands a workflow already in use; it does not claim that its new automation exists today.

## Phase 9: modern application foundation

- [ ] **AD5 — Select the smallest viable application stack.** Build a host-cross-compiled proof of concept that draws text, handles input, reads a file and exits. Evaluate language/runtime/toolkit candidates against target support, runtime dependencies, size, licensing, debugging, Unicode, accessibility and the feasibility of a later native compiler. Record the selected language, executable format, ABI versioning and dependency policy before broader implementation. A Rust candidate must specify its target, allocation/panic behavior and whether it requires `std`; the UEFI kernel target alone is not an application SDK.
- [ ] **AD6 — Implement protected process services.** Add user-mode execution, separate address spaces, validated syscalls, handles, process lifecycle, IPC, fault containment and cancellation. A CPU-bound application must be interruptible without trusting it to yield; design preemption for modern processes while preserving legacy scheduling in the compatibility profile. A development-only ring-0 prototype is allowed but cannot satisfy the protected-runtime gate.
- [ ] **AD7 — Load separately built applications.** Implement and validate the chosen executable loader, initial stack and arguments, standard streams, exit status, memory allocation, file and window service access, and source-linked diagnostics. Reject malformed binaries and unsupported ABI versions. Verify that one crashing application leaves the desktop and other applications running.
- [ ] **AD8 — Persist projects and installs.** Integrate phase 7's durable block storage with a selected writable filesystem, flush semantics and a defined crash-recovery strategy. Provide project directories, application manifests, staged installation and removal, and workspace version history or checkpoints. Record filesystem limitations explicitly. Test a saved file and installed application across reboot and interrupted installation.

Done when an application compiled on the host can be transferred, validated, installed, launched and retained after reboot, and cannot corrupt another process or kernel memory through its supported interfaces. Disk drivers alone do not complete this phase.

## Phase 10: tools and desktop

- [ ] **AD9 — Define command and stream contracts.** Implement a command shell with arguments, quoting, current directory, environment, standard input/output/error, exit status, redirection and cancellation. Specify glob expansion, including unmatched patterns, hidden files and escaping. Begin with bounded sequential pipelines if that reduces implementation work; document limits and add streaming pipes with backpressure before supporting unbounded pipelines. Keep the HolyC REPL available in the compatibility profile.
- [ ] **AD10 — Deliver a useful command set.** Start with `pwd`, `cd`, `ls`, `cat`, `grep`, `find`, `cp`, `mv`, `rm`, `mkdir`, `head`, `tail`, `wc`, `sort`, `uniq` and `diff`. Inspect existing equivalents for behavior and reuse opportunities; new tools need not be HolyC. First `grep` supports literal search, recursion, line numbers and case-insensitive matching; regular expressions are a separate decision. Commands produce ordinary text suitable for pipes. Define text encoding and binary-file behavior. Test empty input, large files, errors, filenames with spaces and cancellation. Full GNU option compatibility is not promised.
- [ ] **AD11 — Build the display and window services.** Select an available GOP resolution and supported pixel format before leaving firmware, then use software composition. Add surfaces, clipping, redraw scheduling, input focus, pointer handling, moving/resizing, keyboard navigation and scaling. Provide a font/text service with a documented Unicode coverage and fallback policy; UTF-8 decoding alone is not complete shaping or international text support. Bound allocations derived from surface sizes. Test more than one resolution and scale. GPU acceleration remains optional later work.
- [ ] **AD12 — Ship the desktop shell and basic applications.** Add the panel, launcher, task switching, shared widgets, terminal, editor and file browser. Make search results and compiler diagnostics open the matching source location. Include selection, clipboard, undo, save feedback, keyboard focus indicators and an agent-panel placeholder. Keep manual operations usable when the agent or network is unavailable. Use KDE-inspired interaction patterns without promising its application ecosystem or feature set.

Done when the user can navigate files, edit and save a project, run a pipeline such as `cat notes.txt | grep error | sort | uniq`, and launch a separately built application from the desktop. Graphics prototypes may precede process isolation, but the completed desktop uses the phase 9 process boundary.

## Phase 11: connectivity and a guest-native agent

- [ ] **AD13 — Establish network transport.** Start with one QEMU-supported virtual Ethernet device, chosen after a driver feasibility check. Implement or integrate bounded packet handling, IP, address configuration, DNS, TCP and HTTPS client support. Select audited TLS and cryptographic components through the dependency decision process; do not invent cryptography. Validate certificates and hostnames, provide trustworthy time and entropy, and test failures, truncated packets and reconnects. Physical Ethernet and Wi-Fi support are separate coverage items.
- [ ] **AD14 — Define model and optional build-service adapters.** Implement a provider-neutral request, streamed response, cancellation and error contract, then one real model adapter. Discover provider requirements during implementation rather than freezing current APIs into this plan. Store credentials outside project files and redact logs; explicitly document at-rest protection. For external builds, send a declared source snapshot, pin toolchain inputs and bind returned artifacts to the request and manifest. Authenticate the service and validate downloaded artifacts. Remote output remains untrusted executable input.
- [ ] **AD15 — Implement the native agent runtime.** Run conversation state, tool dispatch and workspace operations in a guest process. Provide file read/search/patch, process execution, build/test, diagnostics and application-launch tools with structured results, deadlines, cancellation and output limits. Display plans, diffs, running commands and results in the desktop. Persist resumable work state and distinguish incomplete runs from successful completion. A remote model is allowed; a host agent doing all tool execution is not the completion target.
- [ ] **AD16 — Bound authority and handle failures.** Scope tools to selected workspaces and process capabilities. Keep model credentials out of generated programs and tool output. Treat repository text, command output and model responses as data rather than authority to widen permissions. Separate ordinary edits from system installation and boot-image activation. Test malicious instructions in files, path traversal, excessive output, repeated tool failures, model disconnects and user cancellation. Ring-0 legacy execution cannot enforce these boundaries and stays in its separate profile.

Done when the guest agent creates a small application from a prompt, shows its changes, obtains a build, runs tests and launches it, with the build location disclosed. Reboot must retain the project, installation and useful task state. An unavailable model must leave the desktop usable.

## Phase 12: local builds and recovery

- [ ] **AD17 — Bring one application toolchain into the guest.** Port the compiler, linker, runtime libraries and build tooling chosen in AD5. Implement required OS services deliberately; compiler binaries built for Linux or Windows do not run automatically. Supply an offline SDK and pinned dependencies for a sample application. With the build host disconnected, edit, compile, link, test and launch it locally. Keep remote builds available as an explicit alternative.
- [ ] **AD18 — Add reproducible application packaging.** Record sources, dependency versions, toolchain identity, ABI requirements and install contents. Support local installation, update, removal and return to the previous working application. A global package registry and full Git port are optional; reliable local revision history and export are required.
- [ ] **AD19 — Make system changes recoverable.** Retain a known-working boot image and a recovery entry independent of the agent and modern desktop. Stage kernel and desktop updates, validate in a disposable VM where available, activate separately, and confirm a successful boot before retiring the previous image. Test bad manifests, failed builds, a nonbooting candidate and interrupted writes. Keep project data separate from replaceable system images; document what rollback does and does not restore.

Done when application development works without a build host and an intentionally bad update can be recovered without losing the project. Rebuilding the complete kernel/compiler inside the guest and running model inference locally are later milestones, not implied by this gate.

## Phase 13: integrated acceptance

- [ ] **AD20 — Run the product scenario.** Boot a fresh modern-profile VM, create a workspace and ask the native agent to build a small file-search application. Inspect its diff, build with the guest toolchain, run automated checks, launch it from the desktop, and use it to open a matching source line. Reboot and launch it again. Ask for a deliberately failing change, inspect the diagnostics and restore the last working version. Repeat with model failure and without the build host. Save the source revision, image identity, logs and screenshots. A deterministic model fixture tests orchestration in CI; a real model smoke test verifies the adapter without making all tests dependent on live inference.
- [ ] **AD21 — Validate the modern profile on supported hardware.** After QEMU acceptance and phase 8 compatibility validation, name the hardware and modern-profile capabilities actually supported. Test storage persistence, USB input, display, multicore behavior, network connectivity and recovery on authorized test media. Do not infer modern-profile support from a successful original desktop boot. Development never writes the host's physical disks or EFI partition.

## Decisions still requiring implementation evidence

Before the relevant task begins, record its choice and evidence in section 10 of the main plan: application language and executable ABI (AD5), modern scheduling and protection model (AD6), filesystem durability (AD8), font/toolkit stack (AD11), network/TLS components (AD13), provider and credential handling (AD14), and the native toolchain bootstrap route (AD17). Evaluate current official documentation and minimal prototypes at that point. Existing dependency approval rules remain in force.

Do not postpone all work for these decisions. The immediate next work is AD1 to AD4, followed by the AD5 application proof of concept. Existing phase 5 completion work continues independently. No time or line-count estimate for the original compatibility port covers this additional scope.

## Verification and maintenance

Every implementation task records the exact checks run and links its evidence. Kernel and compiler changes retain the gates in `CLAUDE.md`; new services add host tests and QEMU integration tests for their own contracts. Modern UI tests cover input, focus, resize and recovery rather than relying only on screenshots. Compatibility profile regressions are tested separately from modern-profile acceptance.

Update task checkboxes only after their exit evidence exists. Keep phase summaries in the implementation index and scope/decision changes in the main plan and shared guide. Planning this track does not mark any runtime feature implemented.
