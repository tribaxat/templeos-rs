# P7-close: modern-driver acceptance matrix

This is the acceptance matrix of [issue #30](https://github.com/AMisljenovic/templeos-rs/issues/30). It lists, for every phase 7 driver and outcome, the acceptance criteria, the command that proves it, the QEMU device arguments, the evidence to keep and the status. Every row passed on the integrated `main` at `c36e9b6` on 2026-12-10, under `-accel whpx`; the commands, run IDs, results and the supported device and limitation matrix are in [P7-Acceptance.md](P7-Acceptance.md). Support is for QEMU only (D16).

Phase 7 is done when the kernel "installs to and boots from an NVMe image with USB input in QEMU" ([Implementation-Plan.md](Implementation-Plan.md), phases 6 to 8 outline). Issue #30 adds four criteria:

- Record AHCI and NVMe persistence, USB keyboard/mouse, HD Audio and power behavior.
- Repeat installed NVMe boot with USB-only input under QEMU.
- Run compatibility gates and publish supported device/limitation matrix.
- Record exact validation evidence and update affected implementation/phase documents without marking unrelated work complete.

## Status words

- **Verified**: the row's command passed on the integrated `main` at `c36e9b6`; the run IDs are in [P7-Acceptance.md](P7-Acceptance.md).

## Matrix

### M1 PCI contract (shared by M4 to M8)

| Item | Content |
|---|---|
| Issue | Shared prerequisite of [#23](https://github.com/AMisljenovic/templeos-rs/issues/23), [#24](https://github.com/AMisljenovic/templeos-rs/issues/24), [#25](https://github.com/AMisljenovic/templeos-rs/issues/25), [#27](https://github.com/AMisljenovic/templeos-rs/issues/27) |
| Criteria | From [P7-PCI-Host.md](P7-PCI-Host.md): serialized scan and probe ownership, exclusive persistent claims, quiescent BAR sizing, restricted identity-mapped MMIO with an uncached policy. From PR #100: owned Command stages `enable_decode`, `enable_master`, `disable_master`, `disable`, each with readback and sticky offline on failure. |
| Proof | Host: `cargo test -p klib` (the `pci` tests). Kernel: every driver row below claims its controller through `kernel::pci`; `test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`; the `-machine q35` set-up of `test_kernel.py` checks that the MCFG table is found. |
| QEMU devices | None beyond the gate set-ups. Each driver row exercises PCI with its own device. |
| Evidence | Cargo test output; `target/runs/<id>/run.json` and `serial.log` of the gate boots. |
| Status | Verified: host decoders (#89), runtime ownership, BAR probing and UC mapping (#92), exercised by M4 to M8 and the three kernel gates at `c36e9b6` ([P7-Acceptance.md](P7-Acceptance.md)). |

### M2 DMA contract (shared by M4 to M8)

| Item | Content |
|---|---|
| Issue | [#24](https://github.com/AMisljenovic/templeos-rs/issues/24), shared with #23, #25, #27 |
| Criteria | From [P7-DMA-Integration.md](P7-DMA-Integration.md): pinned, 4 KiB aligned, physically contiguous DMA memory, allocated fallibly and checked against the controller's address width; at most 1 MiB pinned per the shared budget (AHCI 33 and xHCI 112 pages, HDA unassigned); defined publication and consumption order; quarantine on an unproven stop. No controller is touched before an accepted admission route. |
| Proof | Host: `cargo test -p klib` (`klib::dma` tests, among them `carve_exact_and_bounds` and `carve_refuses_overlaps`). Kernel: every default-build refusal of M4 to M8, and the DMA quarantine oracles of their injected faults. |
| QEMU devices | `-device nvme,...` as in M4 for the refusal oracle. |
| Evidence | Serial line `nvme: refused, firmware quiescence unproven bdf=..` with no claim, BAR probe or MMIO after it. |
| Status | Verified: the shared reservation with per-controller caps (`kernel::dma`, `klib::dma`); admission is the QEMU-only development route of each driver, and every controller is refused in a default build ([P7-Acceptance.md](P7-Acceptance.md)). |

### M3 Block device and GPT

| Item | Content |
|---|---|
| Issue | [#22](https://github.com/AMisljenovic/templeos-rs/issues/22) |
| Criteria | "Preserve existing RAM/RedSea behavior while defining read/write/flush/error semantics for disk drivers"; "Validate GPT headers, ranges and checksums against malformed and truncated image fixtures"; "Document DMA/MMIO ownership and driver test invocation before AHCI/NVMe consumers". |
| Proof | `cargo test -p klib --lib gpt::` (41 tests), `cargo test -p klib --test dsk` (16 tests), the GPT/RedSea fixture of `tools/scripts/mknvme_fixture.py` mounted by M4 and M5 with host checks of the image, corrupt and blank images, and RAM drive `B` unchanged under the three kernel gates. |
| QEMU devices | The M4 or M5 disk arguments with a GPT image; degraded images G-hdr-crc, G-both-crc, G-trunc, G-grown. |
| Evidence | Serial GPT summary (disk GUID, `L`, `N`, partitions, degraded state); host comparison of `disk.img` against the independent generator; image hashes before and after. |
| Status | Verified through M4 and M5 at `c36e9b6` ([P7-Acceptance.md](P7-Acceptance.md)): hardware dispatch, write and flush path, persistence across QEMU processes, corrupt-table and blank-disk cases. 4096-byte sectors get no compatibility drive (G8). |

### M4 NVMe

| Item | Content |
|---|---|
| Issue | [#24](https://github.com/AMisljenovic/templeos-rs/issues/24) |
| Criteria | "Initialize emulated NVMe controller, queues and namespace"; "Validate queue/data lengths and DMA ownership; bound completion and error paths"; "Read/write/flush disposable NVMe image and verify persistence after reboot". |
| Proof | `py -I tools/scripts/test_nvme.py`: read, write with flush and an out-of-range throw on the GPT fixture, a host check of the image, persistence in a second QEMU process, a blank disk, default-build refusal, a corrupt table, and six injected faults (`KERNEL_NVME_FAULT=timeout|frozen|cid|status|offline|slow`). |
| QEMU devices | `-drive if=none,id=nvm0,format=raw,cache=writeback,file=target/p7-nvme/run-001/disk.img -device nvme,serial=p7nvme0,drive=nvm0,logical_block_size=512,physical_block_size=512,write-cache=on`. `cache=unsafe` is forbidden. |
| Evidence | Serial lines `nvme: bdf=…`, `vs=1.4`, `mqes=2047 to=15 dstrd=0`, `sn=p7nvme0`, `mdts=7 max=262144`, `nn=256 vwc=1`, `ns1 blocks=131072 blk=512`, `flush ok (command)`; CRC32 of LBAs 0-1099 and 4096-4695; host CRC of the untouched ranges; both runs' `run.json` and image SHA-256 before and after. |
| Status | Verified at `c36e9b6`, ten boots ([P7-Acceptance.md](P7-Acceptance.md)); design and earlier evidence in [P7-DMA-Integration.md](P7-DMA-Integration.md). The `write-cache=off`, `mdts=2` and 4096-byte QEMU variants were not run; a controller without a volatile write cache and a 4096-byte namespace are covered by host tests only. |

### M5 AHCI

| Item | Content |
|---|---|
| Issue | [#23](https://github.com/AMisljenovic/templeos-rs/issues/23) |
| Criteria | "Discover and initialize an emulated AHCI controller"; "Bound commands, DMA buffers, transfer sizes and waits; expose read/write/flush and failures"; "Read/write/flush a disposable disk image and verify contents after reboot". |
| Proof | `py -I tools/scripts/test_ahci.py`: the NVMe GPT/RedSea fixture on QEMU's `ich9-ahci`, with the two-boot oracle of M3 (write and flush, host check of the text and of every byte outside the partition, second QEMU process reads it back), a 300 KiB request split over 128 KiB bounce transfers, default-build refusal, corrupt and blank images, and five injected faults. |
| QEMU devices | `-M pc -device ich9-ahci,id=ahci -drive file=<img>,format=raw,if=none,id=ahcidisk,cache=writeback -device ide-hd,drive=ahcidisk,bus=ahci.0,serial=p7ahci0,write-cache=on`. The driver takes the first controller with a SATA disk. On `q35` the built-in controller carries the runner's ESP, so a `KERNEL_AHCI=qemu` boot on `q35` would choose it (reads only, no GPT) and not the fixture; the acceptance uses `pc`. |
| Evidence | Serial lines `ahci: admitted QEMU`, `ahci: SATA port=...`, `ahci: 1 of 2 partitions mounted`, `ahci: offline reason=...`; host image comparison; `run.json` of every boot. Run IDs are in [P7-Acceptance.md](P7-Acceptance.md). |
| Status | Verified at `c36e9b6`, twelve boots ([P7-Acceptance.md](P7-Acceptance.md)); [P7-AHCI-Host.md](P7-AHCI-Host.md). DMA budget 33 pages. Hardware admission is phase 8. |

### M6 xHCI and USB enumeration

| Item | Content |
|---|---|
| Issue | [#25](https://github.com/AMisljenovic/templeos-rs/issues/25) |
| Criteria | "Define reusable transfer and device-lifecycle contract before HID consumers"; "Enumerate emulated devices with bounded descriptors, rings and completion timeouts"; "Handle malformed descriptors, disconnect and transfer failure without kernel corruption". |
| Proof | `py -I tools/scripts/test_usb.py` with no argument: `normal` (enumeration and hotplug through QMP), `faults` (descriptor, timeout, STALL), `isolation`, `refusal`, `capacity`, `failures` (the nine #190 fixtures), `hid` and `hid-fault`. |
| QEMU devices | `-machine pc-q35-11.1,usb=off -accel whpx -smp 1 -nic none -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off -qmp tcp:127.0.0.1:18250,server=on,wait=off`. Empty-controller and no-controller variants. |
| Evidence | Serial lines `usb: ready port=..`, `usb: rejected port=.. reason=..`, `usb: offline reason=..; quarantine=..`, `generation=..`; the QMP transcript `usb-qmp.jsonl` in each run directory; `run.json`. |
| Status | Verified at `c36e9b6`, eighteen boots with `hid` ([P7-Acceptance.md](P7-Acceptance.md)); [P7-USB-Runtime.md](P7-USB-Runtime.md). |

### M7 USB HID keyboard and mouse

| Item | Content |
|---|---|
| Issue | [#26](https://github.com/AMisljenovic/templeos-rs/issues/26) |
| Criteria | "Decode supported keyboard/mouse reports into existing input messages"; "Validate reports and handle reconnect, held modifiers and button transitions"; "Operate the desktop with USB-only input while retaining PS/2 fallback". |
| Proof | `py -I tools/scripts/test_usb.py hid` and `hid-fault` (both part of the run with no argument): a USB-only desktop with `i8042=off`, keys and mouse events sent through QMP `input-send-event`. PS/2 stays the path of every other set-up, including the kernel gates. |
| QEMU devices | F1: `-accel whpx -machine q35,i8042=off -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off`. F2: the same with `-machine q35`. F3: `-machine q35` and the xHCI controller only. |
| Evidence | `keyboard: no PS/2 controller`, `usb: hid Keyboard port=5`, `usb: hid Mouse port=6`, `hid=42`, the typematic count, `after=42` after `<CTRL-ALT-C>`, `low=97` after a reconnect with shift held, `held dx=20`, `released2` after a mouse disconnect; `run.json`. |
| Status | Verified at `c36e9b6` ([P7-Acceptance.md](P7-Acceptance.md)); [P7-HID-Integration.md](P7-HID-Integration.md). Debugger input over USB, LEDs and Pause are not supported. |

### M8 HD Audio tone

| Item | Content |
|---|---|
| Issue | [#27](https://github.com/AMisljenovic/templeos-rs/issues/27) |
| Criteria | "Initialize one supported emulated HD Audio codec/controller and document supported path"; "Generate the intended square-wave/tone behavior with bounded DMA and waits"; "Stop playback cleanly and retain PC-speaker compatibility where available". |
| Proof | `py -I tools/scripts/test_hda.py`: square, sine and silence captured to a WAV and checked by `hda_wav.py`; early stop, absent codec, mixer-off codec, `ich9-intel-hda`, default build, and injected timeout, frozen-clock and stop faults. |
| QEMU devices | `-accel whpx -M pc -audiodev wav,id=hda_wav,path=<case>/audio.wav,timer-period=1000,in.voices=0,out.voices=1,out.fixed-settings=on,out.frequency=48000,out.channels=2,out.format=s16 -device intel-hda,id=hda,bus=pci.0,addr=06.0,msi=off -device hda-duplex,id=codec,bus=hda.0,cad=0,audiodev=hda_wav,mixer=on`. PC speaker: `-audiodev wav,id=spk_wav,path=<case>/speaker.wav,out.fixed-settings=on,out.frequency=48000,out.channels=2,out.format=s16 -global isa-pcspk.audiodev=spk_wav`. |
| Evidence | The captured WAV (duration, frequency, stereo, silence before and after stop), serial controller and codec identity, route and format, stop result; `run.json`. A WAV from an absent-device case is not tone evidence. |
| Status | Verified at `c36e9b6`, eleven boots ([P7-Acceptance.md](P7-Acceptance.md)); [P7-Audio-Runtime.md](P7-Audio-Runtime.md), decision I50. `Snd` stays the PC speaker. |

### M9 ACPI reset and power-off

| Item | Content |
|---|---|
| Issue | [#28](https://github.com/AMisljenovic/templeos-rs/issues/28), closed |
| Criteria | "Validate and use supported ACPI reset mechanism with explicit fallback behavior"; "Establish table-only power-off feasibility without introducing a full AML interpreter"; "QEMU reset/power-off tests prove clean termination and unsupported cases fail clearly". |
| Proof | Existing: `py -I tools/scripts/test_power.py` (five boots under WHPX: `Reboot` on `-M pc` and `-M q35`, `PowerOff` on both, `PowerOff` refused with SCI_EN clear). Host: `cargo test -p klib` (`klib::acpi`). |
| QEMU devices | `-M pc`, `-M q35`, set by the script. |
| Evidence | Logged reset or S5 path, no panic, QEMU exit code, per-boot `run.json`. |
| Status | Verified at `c36e9b6` with every driver built in, five boots ([P7-Acceptance.md](P7-Acceptance.md)). Not run under QEMU: the triple-fault and PCI-configuration reset paths. |

### M10 Install and reboot from an NVMe image

| Item | Content |
|---|---|
| Issue | [#29](https://github.com/AMisljenovic/templeos-rs/issues/29) |
| Criteria | "Create or select GPT/EFI and data volumes inside a disposable image only"; "Install boot assets and durable data, then boot from the installed NVMe image using USB input"; "Exercise persistence and interrupted/invalid installation; preserve a recoverable image". |
| Proof | `tools/scripts/test_install.py` ([P7-Install.md](P7-Install.md)): an install interrupted before the protective MBR, its recovery, refusals of an installed disk, a too-small disk and a default build with unchanged image hashes, a retained `last-good.img`, the independent reader `tools/scripts/check_install.py`, and the persistence file `C:/P7Persist.TXT` (generation 1, then 2). |
| QEMU devices | M4's NVMe arguments on the candidate image, plus F1's USB devices for the installed boot. The source ESP (`fat:rw:<run>/esp`) must be absent at the installed boot (PI-14). |
| Evidence | Before and after images and hashes, every submitted write, GPT and FAT readback results, generation bytes after reboot, which ESP supplied the loaded executable, USB-only input evidence, `run.json`. |
| Status | Verified at `9d6fb10` and `c36e9b6` ([P7-Acceptance.md](P7-Acceptance.md)); [P7-Install.md](P7-Install.md). |

### M11 Installed NVMe boot with USB-only input (the phase 7 exit)

| Item | Content |
|---|---|
| Issue | [#30](https://github.com/AMisljenovic/templeos-rs/issues/30) |
| Criteria | "Repeat installed NVMe boot with USB-only input under QEMU". The plan's "done when" for phase 7. |
| Proof | The installed boots of `py -I tools/scripts/test_install.py`: the installed image alone on NVMe (`run_kernel.run(esp=False)`), `-machine q35,usb=off,i8042=off`, the USB keyboard and mouse, two boots in turn writing generation 1 and then 2. Run on two fresh installs. |
| QEMU devices | `-accel whpx -machine q35,i8042=off -drive if=none,id=nvm0,format=raw,cache=writeback,file=<run>/installed.img -device nvme,serial=p7inst0,drive=nvm0,bootindex=0 -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,msos-desc=off`. That OVMF boots `\EFI\BOOT\BOOTX64.EFI` from the NVMe ESP is an assumption. |
| Evidence | `keyboard: no PS/2 controller`, `usb: hid Keyboard`, `nvme: 1 of 2 partitions mounted` (`1 of 6` since the AD19 layout, which `test_install.py` asserts now), `persist=gen1` and `persist=gen2`, the installed `BOOTX64.EFI` equal to the rebuilt kernel, `check_install.py` on the image, `run.json` without the host ESP. |
| Status | Verified: two fresh installs, at `9d6fb10` and `c36e9b6`, each booted twice from NVMe alone with USB input only ([P7-Acceptance.md](P7-Acceptance.md)). The phase 7 done-when is met. |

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

- **G1 Installed-boot runner.** Closed: `run_kernel.run(esp=False)` leaves out the run's FAT ESP.
- **G2 Image generators and checkers.** Closed: `mknvme_fixture.py` makes and checks the GPT/RedSea fixture and `check_install.py` reads an installed image, both independent of the Rust code.
- **G3 Guest evidence.** USB, HD Audio and storage oracles are serial lines, not AD2 events.
- **G4 Admission.** Each driver admits only QEMU's model in its development build; firmware takeover on hardware is phase 8.
- **G6 Input injection.** Closed: QMP `input-send-event` drives the USB keyboard and mouse.
- **G7 Not tested in QEMU.** A controller without a volatile write cache (QEMU's `write-cache=off`, host tests only), the triple-fault and PCI-configuration reset paths, physical No Snoop and real firmware takeover. These move to phase 8 ([#31](https://github.com/AMisljenovic/templeos-rs/issues/31), postponed by D16) or stay documented limitations.
- **G8 4096-byte sectors.** A 4096-byte namespace gets no compatibility drive (`Unsupported`, block contract); this is checked by host tests only and was not enumerated in QEMU.
