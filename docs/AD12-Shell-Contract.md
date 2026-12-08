# AD12 shell: behaviour contract and fixture matrix (preparation)

This is preparation for [issue #50](https://github.com/AMisljenovic/templeos-rs/issues/50), task AD12-shell. It is a documentation slice only. It does not implement a panel, launcher, widget, window, process or clipboard, and no fixture below has been run. No modern desktop, protected process or modern display exists in the repository today; the guest boots the original Adam desktop only.

The document states observable behaviour that the AD12 desktop shell must show, the invariants that hold under failure, proposed numeric limits, and the fixtures that will prove each acceptance criterion. It deliberately leaves the UI toolkit, application language, window and service ABI, clipboard wire format, install format and test harness commands unresolved, because their owning tasks have not finished.

## Sources

- [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md), revision `40e5748be576092a021423f660683b3c362384c1` and current `main`: AD12 (shell and basic applications), AD11 (display and window services), AD5 (application stack), AD6 (protected processes), AD7 (loader), AD8 (persistence and installs), the "Product boundaries" section, the phase 10 exit condition and "Verification and maintenance". Between that revision and the base of this branch only the AD1 and AD2 entries changed; the AD5 to AD12 text is identical.
- [RustPort-Plan.md](RustPort-Plan.md), decisions D10 to D14. D12 separates the modern profile from the compatibility profile. D14 names KDE and the user's Omarchy reference as experience inspiration, not compatibility commitments.
- Issue #50 acceptance criteria and execution contract.
- Original HolyC source in `extracted/TempleOS/`, used only as context for existing compatibility interaction paths (see "Compatibility context"). It is not a specification for the modern shell.

Not consumed as accepted inputs: any in-flight AD11 (#49) or AD8 (#43) document or branch, any display prototype pull request, the AD2 guest-event protocol (proposed, not accepted for modern acceptance), and every other unpublished interface.

## Scope of this slice

Covered: panel, launcher, task switching, keyboard focus indicators, reusable widgets, launching separately installed applications, selection and clipboard, the agent-panel placeholder, and manual desktop use when the model or network is unavailable.

AD12 also lists a terminal, editor, file browser, undo, save feedback, and opening search results and compiler diagnostics at their source location. Those depend on AD9 and AD10 and are not specified here. This slice does not add any feature that the plan does not name: no themes, notifications, launcher search, favourites, virtual desktops, tiling, system tray or settings application.

## Decisions this document does not make

| Question | Owner | State |
|---|---|---|
| Application language, runtime, executable format, ABI versioning | AD5 | Open |
| Widget toolkit and font/text stack | AD5, AD11 | Open |
| Process model, handles, IPC, fault containment | AD6 | Open |
| Window, surface, focus and input service ABI | AD11 (#49) | Open |
| Loader, application exit status, diagnostics | AD7 | Open |
| Install location, manifest format, staged install and removal | AD8 (#43) | Open |
| Text encoding | AD10 | Open |
| Clipboard wire format, content types beyond text, IPC transport | AD12 implementation after AD6/AD11 | Open |
| Keyboard binding table for shell actions | AD12 implementation | Open; requirements below |
| Fixture harness commands and event format | AD2/AD3 and AD12 implementation | Open |

Where this document says "the window service", "the process service" or "the install store", it means whatever AD11, AD6/AD7 and AD8 deliver, not an interface defined here.

## Terms

- **Shell**: the modern-profile component that owns the panel, launcher, task switcher and agent-panel placeholder. Whether it is one process or several is an AD6 decision.
- **Application window**: a top-level window owned by a separately installed application process.
- **Focus owner**: the single window or shell element that receives keyboard input.
- **Installed application**: an application that the AD8 install store lists as fully installed. A staged, partially installed or removed application is not installed.
- **Unavailable agent**: any state in which the agent cannot serve requests: no network device, no address, DNS or TLS failure, provider error, missing credentials, or the agent runtime absent. Before AD13 to AD15 exist, the agent is always unavailable.

## Observable behaviour

Each requirement has an ID used by the fixture matrix. "Visible" means observable in a screen capture and, once an event channel exists, in a structured event; a screenshot alone does not prove focus or input routing (plan, "Verification and maintenance").

### Panel (SP)

- **SP1**: After the modern profile reaches its desktop, a panel is visible on every connected output that AD11 drives. It is not covered by application windows; maximised windows use the remaining area.
- **SP2**: The panel shows an entry point to the launcher, one entry per open application window (the task list), and the agent-panel placeholder entry.
- **SP3**: Each panel element can be reached and activated with the keyboard alone, and shows the focus indicator (SF1) while it is the focus owner.
- **SP4**: The task list changes within one redraw of a window opening, closing or changing title, and never lists a window whose process has exited.
- **SP5**: The panel never draws into an application window and an application cannot draw into the panel.

### Launcher (SL)

- **SL1**: The launcher lists every installed application by its manifest display name, and no other entry. Applications that are staged, removed or failed validation are absent.
- **SL2**: With an empty install store the launcher shows a visible empty state, not a blank area or an error.
- **SL3**: The launcher opens and closes with the keyboard; arrow-key or equivalent movement changes the selected entry; one key launches it; one key dismisses the launcher and returns focus to the previous focus owner.
- **SL4**: Launching an application starts it as a separate process through the AD7 loader with no arguments beyond what its manifest declares, and gives focus to its first window when that window appears.
- **SL5**: A launch that fails (see SX) shows a visible message naming the application and the failure category, leaves no window or panel entry for the failed instance, and returns focus to the launcher or the previous focus owner.
- **SL6**: The launcher reflects installation and removal without a restart of the desktop. An entry removed while the launcher is open becomes unavailable; activating a stale entry fails with SX3, not a crash.
- **SL7**: Launching an already running application starts another instance unless its manifest says otherwise. Whether manifests can say otherwise is an AD8 decision; until then, every launch starts a new instance.

### Task switching (ST)

- **ST1**: One keyboard action moves focus to the next application window in a documented, deterministic order and raises it; a second action, or the same action with a modifier, moves in the reverse order.
- **ST2**: The order is stable for a given set of windows, so a fixture can predict it. Proposed order: the order in which windows were opened, cycling, as the compatibility profile's `TaskFocusNext` cycles its task queue. A most-recently-used order may replace it if the implementation records the rule and updates the fixtures.
- **ST3**: Windows that cannot take focus (closing, hidden, or an application that has not yet mapped a window) are skipped.
- **ST4**: Selecting a task-list entry in the panel focuses and raises that window.
- **ST5**: With no application windows, task switching changes nothing and focus stays on the shell.

### Focus indicators (SF)

- **SF1**: Exactly one focus owner exists while the desktop runs, and it always shows a visible indicator that differs from the unfocused state by more than colour alone (for example a border or outline change in addition to colour), so it survives a monochrome or low-contrast capture.
- **SF2**: Inside a focused window, the focused widget also shows an indicator; the window indicator and the widget indicator are distinguishable.
- **SF3**: The indicator moves in the same redraw that moves keyboard input. Keyboard input is never delivered to a window that does not show the indicator.
- **SF4**: When the focus owner closes, crashes or is killed, focus moves to the previous focus owner if it still exists, otherwise to the next window in ST2 order, otherwise to the panel. The indicator appears on the new owner.

### Reusable widgets (SW)

- **SW1**: One widget set is shared by the shell and by separately installed applications built with the AD5 stack. The minimum set is the one the shell and the AD12 basic applications need: label, button, selectable list, single-line text field and scroll container. The mechanism (library, toolkit or service) follows AD5.
- **SW2**: Every interactive widget is reachable with the keyboard in a documented order, activatable with the keyboard, shows SF2 while focused, and has a visible disabled state that does not accept activation.
- **SW3**: A widget never draws outside its window's clip area (AD11 clipping) and never reads input addressed to another window.
- **SW4**: Text widgets support selection and the clipboard actions of SC.
- **SW5**: Widgets behave identically in the shell and in an installed application; a fixture may run the same widget test in both.

### Separately installed applications (SA)

- **SA1**: An application built and installed outside the shell (AD7 build, AD8 install) appears in the launcher (SL1) and starts from it (SL4) without a rebuild of the shell or the kernel.
- **SA2**: An installed application that crashes leaves the shell, the panel, the launcher and other applications running and usable (AD7 requirement), and its window and task-list entry disappear.
- **SA3**: After a reboot, the launcher lists the same installed applications (AD8 persistence) and each still launches.

### Selection and clipboard (SC)

- **SC1**: In any text widget, the user can select text with the keyboard alone, and with the pointer where a pointer exists.
- **SC2**: Copy places a snapshot of the selection on the clipboard. Later changes to the source, or exit of the source application, do not change the clipboard content.
- **SC3**: Paste inserts the clipboard content at the focused text widget's cursor, replacing its selection, in the focus owner only. Cut is copy followed by deletion of the selection.
- **SC4**: Copy, cut and paste work between two separately installed applications and between an application and the shell.
- **SC5**: Copy with an empty selection leaves the clipboard unchanged. Paste with an empty clipboard changes nothing and shows no error.
- **SC6**: Content above the clipboard size limit (SR4) is refused with a visible message at copy time; the previous clipboard content stays.
- **SC7**: Proposed protection invariant, to be confirmed by AD6: an application obtains clipboard content only through a paste the user performed while that application was the focus owner. Background reads by other processes are not possible through the supported interface.
- **SC8**: The first content type is text in the encoding AD10 records. Other types are out of scope until a later decision.

### Agent-panel placeholder (SG)

- **SG1**: The panel contains an agent entry that opens an agent area. Before AD15 exists, the area shows a fixed placeholder that states the agent is not available and why, from a short fixed list: not installed, no network, service unreachable, not configured.
- **SG2**: The placeholder accepts no prompt input and sends nothing to any host, network or process. It contains no fake conversation.
- **SG3**: Opening, closing and focusing the placeholder follows the same focus and keyboard rules as any other window (SF, ST).
- **SG4**: The placeholder never takes focus by itself and never blocks the panel, launcher or applications.

### Manual use without agent or network (SM)

- **SM1**: With no network device, with a network device but no connectivity, and with an unreachable or failing model service, the panel, launcher, task switching, widgets, clipboard and launching of installed applications behave exactly as in SP, SL, ST, SF, SW, SA and SC.
- **SM2**: Shell start-up does not wait for the network or the model. The time to a usable panel differs by no more than the measurement noise between the connected and disconnected cases (limit SR6).
- **SM3**: Agent unavailability is shown only in the agent entry and agent area (SG1). It produces no modal dialog, no focus change and no repeated message.
- **SM4**: Any agent or network reconnection attempt that the later agent runtime makes is bounded (AD15/AD16 own the policy) and does not consume input, focus or redraw time that manual operations need.
- **SM5**: If the agent becomes unavailable during use, every manual operation in progress completes, and the agent area changes to the SG1 state within one redraw of the runtime reporting it.

## Failure behaviour of launch (SX)

Each launch failure has a category shown to the user (SL5). Exact message text is an implementation choice; the category must be identifiable by a fixture.

| ID | Condition | Category |
|---|---|---|
| SX1 | Manifest unreadable or invalid | Not a valid application |
| SX2 | Executable rejected by the AD7 loader: malformed, unsupported ABI version | Not compatible |
| SX3 | Application removed or not fully installed since the launcher listed it | No longer installed |
| SX4 | Process could not be created: resource limits, process-table full | Could not start |
| SX5 | Process exits or faults before showing a window | Exited during start, with exit status or fault category from AD7 |
| SX6 | No window within the start deadline (SR5) | Did not respond; the shell ends the instance |

## Invariants

These hold under every normal and failure fixture.

Ownership:

- **I-O1**: The shell owns the panel, launcher, task switcher and agent area. Each application owns its own windows. Neither draws into the other's surfaces; AD11 window decorations are the window service's, not the application's or the shell's, unless AD11 assigns them.
- **I-O2**: Ending, crashing or failing to start an application frees its windows, panel entries and launch state. No orphan window or task-list entry remains.
- **I-O3**: The clipboard owns its snapshot; it holds no reference into an application's memory.
- **I-O4**: The shell never modifies the install store. Launching reads it; installation and removal belong to AD8.

Focus:

- **I-F1**: Exactly one focus owner exists; it shows the indicator; it alone receives keyboard input not reserved for the shell.
- **I-F2**: Reserved shell keyboard actions (task switching, launcher, agent entry) reach the shell whatever window has focus, so a misbehaving application cannot trap the keyboard. The binding table is chosen at implementation and recorded with the fixtures.
- **I-F3**: Focus never rests on a window that is closing, unmapped or owned by an exited process.
- **I-F4**: A focus change caused by an application (a new window, a crash) follows SL4 or SF4; an application cannot take focus from another application's window without a user action. Whether AD11 enforces this in the window service is an AD11 decision; the shell must not grant it.

Launch:

- **I-L1**: A failed launch leaves the shell in the state it had before the launch except for the visible failure message.
- **I-L2**: Two launches never share a process, window or clipboard state.
- **I-L3**: A launch never blocks the shell. Panel, task switching and other windows remain responsive while an application starts.

## Proposed resource limits

None of these values is measured or accepted. They are proposals so that fixtures can test bounds; the implementation replaces them with measured or decided values and records the evidence. Allocations that depend on surface sizes follow the AD11 bounds.

| ID | Quantity | Proposed limit | Behaviour at the limit |
|---|---|---|---|
| SR1 | Launcher entries | 256 installed applications | Further entries listed as not shown, with a count; no crash |
| SR2 | Task-list entries | Number of windows AD11 allows, at most 64 | Entries scroll; switching still cycles through all |
| SR3 | Application display name shown | 64 characters | Truncated with an indication |
| SR4 | Clipboard text | 1 MiB | Copy refused per SC6 |
| SR5 | Start deadline for a first window | 10 seconds | SX6 |
| SR6 | Time from desktop start to a usable panel | 5 seconds in QEMU with `-accel whpx`, same with and without network | SM2 fails |
| SR7 | Focus indicator latency after a keyboard action | Within the next redraw, at most 100 ms | SF3 fails |
| SR8 | Failure messages kept visible at once | 8, oldest dropped first | Bounded memory; no modal stack |

## Fixture matrix

"Prerequisites" names the outputs a fixture needs before it can run. "Evidence" names what must be recorded. Every fixture records the AD1 run directory (`target/runs/<id>/`, source revision, image hashes, QEMU arguments). No harness command exists yet; each fixture's command is defined when its prerequisites integrate. Screenshots are supporting evidence only; focus and input routing are proved by recorded input events and the application's own observations.

Normal fixtures:

| Fixture | Requirements | Setup | Action | Expected observation | Prerequisites | Evidence |
|---|---|---|---|---|---|---|
| F-SP-01 | SP1, SP2 | Fresh modern-profile boot, two installed sample applications | Wait for desktop | Panel visible with launcher entry, empty task list and agent entry | AD11, AD8 | Screen capture, shell readiness event |
| F-SP-02 | SP3, SF1 | As F-SP-01 | Move through panel elements with keyboard only | Each element shows the indicator in turn; order matches the documented order | AD11 | Input log, per-step focus events, captures |
| F-SP-03 | SP4 | One application running | Open a second window, change its title, close it | Task list adds, renames and removes the entry within one redraw each | AD11, AD7 | Window events with timestamps, captures |
| F-SL-01 | SL1, SL3, SL4, I-O4 | Two installed, one staged application | Open launcher by keyboard, select the second entry, launch | Only two entries listed; second application starts; its window receives focus; install store unchanged | AD8, AD7, AD11 | Launcher listing, process start, focus event, install store listing before and after |
| F-SL-02 | SL2 | Empty install store | Open launcher | Empty state shown; no error | AD8 | Capture, shell log |
| F-SL-03 | SL3 | Launcher open from a focused application | Dismiss by keyboard | Launcher closes; focus returns to the application | AD11 | Focus events |
| F-SL-04 | SL6 | Launcher open | Install an application, then remove another | Listing updates without desktop restart | AD8 | Listing before and after |
| F-SL-05 | SL7, I-L2 | One instance running | Launch the same application again | Second instance with its own window and process | AD7 | Two process identities, two windows |
| F-ST-01 | ST1, ST2 | Three application windows opened A, B, C | Press the next-window action four times, then the reverse action once | Focus sequence matches the documented order and wraps | AD11 | Focus events, input log |
| F-ST-02 | ST3 | Window B is closing | Task switch from A | B skipped | AD11 | Focus events |
| F-ST-03 | ST4 | Three windows | Activate B in the task list by keyboard | B focused and raised | AD11 | Focus and stacking events |
| F-ST-04 | ST5 | No application windows | Task switch | Nothing changes; focus stays on shell | AD11 | Focus events |
| F-SF-01 | SF1, SF3, SR7, I-F1 | Two applications that log every key they receive | Type distinct keys after each focus change | Each key arrives only in the window showing the indicator; indicator moves within SR7 | AD11, AD7 | Application key logs, focus events, captures |
| F-SF-02 | SF2 | Application with button and text field | Move widget focus by keyboard | Window and widget indicators both visible and distinct | AD5, AD11 | Captures, widget focus events |
| F-SF-03 | SF1 | As F-SF-01 | Capture focused and unfocused states in grey scale | Indicator distinguishable without colour | AD11 | Converted captures |
| F-SW-01 | SW1, SW2, SW5 | Widget test application and the same widgets in the shell | Traverse and activate each widget by keyboard | Same order, activation and disabled behaviour in both | AD5, AD11 | Widget event logs from both |
| F-SW-02 | SW3 | Window partly off screen and overlapped | Redraw widgets | Nothing drawn outside the window's clip | AD11 | Captures, AD11 clip events |
| F-SA-01 | SA1 | Application built on the host, installed through AD8 | Launch from launcher | Starts without shell or kernel rebuild | AD7, AD8 | Image hashes unchanged, process start |
| F-SA-02 | SA3 | Installed applications | Reboot, open launcher, launch each | Same list; each launches | AD8 | Listings before and after reboot |
| F-SC-01 | SC1, SC2, SC3, SW4 | Two applications with text fields | Select text in A by keyboard, copy, focus B, paste | B contains the text; A unchanged | AD5, AD6, AD11 | Field contents logged by both applications |
| F-SC-02 | SC2, I-O3 | Text copied from A | Edit A, then exit A; paste in B | B receives the original text | AD6, AD7 | Field contents |
| F-SC-03 | SC3 | Text in B selected | Cut | Selection removed; clipboard holds it | AD5 | Field contents |
| F-SC-04 | SC4 | Application and shell text field | Copy each way | Both directions work | AD5, AD6 | Field contents |
| F-SG-01 | SG1, SG2, SG3 | No network device | Open agent entry by keyboard | Placeholder shows "no network"; no prompt input; focus rules hold | AD11 | Capture, focus events, network counters zero |
| F-SM-01 | SM1 | Boot with `-nic none` or the AD13 equivalent | Run F-SP-01, F-SL-01, F-ST-01, F-SC-01 | All pass unchanged | All above | Same evidence as each fixture |
| F-SM-02 | SM2, SR6 | Boot with and without a network device | Measure time to usable panel | Difference within noise; both under SR6 | AD11, AD13 device | Readiness timestamps from several boots |

Failure fixtures:

| Fixture | Requirements | Setup | Action | Expected observation | Prerequisites | Evidence |
|---|---|---|---|---|---|---|
| F-SX-01 | SX1, SL5, I-L1 | Installed entry with a corrupted manifest | Launch | "Not a valid application"; no window; focus returns | AD8 | Message, focus events, process list |
| F-SX-02 | SX2 | Executable with an unsupported ABI version | Launch | "Not compatible"; shell unaffected | AD7 | Loader rejection, message |
| F-SX-03 | SX3, SL6 | Entry removed after the launcher listed it | Activate stale entry | "No longer installed"; no crash | AD8 | Message, shell log |
| F-SX-04 | SX4 | Process limit reached by test applications | Launch one more | "Could not start"; existing applications unaffected | AD6 | Message, process list |
| F-SX-05 | SX5, I-O2 | Application that faults before its first window | Launch | "Exited during start" with fault category; no orphan entry | AD7 | Message, task list, AD7 fault record |
| F-SX-06 | SX6, SR5, I-L3 | Application that never maps a window | Launch, then task switch and use the panel during the wait | Panel responsive during the wait; instance ended at the deadline with "Did not respond" | AD6, AD7 | Timestamps, message, process list |
| F-SA-03 | SA2, SF4, I-F3 | Focused application among three | Crash it | Shell and other applications keep running; focus moves per SF4; entry removed | AD6, AD7 | Focus events, process list, task list |
| F-SF-04 | I-F2 | Application that consumes every key and never yields input | Use the reserved task-switch and launcher actions | Shell actions still work | AD6, AD11 | Focus events |
| F-SF-05 | I-F4 | Background application tries to raise or focus its window | Wait | Focus stays with the user's window | AD11 | Focus events |
| F-SC-05 | SC5 | Empty selection; empty clipboard at boot | Copy; paste | Clipboard unchanged; paste changes nothing | AD5 | Field contents, clipboard state |
| F-SC-06 | SC6, SR4 | Text larger than SR4 selected | Copy | Refusal message; previous content kept | AD5 | Message, paste result |
| F-SC-07 | SC7 | Background application polls the clipboard | Copy in another application | Background application obtains nothing | AD6 | Background application log |
| F-SR-01 | SR1, SR2, SR3, SR8 | More installed applications and windows than the limits; long names; repeated failures | Open launcher; cycle tasks; trigger failures | Bounded listings with indication; truncated names; at most SR8 messages | AD7, AD8, AD11 | Listings, captures, memory counters |
| F-SM-03 | SM3, SG4 | Network device present, model service unreachable | Use the desktop for the F-SM-01 sequence | No modal or focus change from agent state; placeholder shows "service unreachable" | AD13 device | Focus events, captures |
| F-SM-04 | SM4, SM5 | Agent becomes unavailable mid-use (later runtime, or a simulated status) | Continue a clipboard and launch sequence while the runtime retries | Sequence completes without lost input or focus change; agent area updates within one redraw | AD15 or a status stub decided at implementation | Event timestamps |

## Criterion-to-fixture map

| Issue #50 criterion | Requirements | Fixtures |
|---|---|---|
| Panel, launcher, task switching, keyboard focus indicators and reusable widgets | SP1-SP5, SL1-SL7, ST1-ST5, SF1-SF4, SW1-SW5, I-F1-I-F4 | F-SP-01-03, F-SL-01-05, F-ST-01-04, F-SF-01-05, F-SW-01-02, F-SR-01 |
| Launch separately installed applications | SA1-SA3, SL4-SL6, SX1-SX6, I-L1-I-L3, I-O2, I-O4 | F-SA-01-03, F-SL-01, F-SL-04, F-SX-01-06 |
| Selection and clipboard contracts | SC1-SC8, SW4, I-O3 | F-SC-01-07 |
| Agent-panel placeholder | SG1-SG4 | F-SG-01, F-SM-03 |
| Manual use without network or model | SM1-SM5 | F-SM-01-04 |
| Exact validation evidence and documentation | All | Evidence column of each fixture; "Evidence required before completion" |

SC8 (text only) and SP5 and I-O1 (surface ownership) have no dedicated fixture: SC8 is a scope statement, and ownership is checked in every fixture that captures the screen while applications draw. F-SW-02 covers the clip side. The keyboard binding table of I-F2 is exercised by F-SF-04 once chosen.

## Evidence required before completion

AD12-shell is not complete until all of the following exist and are linked from the issue:

1. AD5, AD6, AD7, AD8 (#43) and AD11 (#49) accepted and merged into `main`, with the shell built on their delivered interfaces.
2. The keyboard binding table, task-switch order, proposed limits replaced by decided or measured values, and every open decision above recorded in the plan.
3. A harness command for each fixture, recorded in "Commands" of `CLAUDE.md` and in this document.
4. A run record for every normal and failure fixture, with its AD1 run directory, showing it passed on a modern-profile image, including runs under `-accel whpx`.
5. The compatibility gates (`test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`) passing, showing the compatibility profile unchanged.
6. The AD12 entry in `Agent-Desktop-Plan.md` and `Implementation-Plan.md` updated only for the parts proved; the terminal, editor, file browser, undo, save feedback and source-location features stay open until their own evidence exists.

## Compatibility context

The original Adam desktop has no panel, launcher or installed-application concept. The paths below show how comparable interactions work in the compatibility profile. They inform the modern design and must stay unchanged in that profile; they do not prove anything about protected modern services.

| Interaction | Original behaviour | Source |
|---|---|---|
| Task switching | `<CTRL-ALT-n>` sets a flag; the scheduler's `TaskFocusNext` walks the circular task queue from the current focus task and focuses the first task without `WIf_SELF_FOCUS`, raising it | `Kernel/KeyDev.HC:215`, `Kernel/Sched.HC:29`, `Kernel/Sched.HC:38` |
| New terminal, kill task | `<CTRL-ALT-t>` opens a terminal (`User`); `<CTRL-ALT-x>` kills the focused task | `Kernel/KeyDev.HC:216`, `Kernel/KeyDev.HC:218` |
| Focus indicator | The text border of a window is drawn with a focus flag `task==sys_focus_task` | `Adam/Gr/GrScrn.HC:25` |
| Keyboard menu | Holding the GUI key opens the focus task's menu for keyboard navigation | `Adam/WinMgr.HC:347` |
| Clipboard | One global document `sys_clip_doc`; `ClipCopy` clears it and copies the selected entries, so the clip is a snapshot independent of its source; `ClipPaste` inserts it | `Adam/DolDoc/DocClipBoard.HC:3`, `Adam/DolDoc/DocClipBoard.HC:10`, `Adam/DolDoc/DocClipBoard.HC:65` |
| Clipboard keys | `<SHIFT-DEL>` cuts, `<SHIFT-INS>` pastes, `<CTRL-INS>` copies | `Adam/DolDoc/DocPutKey.HC:190`, `Adam/DolDoc/DocPutKey.HC:207`, `Adam/DolDoc/DocPutKey.HC:209` |
| Widgets | Window controls (buttons, sliders, scroll bars) are drawn per task by `DrawCtrls` | `Adam/Ctrls/CtrlsA.HC:57`, `Adam/Ctrls/CtrlsBttn.HC`, `Adam/Ctrls/CtrlsSlider.HC` |

Two observations carry into the modern contract. First, SC2's snapshot rule matches the original clipboard. Second, the original lets every task read `sys_clip_doc` directly and lets any task change `sys_focus_task`, because the compatibility profile has no protection; SC7 and I-F4 are new modern-profile requirements, not original behaviour.

## Dependency checkpoint

This slice ends here. Implementation and every fixture wait for AD11 (#49) and AD8 (#43) to be accepted and merged, and for the AD5, AD6 and AD7 outputs the fixtures name. When they integrate, the same owner rebases this document on `main`, replaces each "Open" entry that a prerequisite settled, and only then starts the shell implementation. No fixture in this document has been run, and no screen, guest component or process protection described here exists.
