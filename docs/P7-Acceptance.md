# P7 modern-driver acceptance

This is the acceptance record of phase 7 ([#30](https://github.com/AMisljenovic/templeos-rs/issues/30)). The phase's done-when, "installs to and boots from an NVMe disk with USB input in QEMU", is met, and every row of the [acceptance matrix](P7-Acceptance-Matrix.md) passed on the integrated `main` at `c36e9b6` on 2026-12-10. That revision holds every phase 7 driver and the two follow-ups #190 (USB failure fixtures, PR #218) and #209 (HD Audio follow-ups, PR #215). Every boot ran under QEMU 11.1.0 with `-accel whpx`, one QEMU at a time, on image files under `target/` only. No physical disk was touched.

Support is for QEMU only. Each driver admits only QEMU's device model, and only in its development build (`KERNEL_NVME=qemu`, `KERNEL_AHCI=qemu`, `KERNEL_USB=qemu`, `KERNEL_HDA=qemu`); a default build refuses every controller. Validation on physical machines is phase 8, which is postponed (D16).

## How it was run

Each step below is one command, run from the repository root on a clean checkout at `c36e9b6` (every `run.json` records `dirty: false`), with `TOS_QEMU_ARGS`, `TOS_TEST_HC` and every `KERNEL_*` selector cleared between steps, `CARGO_BUILD_JOBS=4` and `TOS_RUNS_KEEP=1000`. The scripts set their own QEMU arguments (`-accel whpx` and the devices); `test_kernel_diff.py` ran with `TOS_QEMU_ARGS="-accel whpx"`, because without it the script runs under TCG, which fails on `main` too ("Testing" in [CLAUDE.md](../CLAUDE.md)). Each step's output ended with the line quoted under "Result".

| Matrix row | Command | Boots | Run IDs | Result |
|---|---|---|---|---|
| M3, M4 NVMe | `py -I tools/scripts/test_nvme.py` | 10 | `20261210-043341-11492-0` to `20261210-043746-11492-0` | `nvme runs ok` |
| M3, M5 AHCI | `py -I tools/scripts/test_ahci.py` | 12 | `20261210-043811-23940-0` to `20261210-044252-23940-0` | `ahci runs ok` |
| M6 xHCI, M7 HID | `py -I tools/scripts/test_usb.py` | 18 | `20261210-044316-3324-0` to `20261210-045024-3324-0` | `usb runs ok` |
| M8 HD Audio | `py -I tools/scripts/test_hda.py` | 11 | `20261210-045050-23456-0` to `20261210-045609-23456-0` | every case `ok` |
| M10, M11 install and installed boot | `py -I tools/scripts/test_install.py` | 8 | `20261210-045641-25140-0` to `20261210-045958-25140-0` | `install runs ok` |
| M9 power | `py -I tools/scripts/test_power.py` | 5 | `20261210-050021-9704-0` to `20261210-050136-9704-0` | `power ok` |
| Kernel boots | `py -I tools/scripts/test_kernel.py` | 15 | `20261210-050151-5168-0` to `20261210-050929-5168-0` | `kernel boot ok` |
| Reference state | `py -I tools/scripts/test_kernel_ref.py` | 1 | `20261210-051117-23896-0` | `kernel matches the original: 54 facts` |
| Differential | `py -I tools/scripts/test_kernel_diff.py` | 1 | `20261210-051214-1772-0` | `kernel differential run ok: 46 programs` |
| Suite, Rust kernel | `py -I tools/scripts/test_kernel_suite.py` | 7 | `20261210-051304-25520-0` to `20261210-052610-25520-0` | `163 ran, 7 skipped of 171 tests; 1 did not run to their end` (Titanium, I31) |

Every boot in these ranges ended without a timeout except the Titanium chunk (`20261210-052610-25520-0`), which stalls by design (I31). The suite's seven skips are BattleLines' body (#177, I53), `MPRadix`, `LoadTest`, `MPPrint`, `Lock`, `Interrupts` and `CPURep`, which need a second core, on this one-core run; phase 6 ran them at 2 and 4 cores ([P6-Acceptance.md](P6-Acceptance.md)). The per-boot `run.json`, `serial.log` and screens are kept locally under `target/runs/` and `target/suite/`; they are not in git.

The same driver steps (NVMe, AHCI, USB, HD Audio, install, power) and the three kernel gates also passed earlier the same day at `9d6fb10`, before #190 and #209 merged (runs `20261210-004237-21812-0` to `20261210-011520-16432-0`, and `20261210-043226-22680-0` for the differential set under WHPX). The two installs at `9d6fb10` and `c36e9b6` are the two repetitions of the installed NVMe boot on fresh images that M11 asks for; each install is booted twice in turn.

After a rebase onto `0ed56bc`, which changed gated files (the display and `holyc` statement changes of other pull requests, none of them a phase 7 driver), the short check passed: the kernel build, both clippy lines and one differential boot under WHPX (`20261210-054425-18352-0`, `kernel differential run ok: 46 programs`).

## What each row proved

- **NVMe (M4).** Read, write with flush and an out-of-range throw on the GPT fixture; the host check of the image; `persist=P7-NVMe-persist-ok` read back in a second QEMU process; a blank disk kept; a default build refused (`nvme: refused, firmware quiescence unproven`); a corrupt table mounting nothing with the image's SHA-256 unchanged; and the five injected faults (`timeout`, `frozen`, `cid`, `status`, `offline`), each ending as specified.
- **AHCI (M5).** The same fixture on `ich9-ahci` under `-M pc`: write with flush, a 300 KiB file over 128 KiB bounce transfers (`large=1`, then `large reboot=1` in the second process), `persist=P7-AHCI-persist-ok`, default-build refusal, a corrupt GPT, a blank disk, a non-QEMU disk model, and six injected faults including a failed flush.
- **xHCI (M6).** Enumeration of keyboard and mouse, hotplug (`generation=4`), descriptor, timeout and STALL faults with device-local refusal, a bad device isolated, the slot budget refused and retried once after a removal, default-build refusal, and the nine #190 fixtures: malformed events, a frozen clock and a disconnect during a transfer take the controller offline with `quarantine=` and the desktop running; the reconnect window refuses the stale attempt, then admits the new device.
- **HID (M7).** A USB-only desktop (`i8042=off`, `keyboard: no PS/2 controller`): a terminal opened with `<CTRL-ALT-T>`, a computation typed (`hid=42`), key repeat (52 characters for a two-second hold), `<CTRL-ALT-C>` breaking a loop, shift released over a keyboard reconnect (`low=97`), mouse movement and buttons, a button released over a mouse disconnect; and a failed first keyboard report recovered by re-enumeration. PS/2 input stays the default path in every other set-up.
- **HD Audio (M8).** A 250 ms, 440 Hz square and sine tone in the WAV capture (frequency 440.04 Hz and 439.99 Hz, silent after the stop), a silent case, an early stop, a missing codec, the mixer-off codec and QEMU's `ich9-intel-hda` controller (8086:293e) refused, a default build refused, and injected timeout, frozen-clock and stop faults. `Snd` stays the PC speaker.
- **Power (M9).** `Reboot` on `-M pc` (i8042) and `-M q35` (reset register 0xCF9), `PowerOff` on both through S5, and `PowerOff` refused with SCI_EN clear, with the drivers of this revision built in.
- **Install and installed boot (M10, M11).** An install stopped before the protective MBR and its recovery, refusals of an installed disk, a too-small disk and a non-blank disk with unchanged hashes, and two boots of the installed image alone (`run_kernel.run(esp=False)`, no FAT ESP from the host) on `q35` with `i8042=off` and USB input only. Both boots load the installed `BOOTX64.EFI` (SHA-256 `4b71bdec…49d07`, equal to the rebuilt kernel), mount the RedSea data partition from NVMe and write `C:/P7Persist.TXT`, generation 1 and then 2; `check_install.py` reads the result independently.

## Supported devices and limitations

| Area | Supported in QEMU | Not supported or not tested |
|---|---|---|
| NVMe | QEMU's `nvme` model, 512-byte blocks, one namespace, GPT with a RedSea partition as drive C | Any other controller (refused, no firmware-quiescence proof), 4096-byte namespaces (no compatibility drive, G8) and a controller without a volatile write cache (G7): host tests only, not run in QEMU |
| AHCI | QEMU's ICH9 AHCI (8086:2922, subsystem 1af4:1100), one SATA disk `QEMU HARDDISK`, under `-M pc` | Other controllers and disks, ATAPI, more than one disk; on `q35` the built-in controller carries the runner's ESP |
| xHCI | QEMU's `qemu-xhci`, full- and high-speed keyboard and mouse ports, hotplug | SuperSpeed devices, hubs, explicit PSI, recovery of an offline controller, real controllers |
| HID | USB boot keyboard and mouse into the existing key and mouse paths, key repeat, `<CTRL-ALT>` keys | Debugger input over USB, keyboard LEDs, Pause |
| HD Audio | QEMU's `intel-hda` with one `hda-duplex` codec, one bounded tone at boot | `Snd` on HD Audio, other codecs or controllers |
| Power | Table-only reset and S5 on QEMU `pc` and `q35` | Triple-fault and PCI-configuration reset paths, AML-computed `_S5_` |
| Install | `NVMeInstall()` onto a blank QEMU NVMe image, boot from it without another disk | Any physical disk; other target media |

## Not run

- The reference suite (`tos_suite.py`) was not rerun. It starts seven reference VMs at once, beyond this task's single VM lane, and the original did not change; the reference results stand on its saved run, [OSTestSuite-Reference.md](OSTestSuite-Reference.md), not on a run at `c36e9b6`. The suite's pass criterion (I31) is that each test runs to its end, which the Rust kernel's run above shows.
- The host gates (`cargo test`, `cargo fmt`, both clippy lines) were not rerun at `c36e9b6`. They stand on the runs and CI of the merged driver pull requests; this record changes documentation only, and `gate_overlap.py --gates` lists no gate for it.
