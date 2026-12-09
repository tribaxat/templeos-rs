# P7-close: modern-driver acceptance matrix (preparation)

This is the preparation slice of [issue #30](https://github.com/AMisljenovic/templeos-rs/issues/30). It lists, for every phase 7 driver and outcome, the acceptance criteria, the command or VM set-up that proves it, the QEMU device arguments, the evidence to keep and the current status. It was written against `origin/main` at `3425bb1` on 2026-12-08. No VM, QEMU process or build ran for it, and it does not complete any phase 7 task.

Phase 7 is done when the kernel "installs to and boots from an NVMe image with USB input in QEMU" ([Implementation-Plan.md](Implementation-Plan.md), phases 6 to 8 outline). Issue #30 adds four criteria:

- Record AHCI and NVMe persistence, USB keyboard/mouse, HD Audio and power behavior.
- Repeat installed NVMe boot with USB-only input under QEMU.
- Run compatibility gates and publish supported device/limitation matrix.
- Record exact validation evidence and update affected implementation/phase documents without marking unrelated work complete.

## Status words

- **Merged**: on `main`. Merged host logic is not driver acceptance; every row below says which part is merged.
- **PR open**: an unmerged pull request. Its contents are pending evidence, never accepted behaviour. The head SHA is the one seen on 2026-12-08.
- **Not started**: no merged code and no open pull request.
- **Existing command**: listed in "Commands" of [CLAUDE.md](../CLAUDE.md) and present in `tools/scripts/`.
- **Proposed command**: written in a merged or open document, never run. Proposed commands depend on files or guest code that do not exist yet; each row names what is missing.

## Matrix

### M1 PCI contract (shared by M4 to M8)

| Item | Content |
|---|---|
| Issue | Shared prerequisite of [#23](https://github.com/AMisljenovic/templeos-rs/issues/23), [#24](https://github.com/AMisljenovic/templeos-rs/issues/24), [#25](https://github.com/AMisljenovic/templeos-rs/issues/25), [#27](https://github.com/AMisljenovic/templeos-rs/issues/27) |
| Criteria | From [P7-PCI-Host.md](P7-PCI-Host.md): serialized scan and probe ownership, exclusive persistent claims, quiescent BAR sizing, restricted identity-mapped MMIO with an uncached policy. From PR #100: owned Command stages `enable_decode`, `enable_master`, `disable_master`, `disable`, each with readback and sticky offline on failure. |
| Proof | Host: `cargo test -p klib` (the `pci` tests and `klib/src/pci/command_tests.rs` of PR #100). Kernel: `test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`; the `-machine q35` set-up of `test_kernel.py` already checks that the MCFG table is found. |
| QEMU devices | None beyond the gate set-ups. Each driver row exercises PCI with its own device. |
| Evidence | Cargo test output; `target/runs/<id>/run.json` and `serial.log` of the gate boots. |
| Status | Merged: host decoders (#89), runtime ownership, BAR probing and UC mapping (#92). PR open: [#100](https://github.com/AMisljenovic/templeos-rs/pull/100) at `d5c3aef`. The P7-PCI-Host.md kernel VM gates are recorded as pending. |

### M2 DMA contract (shared by M4 to M8)

| Item | Content |
|---|---|
| Issue | [#24](https://github.com/AMisljenovic/templeos-rs/issues/24), shared with #23, #25, #27 |
| Criteria | From [P7-DMA-Integration.md](P7-DMA-Integration.md): pinned, 4 KiB aligned, physically contiguous DMA memory, allocated fallibly and checked against the controller's address width; at most 1 MiB pinned per the shared budget (AHCI 33 and xHCI 112 pages, HDA unassigned); defined publication and consumption order; quarantine on an unproven stop. No controller is touched before an accepted admission route. |
| Proof | Host: `cargo test -p klib` (`klib::dma` tests of PR #111, among them `carve_exact_and_bounds` and `carve_refuses_overlaps`). Kernel: the NVMe "No admission route" oracle below, then the compatibility gates. |
| QEMU devices | `-device nvme,...` as in M4 for the refusal oracle. |
| Evidence | Serial line `nvme: refused, firmware quiescence unproven bdf=..` with no claim, BAR probe or MMIO after it. |
| Status | Merged: the contract document (#96). PR open: [#111](https://github.com/AMisljenovic/templeos-rs/pull/111) at `37730a4` (reservation and NVMe admission refusal). Open gate: no admission route is accepted, so every controller is refused. |

### M3 Block device and GPT

| Item | Content |
|---|---|
| Issue | [#22](https://github.com/AMisljenovic/templeos-rs/issues/22) |
| Criteria | "Preserve existing RAM/RedSea behavior while defining read/write/flush/error semantics for disk drivers"; "Validate GPT headers, ranges and checksums against malformed and truncated image fixtures"; "Document DMA/MMIO ownership and driver test invocation before AHCI/NVMe consumers". |
| Proof | Existing: `cargo test -p klib --lib gpt::` (41 tests; `--list` shows every fixture ID of [P7-Block-Readiness.md](P7-Block-Readiness.md)), `cargo test -p klib --test dsk` (16 tests, including the GPT mount and its drive bounds), and RAM drive `B` unchanged under the three kernel gates; see "Acceptance status" in P7-Block-Readiness.md. Proposed, with the first driver: the virtual-disk fixture of P7-Block-Readiness.md ("Proposed virtual-disk integration fixture"), which needs `mkgpt.py` (does not exist) and the hardware dispatch in `klib::dsk`. |
| QEMU devices | The M4 or M5 disk arguments with a GPT image; degraded images G-hdr-crc, G-both-crc, G-trunc, G-grown. |
| Evidence | Serial GPT summary (disk GUID, `L`, `N`, partitions, degraded state); host comparison of `disk.img` against the independent generator; image hashes before and after. |
| Status | Merged: readiness contract (#68), GPT parser (#71), read-only block layer and G-redsea (#72), GPT RedSea mounts with Rust-owned drive bounds that never auto-format (#81). The contract criteria of #22 are met on the host (P7-Block-Readiness.md, "Acceptance status"). Handed to the first driver (M4, then M5): device side table, hardware dispatch, write/flush path and the virtual-disk fixture. |

### M4 NVMe

| Item | Content |
|---|---|
| Issue | [#24](https://github.com/AMisljenovic/templeos-rs/issues/24) |
| Criteria | "Initialize emulated NVMe controller, queues and namespace"; "Validate queue/data lengths and DMA ownership; bound completion and error paths"; "Read/write/flush disposable NVMe image and verify persistence after reboot". |
| Proof | Proposed, from P7-DMA-Integration.md ("NVMe QEMU fixture and oracles"): `qemu-img create -f raw target/p7-nvme/run-001/disk.img 64M`, then `py -I tools/scripts/mknvme_fixture.py target/p7-nvme/run-001/disk.img` (does not exist), then two separate `run_kernel.py` runs on the same image: `TOS_QEMU_ARGS="-accel whpx <devices>" py -I tools/scripts/run_kernel.py 120`. Variants: `write-cache=off`, `mdts=2`, `logical_block_size=4096,physical_block_size=4096`, no NVMe device. |
| QEMU devices | `-drive if=none,id=nvm0,format=raw,cache=writeback,file=target/p7-nvme/run-001/disk.img -device nvme,serial=p7nvme0,drive=nvm0,logical_block_size=512,physical_block_size=512,write-cache=on`. `cache=unsafe` is forbidden. |
| Evidence | Serial lines `nvme: bdf=…`, `vs=1.4`, `mqes=2047 to=15 dstrd=0`, `sn=p7nvme0`, `mdts=7 max=262144`, `nn=256 vwc=1`, `ns1 blocks=131072 blk=512`, `flush ok (command)`; CRC32 of LBAs 0-1099 and 4096-4695; host CRC of the untouched ranges; both runs' `run.json` and image SHA-256 before and after. |
| Status | Merged: host register, queue, Identify and PRP logic (#76, [P7-NVMe-Host-Logic.md](P7-NVMe-Host-Logic.md)). PR open: #111 adds `kernel/src/nvme.rs` with the refusal only. Not started: initialization, I/O, flush, persistence runs. |

### M5 AHCI

| Item | Content |
|---|---|
| Issue | [#23](https://github.com/AMisljenovic/templeos-rs/issues/23) |
| Criteria | "Discover and initialize an emulated AHCI controller"; "Bound commands, DMA buffers, transfer sizes and waits; expose read/write/flush and failures"; "Read/write/flush a disposable disk image and verify contents after reboot". |
| Proof | `py -I tools/scripts/test_ahci.py`: the NVMe GPT/RedSea fixture on QEMU's `ich9-ahci`, with the two-boot oracle of M3 (write and flush, host check of the text and of every byte outside the partition, second QEMU process reads it back), a 300 KiB request split over 128 KiB bounce transfers, default-build refusal, corrupt and blank images, and five injected faults. |
| QEMU devices | `-M pc -device ich9-ahci,id=ahci -drive file=<img>,format=raw,if=none,id=ahcidisk,cache=writeback -device ide-hd,drive=ahcidisk,bus=ahci.0,serial=p7ahci0,write-cache=on`. The driver takes the first controller with a SATA disk. On `q35` the built-in controller carries the runner's ESP, so a `KERNEL_AHCI=qemu` boot on `q35` would choose it (reads only, no GPT) and not the fixture; the acceptance uses `pc`. |
| Evidence | Serial lines `ahci: admitted QEMU`, `ahci: SATA port=...`, `ahci: 1 of 2 partitions mounted`, `ahci: offline reason=...`; host image comparison; `run.json` of every boot. Run IDs are in the PR. |
| Status | Implemented: command model (`klib::ahci`) and QEMU-only driver (`kernel::ahci`), [P7-AHCI-Host.md](P7-AHCI-Host.md). F2 is resolved (final LBA `2^48-2`). DMA budget 33 pages. Hardware admission stays open (G4). |

### M6 xHCI and USB enumeration

| Item | Content |
|---|---|
| Issue | [#25](https://github.com/AMisljenovic/templeos-rs/issues/25) |
| Criteria | "Define reusable transfer and device-lifecycle contract before HID consumers"; "Enumerate emulated devices with bounded descriptors, rings and completion timeouts"; "Handle malformed descriptors, disconnect and transfer failure without kernel corruption". |
| Proof | Proposed, from [P7-USB-Integration.md](P7-USB-Integration.md) ("Exact future fixture using existing tools"): `run_kernel.run(timeout=120, keys=None)` with `TOS_USB_TEST='v1:observe'` (selector not implemented) and a QMP endpoint for `device_del`/`device_add` hotplug. |
| QEMU devices | `-machine pc-q35-11.1,usb=off -accel whpx -smp 1 -nic none -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off -qmp tcp:127.0.0.1:18250,server=on,wait=off`. Empty-controller and no-controller variants. |
| Evidence | AD2 records `ready usb.controller`, `ready usb.ready`, `test usb.<case> pass|fail` (no guest emits them yet); `run.json` `guest_events`; serial log; QMP transcript. |
| Status | Merged: readiness contract (#67), rings and lifecycle (#73), command and control builders (#80), integration design (#97). Not started: kernel xHCI driver, fault selector, AD2 emitter for USB. |

### M7 USB HID keyboard and mouse

| Item | Content |
|---|---|
| Issue | [#26](https://github.com/AMisljenovic/templeos-rs/issues/26) |
| Criteria | "Decode supported keyboard/mouse reports into existing input messages"; "Validate reports and handle reconnect, held modifiers and button transitions"; "Operate the desktop with USB-only input while retaining PS/2 fallback". |
| Proof | Proposed, from PR #102's `docs/P7-HID-Integration.md` section 5: `TOS_QEMU_ARGS="<F1..F4>" py -I tools/scripts/run_kernel.py 150`. F1 USB-only, F2 USB and PS/2, F3 empty xHCI (PS/2 fallback), F4 no USB (existing gates). The modifiers oracle reuses `test_kernel.py`'s `DBG_KEYS`, which needs a harness entry point that does not run every gate. |
| QEMU devices | F1: `-accel whpx -machine q35,i8042=off -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off`. F2: the same with `-machine q35`. F3: `-machine q35` and the xHCI controller only. |
| Evidence | `run.json` with `keys_typed: true` and `timed_out: false` on F1 (HMP `sendkey` reaches only `usb-kbd` there); the `DBG` steps in order in `serial.log`; mouse evidence still needs an oracle (HMP `mouse_move` or QMP `input-send-event`, unspecified). |
| Status | Merged: boot-report decoding (#77, [P7-HID-Host-Logic.md](P7-HID-Host-Logic.md)). PR open: [#102](https://github.com/AMisljenovic/templeos-rs/pull/102) at `2e4f5f4` (docs only). Not started: kernel transport, key repeat, LEDs, Pause, `ms.rs` split. Blocked on M6. |

### M8 HD Audio tone

| Item | Content |
|---|---|
| Issue | [#27](https://github.com/AMisljenovic/templeos-rs/issues/27) |
| Criteria | "Initialize one supported emulated HD Audio codec/controller and document supported path"; "Generate the intended square-wave/tone behavior with bounded DMA and waits"; "Stop playback cleanly and retain PC-speaker compatibility where available". |
| Proof | Proposed, from PR #103's `docs/P7-Audio-Integration.md`: `TOS_TEST_HC=tools/scripts/probes/HdaTone.HC` (does not exist) and `py -I tools/scripts/run_kernel.py 20`, writing a WAV per case into a fresh `target/audio-fixtures/<case>/`. Negative cases: absent codec, absent controller, PC speaker alone. |
| QEMU devices | `-accel whpx -M pc -audiodev wav,id=hda_wav,path=<case>/audio.wav,timer-period=1000,in.voices=0,out.voices=1,out.fixed-settings=on,out.frequency=48000,out.channels=2,out.format=s16 -device intel-hda,id=hda,bus=pci.0,addr=06.0,msi=off -device hda-duplex,id=codec,bus=hda.0,cad=0,audiodev=hda_wav,mixer=on`. PC speaker: `-audiodev wav,id=spk_wav,path=<case>/speaker.wav,out.fixed-settings=on,out.frequency=48000,out.channels=2,out.format=s16 -global isa-pcspk.audiodev=spk_wav`. |
| Evidence | The captured WAV (duration, frequency, stereo, silence before and after stop), serial controller and codec identity, route and format, stop result; `run.json`. A WAV from an absent-device case is not tone evidence. |
| Status | Merged: protocol and bounded PCM helpers (#78, [P7-Audio-Host.md](P7-Audio-Host.md), decision I39). PR open: [#103](https://github.com/AMisljenovic/templeos-rs/pull/103) at `be0ac92` (docs only). Not started: kernel driver, `HdaTone.HC`. HDA's DMA budget is unassigned. |

### M9 ACPI reset and power-off

| Item | Content |
|---|---|
| Issue | [#28](https://github.com/AMisljenovic/templeos-rs/issues/28), closed |
| Criteria | "Validate and use supported ACPI reset mechanism with explicit fallback behavior"; "Establish table-only power-off feasibility without introducing a full AML interpreter"; "QEMU reset/power-off tests prove clean termination and unsupported cases fail clearly". |
| Proof | Existing: `py -I tools/scripts/test_power.py` (five boots under WHPX: `Reboot` on `-M pc` and `-M q35`, `PowerOff` on both, `PowerOff` refused with SCI_EN clear). Host: `cargo test -p klib` (`klib::acpi`). |
| QEMU devices | `-M pc`, `-M q35`, set by the script. |
| Evidence | Logged reset or S5 path, no panic, QEMU exit code, per-boot `run.json`. |
| Status | Merged (#74, decision I38). Not run under QEMU: the triple-fault and PCI-configuration reset paths. Re-run on the integrated `main` with the drivers present, because the new drivers will own devices that are active when reset or S5 is entered. |

### M10 Install and reboot from an NVMe image

| Item | Content |
|---|---|
| Issue | [#29](https://github.com/AMisljenovic/templeos-rs/issues/29) |
| Criteria | "Create or select GPT/EFI and data volumes inside a disposable image only"; "Install boot assets and durable data, then boot from the installed NVMe image using USB input"; "Exercise persistence and interrupted/invalid installation; preserve a recoverable image". |
| Proof | `tools/scripts/test_install.py` ([P7-Install.md](P7-Install.md)): an install interrupted before the protective MBR, its recovery, refusals of an installed disk, a too-small disk and a default build with unchanged image hashes, a retained `last-good.img`, the independent reader `tools/scripts/check_install.py`, and the persistence file `C:/P7Persist.TXT` (generation 1, then 2). |
| QEMU devices | M4's NVMe arguments on the candidate image, plus F1's USB devices for the installed boot. The source ESP (`fat:rw:<run>/esp`) must be absent at the installed boot (PI-14). |
| Evidence | Before and after images and hashes, every submitted write, GPT and FAT readback results, generation bytes after reboot, which ESP supplied the loaded executable, USB-only input evidence, `run.json`. |
| Status | Implemented by #29 (`kernel/src/install.rs`, `klib::install`); evidence in [P7-Install.md](P7-Install.md), "Evidence". |

### M11 Installed NVMe boot with USB-only input (the phase 7 exit)

| Item | Content |
|---|---|
| Issue | [#30](https://github.com/AMisljenovic/templeos-rs/issues/30) |
| Criteria | "Repeat installed NVMe boot with USB-only input under QEMU". The plan's "done when" for phase 7. |
| Proof | Proposed here, not runnable today: a fresh copy of the PI-01 image, booted by OVMF from NVMe with no other disk, and the F1 USB-only input set-up. `run_kernel.py` always attaches `-drive format=raw,file=fat:rw:{run_dir}/esp` (`tools/scripts/run_kernel.py:332`), so this run needs a runner mode without that drive; see gap G1. |
| QEMU devices | `-accel whpx -machine q35,i8042=off -drive if=none,id=nvm0,format=raw,cache=writeback,file=<run>/installed.img -device nvme,serial=p7inst0,drive=nvm0,bootindex=0 -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off`. That OVMF boots `\EFI\BOOT\BOOTX64.EFI` from the NVMe ESP is an assumption. |
| Evidence | Serial lines showing the kernel loaded from the NVMe ESP and `TempleOS.IMG` or the data volume read from NVMe; the desktop reached and a terminal driven by USB keys only; `P7Persist.BIN` generation 2 read back; `run.json` and image hashes; repeated twice on fresh copies. |
| Status | The installed boot of #29 is this set-up, twice in sequence on one image (not on fresh copies): `test_install.py`, with `run_kernel.run(esp=False)` closing G1. OVMF does boot the NVMe ESP's removable-media path. The phase 7 exit run of #30 remains. |

## Compatibility-profile regression gates

These run on the integrated `main` after the last driver merges, with no extra device attached, and again with every P7 device attached where the gate allows it. They do not prove any driver; they prove that the compatibility profile still works.

| Gate | Command (existing) | Evidence |
|---|---|---|
| Rust host | `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets`, `cargo build --target x86_64-unknown-uefi`, `cargo clippy -p kernel --target x86_64-unknown-uefi` | Test counts, no warnings |
| Back end | `cargo test -p holyc --test diff` | Pass |
| Kernel boots | `py -I tools/scripts/test_kernel.py` (fifteen boots, about 6 minutes) | Pass, per-boot `run.json` |
| Reference state | `py -I tools/scripts/test_kernel_ref.py` (needs `vm/ref-base.img`) | Pass; any new key goes into `EXPECTED` with its reason |
| Differential | `py -I tools/scripts/test_kernel_diff.py` | Pass |
| Power | `py -I tools/scripts/test_power.py` | Pass |
| Suite, Rust kernel | `py -I tools/scripts/test_kernel_suite.py` (up to two hours) | `target/suite/` table, `result.md`, screens |
| Suite, original | `$env:TOS_QEMU_ARGS = '-accel whpx -m 1024'`, then `py -I tools/scripts/tos_suite.py target/reference-suite` | Per-test outcomes and screens to compare with the Rust kernel's |

`test_kernel.py` sets `TOS_QEMU_ARGS` itself for each set-up, so driver devices cannot be added to it through the environment. Reset `TOS_QEMU_ARGS`, `TOS_TEST_HC` and any selector between scenarios. A failing gate is rerun on clean `main` and under `-accel whpx` before a driver is blamed. The TCG runs and the `-m 256` set-up have failed on `main` too ("Testing" in [CLAUDE.md](../CLAUDE.md)); timing bounds are not loosened.

## Gaps

- **G1 Installed-boot runner.** Closed by #29: `run_kernel.run(esp=False)` leaves out the run's FAT ESP, so only the disks of `TOS_QEMU_ARGS` boot.
- **G2 Image generators and checkers.** `mkgpt.py`, `mknvme_fixture.py` and an independent FAT readback checker do not exist. Each must be independent of the Rust code it checks.
- **G3 Guest evidence.** No guest emits AD2 events yet ([AD2-Guest-Events.md](AD2-Guest-Events.md)); PR #95 is open for development lifecycle events. USB, HDA and NVMe oracles rely on serial lines whose names are still proposals.
- **G4 Admission.** No route for taking a controller over from firmware is accepted (P7-DMA-Integration.md, "Admission"). Until one is, NVMe refuses every controller, and AHCI, xHCI and HDA have the same open question.
- **G5 Shared budgets and service.** The 1 MiB DMA split (AHCI 33, xHCI 112 pages, HDA unassigned), the frozen-clock watchdog threshold and the CPU0 service call are not agreed.
- **G6 Input injection.** HMP `sendkey` reaches `usb-kbd` only when no i8042 exists; the mouse oracle and a `DBG_KEYS` entry point that does not run all of `test_kernel.py` are unspecified.
- **G7 Untestable in QEMU.** A controller without a volatile write cache, the triple-fault and PCI-configuration reset paths, physical No Snoop and real firmware takeover. These move to phase 8 ([#31](https://github.com/AMisljenovic/templeos-rs/issues/31)) or stay documented limitations.
- **G8 4096-byte sectors.** A 4096-byte namespace is enumerated but gets no compatibility drive (`Unsupported`, block contract). The device and limitation matrix must say so.
- **G9 VM ownership.** Every QEMU step waits for the coordinator's VM lease; per-run directories exist (AD1, issue #32, closed), but concurrent builds still share `target/x86_64-unknown-uefi`.

## Execution order once prerequisites merge

1. Merge the contracts: #81 and the rest of #22 (M3), #100 (M1), #111 (M2). Close G4 and G5 or record the development-only admission route.
2. Run the compatibility gates on that `main` as the baseline. Keep their run directories.
3. M9: rerun `test_power.py` on the baseline.
4. M4 NVMe, then M5 AHCI: the two-process persistence runs, the variants and the degraded GPT images of M3. Needs G2.
5. M6 xHCI enumeration and hotplug, then M7 HID F1 to F4. Needs G3 and G6.
6. M8 HD Audio capture and its negative cases.
7. M10 install fixtures PI-01 to PI-14 on disposable candidates. Needs M3, M4, M7, G1 and G2.
8. M11 installed NVMe boot with USB-only input, twice on fresh copies.
9. The compatibility gates and both suites on the final integrated `main`, then compare the suite tables.
10. Publish the supported device and limitation matrix: fill this document's status column with run IDs and results, and update the phase 7 entries of [Implementation-Plan.md](Implementation-Plan.md) and [RustPort-Plan.md](RustPort-Plan.md). Do not mark unrelated work complete.
