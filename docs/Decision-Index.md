# Decision index by area

The full text and the reasons of every decision are in section 10 of [RustPort-Plan.md](RustPort-Plan.md): D1 to D40 are the user's decisions, and the I entries are choices made during implementation, which are open to review. Before working in one of these areas, read its entries and its document.

| Area | Decisions | Document |
|---|---|---|
| Eve desktop appearance, launcher, shortcuts and tools | D23, D27, D30 | [Interaction guide](Desktop-Experience.md), [GUI roadmap](Modern-GUI-Roadmap.md) |
| Repository boundaries, host SDK and distribution images | I122 | [Distribution.md](Distribution.md) |
| Crate graph, kernel layers, hardware access, unsafe and panic rules | D36, D37 | [Architecture.md](Architecture.md), [hotspot splits](Hotspot-Split-Plan.md) |
| Multicore: AP start-up, Seth tasks, shared-state locks, `lock{}` | I40, I46 | `docs/P6-AP-Startup.md`, `docs/P6-Jobs-Design.md` |
| Guest serial events | I41 | `docs/AD2-Guest-Events.md` |
| NVMe | I43 | `docs/P7-DMA-Integration.md` |
| AHCI | I48 | `docs/P7-AHCI-Host.md` |
| xHCI | I45 | `docs/P7-USB-Runtime.md` |
| USB keyboards and mice, in the modern profile too (GUI41) | I49, I115 | `docs/P7-HID-Integration.md`, `docs/AD11-Windows.md` |
| HD Audio | I39, I50 | `docs/P7-Audio-Host.md`, `docs/P7-Audio-Runtime.md` |
| NVMe installer (I52, replaced by I85's layout) | I85 | `docs/P7-Install.md` |
| AD5 runner | I51 | `docs/AD5-Prototype.md` |
| Boot profile, Eve as the default and Adam only in `KERNEL_ADAM=dev` (#775), the protected-process contract, the installed profile file on C | I54, I135 | `docs/AD6-Process-Contract.md` |
| Application loader and ABI note (AD7) | I62 | `docs/AD6-Process-Contract.md` |
| Process and resource calls, ending another process (GUI26), task manager (GUI27) | I111, I131 | `docs/AD6-Process-Contract.md` |
| Agent's system context, system log and source records (AD25) | I113, D26 | `docs/AD15-Agent.md`, `docs/AD6-Process-Contract.md` |
| Eve preview and release session (AD20) | D29, I106, I120 | [Checkpoints](Agent-Desktop-Plan.md#eve-developer-preview-1), [acceptance](Hard-Work-Decomposition.md#ad20-65-the-product-scenario), [fixture evidence](AD20-Product.md) |
| Driver isolation before physical validation, and the scope of Phase 8 | D16, D22, D31, D41 | [Phase order](RustPort-Plan.md#6-phases), [driver isolation](AD22-Driver-Agent.md) |
| Third-party WASI applications and optional browser | D25, D27, D32 | [Phase 15](Agent-Desktop-Plan.md#phase-15-third-party-wasi-applications), [AD17 runtime](AD17-WASI.md) |
| Retired OpenCode host pilot | D33 | [AD33 QEMU evidence](Agent-Desktop-Plan.md#retired-opencode-host-pilot) |
| Eve AI independence and provider sign-in | D34, D17, D40, I79b | [Native credentials](AD15-Agent.md#native-credentials), [ChatGPT plan](AD34-Subscription-Paths.md#agent-panel), [Phase 13.5](Agent-Desktop-Plan.md#phase-135-eve-ai-independence) |
| Linux subsystem on hold | D39 | [Phase 14 prerequisite](Agent-Desktop-Plan.md#linux-subsystem-on-hold) |
| First internet connection on hardware | D22, D31, D34, D35 | [AD35](Agent-Desktop-Plan.md#ad35-first-internet-connection), [driver validation](AD22-Driver-Agent.md#first-connection-on-hardware) |
| Application packages: build record, revisions, previous version, export (AD18), WASI module packages (AD26.3) | I116, I136, D27, I64 | `docs/AD18-Packages.md`, `docs/AD8-Install.md` |
| Application services: streams, files, diagnostics (AD7), large files (X1), nested directories (GUI30), Files (GUI31) | I63, I84, I124, I132, I134 | `docs/AD7-Services.md` |
| Durable drive C, projects, checkpoints and installs (AD8) | I59, I64 | `docs/AD8-Durability.md`, `docs/AD8-Install.md` |
| Command shell, launches and stream relay (AD9) | I66, I69, I121 | `docs/AD9-Shell-Contract.md` |
| File commands, `file_remove` and `file_rename` (AD10) | I70 | `docs/AD10-Files-Contract.md` |
| Text commands (AD10) | I71 | `docs/AD10-Text-Contract.md` |
| Modern display, windows and input (AD11), and the desktop's text and look | I57, I58, I67, I83, I112, I118 | `docs/AD11-Display.md`, `docs/AD11-Windows.md`, `docs/AD12-Look.md` |
| Desktop shell, widgets, clipboard, editor, file browser and terminal (AD12), key list (GUI23), power menu (GUI20) | I68, I72, I73, I104, I117, I121, I125, I135 | `docs/AD12-Shell.md`, `docs/AD12-Editor.md`, `docs/AD12-Terminal.md` |
| Desk settings store (GUI28), file types and default applications (GUI32) | I126, I127 | [Settings](AD12-Shell.md#settings-gui28), [file types](AD12-Shell.md#file-types-gui32), [manifest](AD8-Install.md) |
| Themes and accents (GUI33) | I128 | [Themes](AD12-Look.md#themes-gui33) |
| Settings application, write right and next-boot display (GUI29) | I129, I133 | [Settings application](AD12-Settings.md), [installed display](AD11-Display.md#installed-request) |
| Networking (AD13) | I60, I74, I119 | `docs/AD13-IP-Stack.md`, `docs/AD13-Net-Device.md` |
| Tool authority and workspaces (AD16) | I75, I77 | `docs/AD16-Policy.md` |
| TLS and HTTPS (AD13) | D17, I76 | `docs/AD13-TLS.md` |
| Model contract, adapter and credentials (AD14) | I79 | `docs/AD14-Model.md` |
| Remote builds (AD14) | I80 | `docs/AD14-Remote-Build.md` |
| Agent runtime and workspace tools (AD15), multi-file writes, resume snapshots | I81, I92, I93 | `docs/AD15-Agent.md` |
| Agent desktop panel and install confirmation (AD15) | I87 | `docs/AD15-Agent.md` |
| Codex and Claude subscription bridges (AD14) | I82, I82a | `docs/AD14-Bridge.md` |
| Recoverable system updates: selector, slots, boot-state record (AD19) | D20, D21, I85 | `docs/AD19-Update.md` |
| Live boot, install source and installed profile choices (AD28 to AD31) | D16, D28, I123 | `docs/AD19-Update.md`, `docs/P7-Install.md`, `docs/Distribution.md` |
| The suite: BattleLines skipped, `ATARep`, typing after `<CTRL-ALT-T>` | I53, I42, I47 | section 10 |
