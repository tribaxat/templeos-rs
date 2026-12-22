# AD24 first new driver: QEMU's RTL8139C+ behind the AD22 grant

Status: both implementations for [#644](https://github.com/AMisljenovic/templeos-rs/issues/644) pass in QEMU, and its QEMU acceptance was met on 2026-12-22 (D16, D31). The host agent's driver ([PR #778](https://github.com/AMisljenovic/templeos-rs/pull/778)) passes under WHPX and TCG. The guest agent's own driver ([PR #822](https://github.com/AMisljenovic/templeos-rs/pull/822)), built from the staged baseline, passed one trial under WHPX ([result and limits](#guest-written-driver)) and passes the host simulator ([PR #824](https://github.com/AMisljenovic/templeos-rs/pull/824)). This says nothing about physical hardware. #825 is open. It builds on the [AD22 device grant](AD22-Driver-Agent.md#implementation-642) and the [AD23 workbench](AD23-Workbench.md).

## Device, baseline and observable operation

- **Device.** QEMU's `rtl8139` model (10ec:8139, PCI revision 20h = RTL8139C+, class 020000, subsystem 1af4:1100), driven in C+ mode. Its C+ descriptors have the 16-byte format of the RTL8169 family, so it is the closest QEMU model to the user's Realtek RTL8125B (#634): word 0 holds OWN (bit 31), EOR (30), FS (29), LS (28) and the length, word 1 the VLAN tag, words 2 and 3 the buffer address.
- **Unsupported baseline.** Main at `cf622548` has no driver for this device: no kernel module and no `klib` module touches it, and a build without `KERNEL_NIC=qemu` has no grantable 00:07.0. The `control` case of the gate boots that build on the same machine: the driver's grant is refused, the ARP case fails and the capture holds no frame from the guest's MAC.
- **Observable operation.** The driver sends an ARP request from 52:54:00:12:34:56 at 10.0.2.15 for the gateway 10.0.2.2 and receives the gateway's reply, which QEMU's user network (slirp) sends from 52:55:0a:00:02:02. Both frames appear in QEMU's packet capture (`filter-dump`), independent of the guest's log.

## Sources

| Source | Used for |
|---|---|
| Realtek RTL8139C(L)+ datasheet | Register map: IDR0 to IDR5 (00h), CR (37h) with RST, RE, TE and the read-only BUFE bit, IMR and ISR (3Ch, 3Eh), TCR (40h) with the hardware version bits, RCR (44h), HLTCLK (5Bh), TPPOLL (D9h), CPCR (E0h), RDSAR (E4h) and TNPDS (20h); the C+ descriptor format |
| QEMU 11.1 `hw/net/rtl8139.c`, read as documentation and summarized, never copied | The model's behaviour below |
| Linux v6.12 `drivers/net/ethernet/realtek/8139cp.c`, read as documentation, never copied | Only the receive error bits: summary at bit 20, length error at bit 21 ([simulation](#simulation-of-eves-driver)) |

Behaviour summary of the model: BAR0 is 256 bytes of I/O and BAR1 256 bytes of memory aliasing the same registers. A reset through CR.RST is synchronous and clears the C+ enables and both descriptor indices, not RCR. TCR reads the RTL8139C+ version bits 74800000h under the mask 7CC00000h and ignores writes while the transmitter is off. Writing CR with RE or TE resets the receive or transmit descriptor index. Writing TPPOLL bit 6 runs the normal-priority transmit queue at once while CR.TE and CPCR.TxEnb are set: each owned descriptor's buffer is copied, its OWN bit cleared, the index advanced (EOR wraps to 0, else at 64), and the frame sent at LS. A received frame passes the RCR filter (AcceptBroadcast, AcceptMyPhys), needs CR.RE, CPCR.RxEnb and a ring address, and lands in the next descriptor only if the device owns it and its buffer holds the frame and its 4-byte CRC; the device then writes word 0 (OWN clear, FS, LS, the broadcast or physical-match flag and the length with CRC) and word 1. An option ROM would let OVMF's iPXE drive the NIC, so the fixture passes `romfile=`.

## Implementation

- **Driver logic, `klib::rtl8139`.** Self-contained, so the driver process includes it with `#[path]`. `Nic::start` resets the controller with a bounded poll, refuses another hardware version, reads the MAC, builds two transmit and eight receive descriptors in one six-page DMA region (page 0 both rings, page 1 the transmit buffers, pages 2 to 5 eight 2 KiB receive buffers) and enables C+ receive and transmit. `send` refuses a frame shorter than a header or longer than 1518 bytes and a descriptor the device still owns, pads to 60 bytes and writes the OWN word last. `recv` accepts only one whole error-free frame of a valid length, never uses an address or length the device wrote without checking it, and re-arms every descriptor with all four words rewritten. `reset` and `stop` are the kernel's stop path. The ARP request and reply parser are there too.
- **Kernel, `kernel/src/rtl8139.rs`.** Debug builds with `KERNEL_NIC=qemu KERNEL_IOMMU=qemu`; `rtl8139/off.rs` in release builds. At boot of the modern profile it claims 00:07.0 (requester 0038) after checking the identity and QEMU's subsystem, clears bus mastering, takes the shared VT-d unit, checks that BAR1 is 256 bytes of non-prefetchable 32-bit memory, refuses when another function's memory BAR or enabled ROM has its base in BAR1's page, maps BAR1, resets the controller and gives it its own domain over the DMA reservation. Its sentinel page and every holder's buffers come from the reservation's network share (`Owner::Net`); `KERNEL_NET` stays off, and the shared unit refuses it. A build that also enables the HD Audio grant is refused (`competing grantable device`). The release of a grant clears bus mastering and reads it back, turns CR and CPCR off, locks the configuration registers (CR9346), clears both ring addresses, resets the controller and checks CR and CPCR read back off, clears the leaves and completes the IOTLB invalidation before the pages are poisoned and freed.
- **Grant path, `kernel/src/proc/device.rs`.** A small dispatch module serves the build's one grantable device, the NIC or HD Audio, to `device_grant`, `dma_alloc`, the release and the fault poll. `device_grant` maps the whole pages the BAR occupies and returns the window address plus the BAR's offset in its page. `iommu_probe::check_dmar` expects 00:07.0 when the build enables the NIC.
- **Workbench probe.** Before the arp cases start the controller, the driver runs `tools/fixtures/ad24/probe.txt` through `klib::workbench`: reset, the reset bit's poll, the hardware version and the MAC. Its trace must match `tools/fixtures/ad24/probe.evidence`, which the simulator produced (`AD24_REGEN=1 cargo test -p klib rtl8139` rewrites it).

## Tests

`cargo test -p klib rtl8139` runs the driver against a simulator of the summarized model whose only memory is the driver's region, so any DMA outside it is a recorded fault: bring-up and the ARP exchange, twenty frames through the eight receive descriptors with an overflow while the ring is full, a refused send while the device owns the descriptor and the transmit ring's wrap, eight malformed receive descriptors refused and re-armed, a reset that never ends reported after a bounded number of reads, another hardware version refused before any ring is built, the kernel's stop, a receive buffer outside the region faulting without a write, and the workbench probe against its evidence, a stuck reset and a stale revision.

`py -I tools/scripts/test_ad24_nic.py` boots the modern profile on q35 with `intel-iommu`, `-netdev user,restrict=on`, the rtl8139 at 00:07.0 and a pcap capture ([commands](Commands.md#durability-ahci-usb-audio-and-the-network-device)). The supervisor `tools/fixtures/ad24/sup.rs` runs one driver `tools/fixtures/ad24/drv.rs` per case, with the AD6 peer answering between cases:

- `right`: without `GRANT_DEVICE` the grant is refused with `E_RIGHTS`.
- `arp` and `after`: `pci_list` names 10ec:8139 rev 20 at 00:07.0, the workbench probe matches its evidence, and the ARP exchange succeeds; the driver closes the grant.
- `baddma`: the next receive buffer points at the kernel's sentinel page; the gateway's reply produces one recorded write fault of 0038 on that page, which stays unchanged, and the driver ends with -300.
- `cancel`: a driver cancelled with both engines running is released by the kernel.
- `exit`: a driver that exits after the exchange with the grant open is released.

The oracle requires six grants, each released after a proven stop, three ARP replies in the log, the requests and replies in the capture, equal counts at the start and the end and no other refusal or quarantine. `noiommu` omits the VT-d unit (the grant is refused for the absent DMAR) and `control` builds without `KERNEL_NIC`; in both the arp case must fail and no frame from the guest's MAC may reach the network.

| Case | Build | Result on 2026-12-19 |
|---|---|---|
| whpx | debug, `KERNEL_NIC=qemu KERNEL_IOMMU=qemu`, local worktree of `cf622548` plus this change | pass: 4 requests and 4 replies captured (the baddma reply is captured before its DMA faults) |
| tcg | same | pass |
| noiommu | same | pass: refused absent DMAR, no frame from our MAC |
| control | debug, `KERNEL_IOMMU=qemu` only | pass: the arp case fails, no frame from our MAC |

Traces and captures are under `target/ad24/` and `target/runs/`.

## Observed differences

- CR's bit 0 (BUFE) reads 1 on QEMU: in C+ mode the legacy receive buffer is always empty. The first simulator left it 0, so the probe's evidence diverged from QEMU at its poll; the simulator now models it and the evidence was regenerated.
- QEMU finishes a reset before the first CR read; the simulator takes three reads. Traces compare values, not read counts.
- QEMU compresses a second fault while one is pending, so the bad DMA case shows one recorded fault although the device retried.

## Eve offline checks (#644)

The [guest harness](../tools/scripts/test_ad24_guest.py) separates three checks. None demonstrates an independently written driver.

- The restricted transport probe compiles [author.rs](../tools/fixtures/ad24/author.rs) with only the SDK source from `cf622548` in a fresh directory. Its RAM disk contains only that executable and its launch line. The SHA-256 manifest in `target/ad24guest/inputs.json` records the inputs and image. With `restrict=on`, the probe requests two separate one-byte exchanges at 10.0.2.4:8244 and tries unforwarded port 8245. The fixed per-connection [QEMU guestfwd command](https://github.com/qemu/qemu/blob/master/qemu-options.hx) uses the host interpreter and this script. No guest data selects a command or destination. Windows QEMU 11.1.0 under WHPX accepted the rule but reported `Slirp: fork_exec: Failed to execute helper program (No such file or directory)`. All three calls returned E_IO on 2026-12-20. The negative port alone cannot establish isolation when the positive control fails.
- The scripted fallback uses the [AD15 local scenario](../tools/scripts/test_ad15_ui.py) on a disposable disk with the read-only AD17 SDK. Its TLS fixture listens on loopback. QEMU uses `restrict=off` for this trusted mock only. It has a synthetic credential and no remote build endpoint. The script supplies a sample application, cancels a local build and retries. The sample stays uninstalled and unexecuted.
- Host controls reject extra files and substituted inputs. Synthetic trial observations check a revision and executable digest, an AD22 grant and release, an ordered ARP request and gateway reply, the supervisor's reply report and continued peer progress. They exercise missing, stale, substituted and silent candidates. The receipt and logs are simulated. The trial with a real receipt and a separate VT-d boot is under [Guest-written driver](#guest-written-driver).

### Scripted build evidence

**Archived run.** On 2026-12-20 WHPX run `20261220-015104-24768-0` at `bbba1104` recorded four mock exchanges. The retained log and disk corroborated the patch, cancellation report and successful retry (53,048-byte ELF). That run checked the overlay after boot and never observed the workspace between attempts. The separate restricted probe failed in run `20261220-014210-34964-0`.

**Repaired checks.** The [offline commands](Commands.md#durability-ahci-usb-audio-and-the-network-device) now build both modern RAM disks solely from the freshly built fixture executables and their launch line. Neither the original tree nor a patch overlay contributes files to those images. Before each boot the harness compares every byte with the expected RedSea volume and checks the full drive C inventory, including the installed applications left by setup. There must be no previous Local workspace. The supervisor creates it during the second boot.

Before sending the first patch the mock reads Local and requires only the SDK's `tos.rs`. Before build 2 and again after its cancellation, before authorizing the retry, it requires exactly that file and the scripted `main.rs`. This excludes output, dependency and linker scratch files. After build 3 it checks the ELF, application manifest and build record against the source and SDK, then compares the receipt with a second disk read after shutdown. The serial oracle requires the ordered patch result, direct builder cancellation, rustc and Wild exits and the builder's own success line. The run IDs, serial and image hashes, file inventories, SDK digest and attempt 3 receipt are in `target/ad24guest/scripted/inputs.json` on success.

### Driver-free staging and separate trial controls

The [trial harness](../tools/scripts/test_ad24_trial.py) runs the [baseline command](Commands.md#durability-ahci-usb-audio-and-the-network-device) from a clean detached checkout of `cf622548f0b275c1fd915dddb33210771f4120dd`. The platform, SDK, agent, Wasm runtime and local builder come from that commit. The current checkout supplies the host harness and test fixtures. In a first restricted q35 boot, a [grant-only process](../tools/fixtures/ad24/request.rs) with the supervisor's device right must get E_NOENT for 00:07.0 while the peer responds and the capture stays empty. This control has no authoring disk.

The installer uses a fresh RedSea image built from the read-only 5.03 extraction and the detached baseline's patches. A fixed zero CDate and 16 MiB of free space give SHA-256 `2370110207a6f165f13818e8b81602fe28db906fd49d254f30138af4b9774ae2`. The harness passes this image explicitly, checks the boot copy, requires a successful Test event and clean halt, then verifies slot A against the installer kernel and image. It checks the slot again after staging and records the disk digest at both boundaries.

Staging starts with an empty data partition on a disposable installed image. The [setup supervisor](../tools/fixtures/ad24/setup.rs) installs only Agent, wasi and build. This boot has no NIC. Namespace 2 is the read-only baseline SDK. The workspace contains the baseline SDK's `tos.rs`, a [task brief](../tools/fixtures/ad24/Task.txt) and [neutral device notes](../tools/fixtures/ad24/Device.txt). The harness checks the full installed inventory and records the SDK and pin digests, kernel, image, workspace, harness, QEMU arguments and run identities in `target/ad24trial/<run-directory>/stage.json`. No model is contacted. This stages the inputs without starting an authoring session.

The current checkout runs three separate restricted QEMU controls with the [trial supervisor](../tools/fixtures/ad24/trial.rs) and AD6 peer. The missing holder and stock fixture without VT-d must produce no frames. Without VT-d the kernel must report absent DMAR and the holder must report E_NOENT for its grant. The stock fixture with VT-d must send one request, receive the matching gateway reply, report both MACs, release the grant with a proven stop and invalidation, and leave the peer and resource counts intact. Both AD24 runners require complete Ethernet PCAP records through EOF, including for empty captures. Each control has its own RAM disk, capture and JSON record. Only this test side uses the existing NIC support.

### Restricted mock transport and offline session preflight

On Windows QEMU 11.1.0 the [TLS probe](../tools/fixtures/ad24/transport.rs) uses a socket character device with `reconnect-ms=1000`. The user network has `restrict=on`, IPv6 disabled and one forwarding rule from 10.0.2.4:8244 to a synthetic TLS listener bound to 127.0.0.1. The destination comes only from the listener. No host command is spawned. This qualifies the one-connection limitation described in [AD14](AD14-Bridge.md) for this specific backend. The older command-mode probe remains blocked.

Two fresh client configurations must verify the fixture certificate and receive different expected replies on separate connections. Each connection's E_LIMIT retry loop has a 120-second bound. The outer 150-second VM timeout covers the entire probe. In run `20261220-034041-21848-0`, the two successful TCP SYNs were about 30 seconds apart. The earlier 20-second retry bound expired before the second connection. QEMU emitted a WSAEventSelect warning even on successful runs.

The capture must show two different guest source ports with SYN-ACKs on the forwarded route and resets for the unused port 8245 and gateway 10.0.2.2:8244. The listener, guest results, capture and serial log are checked together. Each probe builds its own `Transport.ELF` and records its image, `transport.json` and capture in a separate directory under `target/ad24guest/`. This shows local TLS reachability for the tested routes only.

The separate [offline session](../tools/fixtures/ad24/session.rs) starts from the approved stage manifest digest, verifies the baseline, pins, neutral files, staged disk and read-only SDK, and works on an exclusive copy. The supervisor supplies a fixed sample containing the new session identifier and asks the installed local builder to compile it once. There is no NIC. The controller requires a read-only SDK mount and exactly three process starts in order. The supervisor identifies the session and attempt, the builder reports the local SDK on drive L, and the runtime reports successful compiler and linker exits. The controller checks the identifier in the source and ELF, verifies the manifest and build record and repeats disk, SDK and artifact checks when consuming the receipt. A failed check, cancellation or consumption closes the attempt. The output is `preflight.json` under `target/ad24trial/` in the detached checkout.

### Provider protocol preflight

The [provider fixture](../tools/fixtures/ad24/provider.rs) runs in another disposable copy of the approved stage, with the pinned SDK mounted read-only. The [mock command](Commands.md#durability-ahci-usb-audio-and-the-network-device) compiles the baseline AD15 Agent with its existing `session_test_ca` setting and installs it as Author. It uses only the test CA and public fixture token. The original Agent remains installed to apply the patch. Only the supervisor and Author are supplied as boot images. No host driver or trial image is mounted.

The controller checks the exact AD15 system instructions, session identifier, task and device notes before accepting the first Messages request. Three TLS connections to the one forwarded mock carry a new `main.rs` patch, a local build and an acknowledgement. Only the source request is eligible for a future provider call. The controller supplies the build and stop instructions locally. It checks the conversation prefix and workspace before each reply and compares the resulting files with a second read after shutdown. It requires exactly the supervisor, Author, patch tool, builder and Wasm runtime in order. AD15 reports the work as unverified because the sample deliberately stops before install and test. The harness independently checks the local build and records the exchanges, capture digest, image and receipt in `provider.json`. Neither the mock nor the earlier offline sample can authorize a trial.

The AD24 listener allows 30 seconds for the TLS handshake and request together, 8 KiB of headers and 128 KiB of body with one Content-Length. The complete reply including any introduction must fit in 32 KiB. The controller checks the rendered patch and build results through the final `@end`, including the tool locations, byte counts and output. It verifies the full workspace, manifest and build record before acknowledging the build.

The host-only `AnthropicOnce` sender reconstructs the approved first turn for `claude-sonnet-5-5` with default effort, no thinking option and a 4,096-token output limit. It estimates cost from the exact serialized bytes at the AD20 rates and rejects estimates over USD 5. A host review callback can inspect the session ID, stage digest, bytes, approval digest and estimated debit. The digest binds the fixed endpoint, model, API version, baseline, approved stage, session and request bytes. The host must supply a private, persistent SQLite ledger with exactly one matching `approval` row, an unexpired integer `expires` in Unix seconds and a null `debit`. Only the mock provisions an approval here.

Cancellation before admission leaves the approval unused. Admission commits the debit in microdollars before asking the host credential callback for a key. Competing submissions, interruption and restart cannot reuse the debit. The sender makes one HTTPS POST to the fixed Anthropic Messages endpoint with certificate and hostname checks, without redirects or retries. It rebuilds headers locally and accepts only a complete text stream ending in `end_turn`. It suppresses transport error details and rejects a key echoed in the returned text.

The sender starts a 60-second monotonic budget before admission, within AD15’s 120-second exchange. Credential lookup and HTTPS run in one spawned process. The controller stops and joins the worker on cancellation or expiry. The worker watches the controller’s process sentinel and the same absolute deadline while waiting for permission to start. The controller sends permission only after the spawn returns successfully and it rechecks cancellation and expiry. A startup interruption closes the pipe and stops any child before credential lookup or submission. If the controller dies or the deadline expires, that thread exits the worker immediately. The credential callback must release the Python interpreter lock while blocking so the watcher can run. Any committed debit survives. The response must use HTTP/1.1 with one Content-Length or plain chunked coding, including the terminating zero chunk and empty trailer section. The limits are 16 KiB of transfer metadata, 4 KiB per line and 512 KiB of event data. Duplicate fields, chunk extensions, trailers and close-delimited bodies fail closed.

The worker requires isolated Python with tracing, profiling and HTTP debug output off. The mock uses a temporary ledger, an in-memory socket and a dummy key. It exercises CPython’s HTTP request writer and checks that a test audit hook sees the dummy key in `http.client.send`. Host audit hooks can see the full send bytes. Use only a trusted host without request capture or diagnostic hooks that record them.

### ChatGPT plan control

Before any consent request, run `--plan-preflight` from the detached baseline.
It checks the copied disk against the approved stage, including the installed
Agent, wasi and build binaries and the inputs in `Local`. It boots without a
NIC and launches the current production Author on that project. Author must
report that it is locked and sees the local SDK. After Author exits, the
supervisor builds a session-specific sample through the installed tools.
The host checks the process sequence, reads the disk after shutdown and
exports the source, manifest, build record and ELF alongside the receipt.
The sample cannot be admitted as a candidate.

Both plan controls launch `Author :ad24-build-only Local`. The supervisor
selects this mode before any model input. It requires the local SDK and
discards the remote build profile. The workspace parser checks filenames
and arguments before dispatch. Author permits list, read, search, SDK
documentation, diagnostics, a versioned patch of `main.rs` alone and
`build App 1`. Every other call is refused before launching a process or
asking for permission. Neither a saved task nor a new prompt changes the
mode. Both request formats describe the restricted tools and stop at the
local build. A denied call is recorded as refused on its first save, before
any admission wait. A restart therefore cannot turn it into an operation
with unknown effects. Restricted sessions use `Local.AD24` for history and
require the `ad24-local 1` header before decoding a record. This replaces
the ordinary header without changing the size bound. The marker distinguishes
formats and does not authenticate the disk. Ordinary Agent launches retain
their usual tools and `Local.WRK` format.

The preflight first boots a separate copy without the SDK. Even with a
remote build profile configured, Author must reject that launch and a
wrong project. Ordinary Agent must still resume the seeded completed task.
On a separate SDK copy, Author must reject ordinary history placed at
`Local.AD24` unchanged, resume a marked record and resume its own rewrite.
On the clean SDK copy the restricted launch must start fresh. The synthetic
session checks the saved refusal at each tool notice, rejects permission
prompts and checks that the ordinary record stays byte-for-byte unchanged.
Patch and build notices must each appear once between the corresponding
exchange and result. Kernel events keep their own strict order.

`--plan-panel` opens a visible disposable QEMU window without a NIC. It
accepts the production preflight receipt for run `20261221-010323-31844-0`
by SHA-256. Preserve its directory, the approved stage, the matching run
directory and the baseline SDK. The command checks the earlier sample build
against its disk, serial trace, compiler arguments and linked bytes. It
boots a fresh stage copy with that kernel and read-only SDK. Only the
standalone Agent Panel and the pinned production Author are in the launch
image. The panel installs Author and opens `Author :ad24-build-only Local`.
The offline panel ignores account, task and pointer actions. The host
checks that Ctrl+K, text and Enter are ignored, then compares the visible
status pixels in `panel.ppm` to the successful guest draw before sending
Ctrl+Q. A missing frame, early exit, timeout or forced stop fails the run.
The host checks the process sequence and complete file inventory.
The launcher checks the full expected commit against the clean harness
before staging. It exports that commit's tree outside the checkout and
builds Panel, TLS and desktop dependencies there. Later checkout edits
cannot select another build source or relabel the receipt.
`plan-panel.json` records the captured commit and tree, Panel and TLS inputs,
frame digest, read-only SDK copy digest and QEMU arguments. Recreate the
launch with the command in [Commands](Commands.md), never the used disk.

`--plan-rehearse` uses the same inputs with the pinned network kernel from
run `20261221-010420-38364-0`. It copies only the kernel from that run.
The preflight Author remains pinned for the earlier build evidence. The
rehearsal builds a separate production-root Author with `ad24_routes` from
the reviewed tree. Its receipt records both hashes. Its fixed TCP routes
ignore callback address hints. QEMU user networking stays restricted with
three guest forwards and no default router. The rehearsal opens an SDL
display and checks the locked Local pixels before sending any test keys.
If the entire status area is still black, the monitor requests fresh captures
within the original ten-second deadline. Any other pixel mismatch stops the
launch. The monitor tries the old Ctrl+L shortcut and checks that
Ctrl+K, text and submission are ignored. It verifies the locked Local pixels
and network lease before typing a fresh sequence compiled into this panel.
The panel drains queued keys before accepting one Ctrl+K. The sequence
guards against early keystrokes. It cannot authenticate the keyboard source
against a host that can inspect the panel binary. The monitor opens the
ChatGPT page, simulates expiry and closes with Ctrl+Q. It never starts
the helper or pairs. Back, a second lock or a terminal notice disables
account actions. A revocation warning survives later status messages and
is reported to the host before panel exit even without another draw.
The receipt's kernel hash is checked against the archived EFI image.

After the locked screen check and arming sequence, both rehearsal and
explicit sign-in-only mode send Ctrl+K once through the QEMU monitor.
The launcher requires the current attempt's open event followed by the
account draw notice before helper startup or relay admission. Both records
must end in a newline. The launcher waits for any partial record to finish
within the same ten seconds. A cancellation, fault or exit already buffered
with the draw stops startup. Later cancellation follows normal cleanup.
Early, duplicate or mismatched events stop the launch. The operator still owns
pairing, browser sign-in and consent. Use the link printed at Browser ready.

The host binds one loopback listener per route. Rehearsal refuses
non-loopback destinations. With explicit sign-in-only opt-in and a verified
commit, the operator path selects an owned,
one-shot helper over a private connected socket pair for `10.0.2.4:47823`, and
`auth.openai.com` and `api.openai.com` over HTTPS for `10.0.2.5:443` and
`10.0.2.6:443` respectively. The host checks public IPv4 answers before
connecting by number. The operator checks DNS before the synthetic VM
starts and resolves both names again for the panel. Only the second set of
answers is used. Each resolver process has 30 seconds for both names and
accepts at most 16 answers each. A failure records the phase and reason on
stderr and in the run's `operator-dns-error.txt`. Before opening a
public socket the relay requires one complete ClientHello in a single TLS
record within five seconds. OpenSSL inspects a copy and aborts at the
server name callback. Only the original bytes go upstream, and only for the
matching route. TLS, HTTP path selection and hostname verification stay in Author.

Each relay belongs to one VM and can be armed once. A failed upstream
connection does not cancel later cleanup. Cleanup permits at most two new
auth connections in 91 seconds. Invalid admission, timeout, VM exit or
explicit disarm closes the listeners and active sockets. The host tests
exercise this budget synthetically. The launcher builds Panel and Author
with one fresh attempt ID, separate from the monitor sequence. After the
screen check only the panel's Ctrl+K event opens the account page. Author
signals each allowed connection and the transition to cleanup. Only fixed
events tagged by process number and attempt ID can advance the relay.
No task, credential, pairing code or token belongs in those events.
Focus loss or cancellation ends new work. After ten minutes the monitor
requests account lock with Ctrl+L even for an idle signed-in panel. The
panel handles this lock-only command during key draining and acknowledges
it only after sending the lock to Author. Cancellation and
expiry reserve up to 45 seconds for a pending grant and 91 seconds for
cleanup. A late ready notice cannot restore access. Only ready before
cancellation followed by confirmed revocation yields an operator PASS.
The host checks the complete lifecycle transcript after VM exit, including
records following the first terminal notice. Browser Cancel and validated
access denial count as cancellation. Malformed callbacks and other provider
errors cannot establish cancellation. The receipt distinguishes cancellation,
failure and unconfirmed revocation.
The host reports uncertain cleanup even on exit.
The operator path requires explicit sign-in-only opt-in. The harness checks
the supplied full commit ID against the clean checkout and verifies the
pinned preflight and approved stage before starting the VM.
It never types a login, accepts browser consent or submits a task.

The separate route probe uses only synthetic loopback responders. It checks
all three forwards, a second connection to the auth route, a wrong port,
the host gateway and two off-subnet addresses against a packet capture.
The host test repeats both HTTPS routes three times and cancels an active
relay. This checks transport reuse without exchanging tokens or making requests.
The rehearsal panel boot has no live upstream. The helper's AD24 consent page describes
sign-in only and keeps the pairing code check. Its normal command is unchanged.
Before using `--plan-operator`, complete independent review and final checks
on that commit, confirm prior disconnection and obtain fresh operator consent.
Rehearsal does not verify live consent or remote revocation.

### One-response local build

The separate `--plan-build` command requires `--authorize-one-local-build`,
the reviewed commit, the pinned stage and preflight, and fresh browser consent.
Only this live mode admits one Responses connection after verified sign-in.
Author sends the fixed Task.txt and Device.txt prompt to the ChatGPT plan
model of D40.
It accepts one native patch creating main.rs and chooses the local App 1
build itself. No second response, refresh, installation or execution is allowed.
Completion or refusal requests a lock. Ctrl+K cancels in Eve. Cancellation
closes the source connection even during its TLS handshake and leaves the
auth route available for revocation. Author may report a pending request or
completion before it reports that it stopped. A cancelled build with confirmed
sign-out records `cancelled-revoked` and produces no build receipt. When the
compiler or linker refuses the source, the outcome is `build-failed-revoked`.
Every ending copies `main.rs` to `records/` in the run directory. `attempt.json`
lists its digest when no build receipt exists. This mode does not retain the compiler output.
`attempt.json` starts with unconfirmed revocation and retains the admission
count on forced teardown. Confirmation requires a complete, consistent
lifecycle transcript, the panel closure notice and a clean VM exit.
The transcript pairs every kernel `proc N start` note with the next
`proc.start` event and every termination with its `proc.end` event; other
output such as `win N closed` may come between a termination and its event,
but no process start, termination, process event or `ad24`/`operator` record.
Panel is process 1 and Author process 2. After Author reports
`completed`, it may launch Patch (3), then Build (4) only after Patch
succeeded, and WASI (5) only while Build runs. Build cannot end before
WASI. Author reports `built` only after all three tools succeeded and
sends no record while a tool runs. Termination numbers must be canonical
decimal or `0x` hexadecimal without leading zeros. The families
`proc N: ad24`, `proc N: operator` and the `proc.start` and `proc.end`
events are reserved: a malformed, misplaced or unpaired record fails the
transcript.
The receipt counts admitted source connections. It checks
the accepted source digest against Local, the compiler and linker arguments,
the process sequence, the ELF and the build record. A ready account adds
only a canonical single-slot ChatGPT.ID registration to the allowed inventory.
Before consent the guest may have created only a host record. Both operator
modes record a `registered` event after the verified account is saved.
Cancellation between that event and readiness preserves the registration
without authorizing a source request. The reader checks at most 2048 bytes
and reports only the classification.

`--plan-build-rehearse` uses the loopback sign-in fixture and test certificates.
It checks the fixed authenticated request, a single synthetic streamed patch,
refusal of other commands, local compilation and linking, and one revocation
without refresh. Its receipt cannot establish live authorization.
Panel discards keys that arrive before it has redrawn the account screen. Both
build rehearsals therefore send each pairing key after the redraw of the last
one. They stop with an error if a redraw does not follow within 10 seconds or
an extra one appears (#816).
Use the same independent review, final checks and disconnection requirements
as for sign-in. A failed attempt grants no retry.

The [offline plan command](Commands.md#durability-ahci-usb-audio-and-the-network-device)
uses the [Agent Panel adapter](AD34-Subscription-Paths.md#agent-panel) on a fresh
copy of the baseline stage. The pinned baseline predates that adapter. The
harness builds Author from the current Agent with `siwc_fixture`. The kernel,
patch tool, local builder and read-only SDK stay on the baseline. The supervisor
supplies the panel’s private sign-in message for an empty synthetic account.
The guest connects only to the restricted loopback fixture. There is no
browser approval, API key or live provider in this command.

The fixture receives the session identifier, task, device notes, workspace
instructions and tool schema. Follow-up requests include the source patch,
its diff and the local build output. The fixture supplies a small sample
containing the session identifier. It checks the native call IDs, exact tool
results and workspace after each operation. After the build it requests
another Agent, launch, test, install, a different build and an ELF patch.
Each must return a refusal with no child process or workspace change.
The controller checks sign-out,
the process sequence and the source, build record and ELF after shutdown.
The resulting `plan-mock.json` records a synthetic build and cannot authorize
a candidate boot. Live authorship still requires an approved direct plan
session, browser consent and independent receipt review before any separate
VT-d trial.

### Multi-turn work session

`--plan-session` lets Eve work on `main.rs` until the driver is done. It
requires `--authorize-work-session`, the reviewed commit, the pinned stage and
preflight, and fresh browser consent. There is no limit on turns or total
time. `--plan-build` keeps its one-response contract above. Panel and Author
receive `ad24_plan_session` in addition to `ad24_plan_build`, and the host uses
a separate attempt class. The rehearsal with the synthetic provider passed in
QEMU on 2026-12-22 at `fa48dd01`. The host tests use synthetic transcripts and
sockets.

**First live session.** The user ran it on 2026-12-22 at `5c4620f1` (run
`tmpirsvw1vt`). `gpt-6.3-astra` at medium effort wrote the driver in 10 exchanges
without a fault or a token refresh. It read the task, the device notes and
`tos.rs`, wrote `main.rs`, revised it once and built it at the first attempt.
Sign-out was confirmed. An offline recheck derived the build binding again from
the disk and replayed the serial transcript. It matched the receipt. QEMU printed
`failed to WSAEventSelect()` warnings, as it did in the rehearsal that passed.
The session does not run the driver. Its later trial is under
[Guest-written driver](#guest-written-driver).

| Artifact | SHA-256 |
|---|---|
| `plan-session.json` | `f3d3cdbcb6af96a56eda5a84e9b52c46ac6f1820f6ea865bef964cf95fdf7d45` |
| `main.rs` | `46bcce54f58a5df07a53c2fa2a7a5386479fe242136e471c8100aa9038adeb8c` |
| `App.ELF` | `7822772f583213ba9e1392bf8f4f72188e631a5266effff46c43cd7df68b1b75` |
| `serial.log` | `04866d73f5c5375e2e6a5c9fb37fdf0d7ef6c1ef0f662c7735039d91dff1572e` |

These invariants hold at every step:

- Author can only list, read, search, read SDK documentation, read
  diagnostics, patch `main.rs` with a version, and build App 1 locally. Every
  other call is refused and recorded. The driver is never installed or run.
- One browser sign-in covers the session. Only the ChatGPT plan is used, with
  the model and effort of D40.
  There is no API key path in this mode.
- Each exchange and each token refresh needs its own `ad24` record and
  receives one relay connection. A connection without a record ends the attempt.
- Author sends no `ad24` record while a tool runs. One reply starts at most one
  tool, and that tool starts at most one child.
- Author reports `built` only when Eve claims completion with `@done` and the
  last successful patch was followed by a successful build. The host also
  checks the source digest, build record and ELF on the disk.
- Every ending goes through the same account lock and revocation as the
  one-response mode. Unconfirmed revocation is always reported.

"Done" means that Eve says so and that the last source builds. It does not mean
that the driver works, because this mode runs nothing.

The user confirmed these behaviours on 2026-12-22:

1. At the plan's usage limit the session stops and signs out. It does not wait.
2. Five consecutive faults end the session. A failed build is not a fault.
3. A stopped session does not resume. The next one starts from a fresh disk.
4. "Done" is Eve's claim plus a successful build of the last source. Eve receives
   no trial results.
5. A lost token refresh reply ends the session, and revocation is reported as
   unconfirmed.

| Bound | Work session |
|---|---|
| Exchanges and time | No total. The host prints each exchange number |
| Work record | 64 exchanges and 512 KiB in the format. Author starts the next record after 56 exchanges or 256 KiB |
| One exchange | 540 seconds, including the wait for the previous TCP connection |
| Raw reply | 4 MiB. The decoded text and arguments keep the 32 KiB limit |
| Sign-in | 600 seconds in the browser, 1800 seconds for the locked project |
| Silence | 900 seconds without an Author record requests the lock |
| Faults | Five in a row end the session, with 10, 20, 30 and 40 second pauses |
| Serial log | 16 MiB. The lock is requested 1 MiB earlier |
| Sign-out | Two connections in 91 seconds, after at most 45 seconds for a refresh |

The guest TCP stack holds a closed connection for about 30 seconds, so each
exchange takes at least that long. The host resolves the two provider
addresses once, before sign-in.

Author reports these states. Any state may also end with a stop record.

| State | Meaning | Next |
|---|---|---|
| `ready` | Signed in | `source`, `renew` |
| `renew` | The access token expires within the exchange limit. One auth connection | `renewed`, `fault` |
| `renewed` | The new tokens replaced the old ones | `source`, `fault` |
| `source` | One Responses connection | `completed`, `fault` |
| `completed` | A valid reply arrived. One tool may run | `source`, `renew`, `built` |
| `fault` | The exchange failed and can be retried | `source`, `renew` |
| `built` | Completion was claimed and checked | `cleanup` |
| stop record | The session ended without completion | `cleanup` |

The stop records are `cancelled`, `deadline`, `transport`, `response`, `limit`
(the plan refused more usage), `renewal` (the refresh failed after the request
was sent), `storage` (a work record could not be saved), `stalled` (five faults
ended by an unusable reply or call) and `stopped`. Five faults that end with a
failed exchange report that exchange's reason instead of `stalled`. The first one is kept as
`author_failure` in `attempt.json`.

A fault is a failed exchange, a reply that breaks the tool protocol, a refused
or unsuccessful call other than a build, the same failing call repeated on
unchanged files, a reply with neither a tool nor `@done`, or `@done` without a
current build. A build that was refused, or that Author stopped before it
exited, is also a fault. A successful tool, a successful build or a build that
exited with an error resets the count. The builder also exits with an error when
its own time limit passes or the compiler runtime cannot start, so these count
as failed builds, not as faults. Eve receives the reason and continues. After an
unusable reply or invalid call, the retry contains a fixed message about the call
format, or the handoff request again if that was the exchange. It never contains
the refused text. An uncertain patch stops the session.

Failures are handled as follows:

- **Ctrl+K** cancels an exchange, a pause or a running tool, then signs out.
  It also works after another key was pressed on the signed-in page.
- **Refresh.** The old refresh token stays valid until the refresh request is
  sent. A failure before that point is a fault. If the reply is lost after that
  point, the replacement token is unknown. The session ends with `renewal`, and
  revocation stays unconfirmed. Cancellation waits for a refresh in progress
  and revokes the new token.
- **HTTP 401** forces one refresh. A second 401 in a row ends the session.
- **Usage limit.** HTTP 429 or a usage-limit event ends the session with
  `limit` and signs out. The session does not wait for the limit to reset.
- **Record change.** Author asks Eve for handoff notes and runs no tool from
  that reply. It saves the finished record as `Local.AD24.<n>`, then starts a
  record with the task and the notes. The notes are model text, never
  instructions to the host. A failed save ends the session with `storage`.
- **Failed build.** Eve reads the output and continues. A build is successful
  only with exit 0 and complete output.
- **Host or VM loss.** The attempt keeps unconfirmed revocation. A new session
  starts from a fresh stage copy and does not resume the earlier disk.

Eve receives the output that the local builder relays, at most 12 KiB for each
build. The pinned builder compiles with `--error-format=short`, so each error is
one line with its file, line, column and message, without labels or
suggestions. A line reports any output beyond the limit. The work record keeps
the same text.

After the VM exits, the host copies each work record, the last `main.rs` and the
output of the last build to `records/` in the run directory, also when the
session did not complete. `attempt.json` always lists the digests and contains
the last build's status and output. A completed session also has them in
`plan-session.json`, which exists only after every host check passed. The outcome is `ready-revoked` for a completed
session, `stopped-revoked` when Author ended it and `cancelled-revoked` when the
operator did. `plan-session.json` also contains the exchange and refresh counts and the build binding. `--candidate` accepts
this receipt as well as `plan-build.json`.

`--plan-session-rehearse` uses the loopback sign-in fixture and test
certificates. The synthetic provider refreshes the token once, sends a source
with a compile error, reads the diagnostics, corrects the source, builds it,
sends one malformed call and claims completion. The fixture changes records after four exchanges.

### Candidate trial

`--candidate` boots the ELF from one live `--plan-build` or `--plan-session` run
behind VT-d. `--host` checks it with synthetic receipts and boots. The driver of
the first live session passed [its trial](#guest-written-driver).
The command contacts no provider and needs its own operator authorization
after independent review of the build receipt. The operator supplies the
SHA-256 of the receipt retained from that review and the reviewed
harness commit. The digest is the approval, so a saved file alone cannot
authorize a launch.

These invariants hold before any boot:

- The receipt matches the retained digest and names its own run directory.
  It records a live run, the expected model, a local build and confirmed
  revocation. `attempt.json` and the serial log agree with it. A `--plan-build`
  receipt has exactly one source request. A `--plan-session` receipt has at least
  one, a successful last build and the work records that are on the disk. A
  directory with both receipts is refused.
  A rehearsal, cancelled, forced or unconfirmed attempt is refused.
- The build began from the approved `cf622548` stage (user decision 2026-12-21). The result disk and SDK
  match their recorded digests. `Local` holds only the neutral inputs, the
  guest's `main.rs` and the build outputs. An extra source file is refused.
- The ELF is read again from the disk when it is consumed. It must match the
  receipt and must differ from the stock driver.

| State | Event | Next state |
|---|---|---|
| none | Every receipt, attempt, stage, disk and workspace check passes | built |
| none | Any check fails | none, with no boot |
| built | The `absent` control fails | built, with no candidate boot |
| built | Consumption with the exact binding | closed, candidate booted once |
| built | Mismatched binding, changed disk, stock ELF or cancellation | closed, with no candidate boot |
| closed | Any further use | refused |

The `absent` control runs first with the same kernel, supervisor and peer but
no holder. It must report the missing holder and capture no frame while the
peer answers. The candidate must then complete the exact ARP exchange, release
its grant after a proven stop and leave the peer and resource counts intact.
Its kernel, supervisor and peer must match the control. The reviewed harness is
checked again before each receipt is saved.
Only that result writes `candidate.json`. A failed candidate leaves
`absent.json` and its run directory without a passing receipt. A hung candidate
ends at the VM deadline. Interrupting the command also stops QEMU.

The fixture uses `intremap=off`, so this would be the first untrusted ELF
granted a DMA-capable device, on a VT-d unit without interrupt remapping. The
host records its packets.

The state belongs to one controller process. Each later invocation repeats all
checks and needs its own authorization. It can boot the same reviewed ELF
again but cannot request another provider turn. The trial does not cancel a
running candidate inside the guest. The `cancel` case of the
[NIC gate](#tests) covers that kernel path with the stock driver only.

### Guest-written driver

Eve wrote [main.rs](../tools/fixtures/ad24/eve/main.rs) in the
[first live session](#multi-turn-work-session) and built it inside the guest. The
file is kept byte for byte, so it has no `SAFETY` comments and is not
formatted. The host tests compare its digest and run it against the
[simulator](#simulation-of-eves-driver). No gate builds it for the guest or boots it.

The user approved one trial. It ran on 2026-12-22 under WHPX from `051e6d9b` and
passed. The first boot had no driver. It reported `trial absent` and captured no
frame. The second boot ran Eve's executable. The capture holds two frames: the
ARP request for 10.0.2.2 and the reply of the gateway. The driver reported
52:55:0a:00:02:02 and exited with 0. The kernel closed the grant and freed its
one page. The peer passed in both boots, and frame and handle counts returned to
their start values. Kernel, supervisor and peer were the same in both boots.

| Artifact | SHA-256 |
|---|---|
| `candidate.json`, run `20261222-112722-20508-0` | `70fbe2352edf9fc980bb953349f9084345cf9bf9138849347c6fa660bb64e409` |
| `candidate.pcap` | `7466d09ebdbe5c9a9a7de46256b3236412ce2e593815c525703f26d8ebd6936c` |
| Serial log of that run | `cb09dbbf41d8b5da347992c95e363e6aefa648907d10d1c62ccf776d968bfd6e` |
| `absent.json`, run `20261222-112708-20508-0` | `459361f12cc2db3ef53fdfaa6fd5d9bab72ac6748ba708d721f77cc8c8c7c563` |
| Serial log of that run | `d0a211a47af70c05c804ad019744d3700a6728c77e3f90c587cfb09e7ee7124b` |

These are not shown:

- More than one exchange or one boot. The trial ran once, under WHPX. There was
  no TCG run.
- A fault, a cancellation or a crash of Eve's driver. The [NIC gate](#tests)
  covers those cases with the host agent's driver only.
- A bad DMA address from Eve's driver. It made none, so the trial does not test
  its confinement.
- Interrupt remapping. The VT-d unit ran with `intremap=off`.
- Any hardware. This is QEMU's model only.
- Work without prepared notes. Eve received the task, the device notes and
  `tos.rs`. The device notes name the registers and the descriptor format.

<a id="simulation-of-eves-driver"></a>
**Host simulation.** `cargo test -p klib --test ad24_eve` compiles `main.rs`
unchanged and runs it against the simulator of the host agent's driver. The test
crate stands in for `core`, so each volatile access goes to the simulator by
address. [tos.rs](../tools/fixtures/ad24/eve/tos.rs) stands in for the SDK. The
driver must ask for exactly one page of DMA memory. A device DMA outside that
page is a recorded fault. A CPU access outside the page or the registers stops
the test. Every run must exit with 0, write one message, close the grant
and leave the controller off. The cases are:

- The ARP exchange, with the request compared byte for byte.
- No reply, a transmit and a reset that never complete, another hardware version,
  another MAC address, no grant, no DMA memory and another command. Each is
  reported as a failure.
- Replies with one changed field, and a reply after them that wraps the ring.
- Six malformed receive descriptors.

The simulator follows the same summary of the model as the host agent's driver.
It is not independent evidence of how the device behaves. The datasheet (Rev. 1.5
of 2001/12/06, Rx Status Descriptor, page 71) puts the receive error summary (RES)
at bit 20 and the watchdog error (RWT, a frame over 4096 bytes) at bit 21. RES
covers CRC, RUNT, RWT and FAE and is valid only with LS set. Linux's `8139cp.c`
agrees on both bits. A FIFO overflow (FOVF) is bit 22 and is not part of RES. Eve's
driver checks bit 20. `klib::rtl8139` refuses a frame with any of the three bits
set. QEMU 11.1's model sets none of them, so only the host tests cover these
checks.

**Earlier live attempts.** Two one-response attempts came before the session.
Each started from a fresh copy of the same stage and SDK, and both signed out.

| Attempt | Harness | Result |
|---|---|---|
| `tmp_c56wlky`, 2026-12-21 | `9aaca6b3` | One source request. Author stopped before a reply was accepted. No source or build |
| `tmp1w3fscso`, 2026-12-22 | `7aef4b52` | Eve sent a `main.rs` of 7070 bytes. `rustc` refused it with exit 1. No executable |

The serial log of the second attempt has the digest
`a3d749ad51b89185c5f56e2a2d79858cfd8f12e3950efffd9b193edbddfd13f2` and its
`main.rs` `22939cf42ac5b3896187856e5e4a29bebe30d580e592fc56927610d13b9b8663`. That
mode did not keep the compiler output. These boots had no AD6 peer. The trial of
the later driver is the first with one.

### One operator-authorized turn

Provider access and independent authorship remain unverified for this path. Require independent review of the exact harness commit and explicit operator authorization before using [`--provider-once`](Commands.md#durability-ahci-usb-audio-and-the-network-device). Use a dedicated, clean harness checkout, separate from the detached guest baseline. Verify it against the independently retained full commit ID before starting Python and prevent writes or checkout changes through receipt capture. The controller and spawned worker check the host HEAD, clean status and script bytes. These checks cannot prevent code replacement between checks or before import. The mock accepts the same revision for offline verification.

1. Use the approved stage and a fresh directory name under a private persistent local parent outside both checkouts. The command reserves the directory exclusively with mode 0700 (Windows requires Python 3.13 or later and a filesystem enforcing ACLs). On the first valid exchange it publishes `proposal.json`. Check the harness revision, session, stage, pinned offer, exact UTF-8 bytes of the decoded `body`, body SHA-256 and debit. Independently recompute `approval_id` before authorizing.
2. Privately deliver the attempt-specific input defined by `operator_credential` only for this proposal. Create a new regular file directly in the reserved directory with inherited private Windows permissions or POSIX mode 0600. Use one printable ASCII token of 1 to 512 bytes with optional LF or CRLF. Never link, reuse or move an existing input. Keep the input and its location out of logs, arguments, environment, guest and shared evidence.
3. Atomically rename a closed, self-contained SQLite database into that directory as `approval.db`. Use `CREATE TABLE approval(digest TEXT PRIMARY KEY, expires INTEGER NOT NULL, debit INTEGER)` and only the approved digest, expiry and null debit described above. Admission must reach the final pre-commit check strictly before 40 seconds from publication, within the sender’s 60 seconds. The harness never creates a live approval.
4. The worker reads and unlinks the private input after debit. After success, failure or interruption ensure the worker has stopped and remove any residual private input before retaining the proposal and ledger. Stop on any error, refusal, safety block or interruption. Treat an uncertain debit as spent and never reset or replay it. A failed build grants no further turn.
5. Check `provider.json` against the proposal, first exchange and ledger. The receipt’s `submission` records the exact body without headers, its SHA-256, approval digest and committed debit in microdollars. The controller independently checks the local build after shutdown. The [candidate trial](#candidate-trial) does not accept this receipt. It admits only a `--plan-build` receipt.

## Limits

- The guest agent's driver has passed one boot only. [What that does not show](#guest-written-driver) is listed with the result.
- No interrupts, as in AD22: the driver polls. Only the normal-priority transmit queue is used.
- The kernel checks only the base of other functions' BARs, not their sizes, when it refuses a shared page; firmware never places a BAR across another's.
- Physical validation follows Phase 8 and AD21 (D31); the RTL8125B (#634) needs its own register table and quirks.
- The fixture's VT-d unit runs with `intremap=off`, as AD22's does: a holder that points a buffer at the interrupt address range is not shown to fault. Interrupt remapping, or a case that proves such a write faults, belongs to AD22's follow-up before any real device.
- A holder that unlocks CR9346 can change the MAC or configuration registers; the release locks CR9346 again but does not restore them. The next holder's workbench probe then reports the changed MAC, so the change shows rather than passing silently.
- In the `control` build the refusal is `E_NOENT` because no grantable function has the requester 00:07.0; the oracle also requires that the kernel logs nothing about the NIC. Only whpx and tcg prove the driver works once the device is admitted.
