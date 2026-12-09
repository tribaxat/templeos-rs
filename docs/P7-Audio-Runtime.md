# P7-audio runtime: one bounded HD Audio tone on QEMU

This is the kernel slice of [issue #27](https://github.com/AMisljenovic/templeos-rs/issues/27), decision I50. It builds on the host helpers of [P7-Audio-Host.md](P7-Audio-Host.md) (I39) and the capture contract of [P7-Audio-Integration.md](P7-Audio-Integration.md). It plays one tone once at boot as a diagnostic. It is not general audio support: the HolyC `Snd` interface and the PC speaker in `kernel/src/snd.rs` are unchanged, and `Snd` never reaches HD Audio.

## Supported path

- Admission: a debug build with `KERNEL_HDA=qemu` only. Release builds and builds without the flag never touch the controller (`kernel/src/hda.rs`, `attach`). The flag is the development admission, as for NVMe (I43) and xHCI (I45); it is not hardware detection. Physical hardware is never supported.
- Controller: QEMU `intel-hda` (ICH6, PCI `8086:2668`, class `04:03:00`) with `msi=off`. Because `8086:2668` is also a real ICH6, the subsystem dword at configuration offset `0x2c` must read QEMU's `1af4:1100` through the read-only `pci::config_dword` before the function is claimed; anything else is refused with the value logged. QEMU's `intel-hda` has no property that changes its subsystem, so that refusal has no QEMU fixture; the comparison is `klib::hda::qemu_subsystem`, whose host test rejects swapped halves, Intel's own subsystem and an absent function. The controller then needs BAR0 to be a 16 KiB non-prefetchable Memory32 aperture, GCAP `0x4401`, version 1.0. OVMF has no HDA driver but its PCI bus driver leaves Command `0x0007`; `attach` claims the function and clears BME at once. MMIO is mapped UC on CPU0 before `mp::start`.
- Codec: one `hda-duplex,mixer=on` at address 0, vendor/device `0x1af40022`. After the link reset and before any DMA allocation or bus mastering, the codec's vendor ID is read through the immediate-command registers (`0x60`, `0x64`, `0x68`); any other codec, including the mixer-off personality `0x1af40021`, is refused there. Every parameter the route depends on is read back and compared with this profile: AFG node 1, DAC node 2 (stereo, 48 kHz and 16-bit supported, output amp), output pin 3 (output capable, one connection, sole source 2). Any mismatch fails the attempt.
- Route and format: DAC 2 to pin 3, stream tag 1 channel 0, `0x0011` (48 kHz, 16-bit, stereo), amp `0x4a` unmuted, pin control `0x40`; each setter is checked by its GET readback.
- Stream: output stream 4 at `+0x100`. Two BDL entries built with `klib::hda::BdlEntry`: 48,000 bytes of tone and 144,000 bytes of silence, CBL 192,000 (one second).

## DMA, waits and stop

One `dma::alloc(Owner::Hda, 48)` region, below 4 GiB and zeroed: CORB (256 entries) at `0x000`, RIRB (256) at `0x400`, BDL at `0xc00`, PCM from page 1. BME is enabled only after the rings and BDL are written. Commands are issued one at a time; each response must be the next RIRB slot, solicited and from codec 0, and ring errors or overruns fail the attempt.

Every wait has an HPET deadline (50 ms per register transition or verb) and fails on a reversed clock or on one million polls without the clock moving. It yields every 1,024 polls. The stream runs for 750 ms (100 ms in the `early` case), which leaves 250 ms of silence before the cyclic buffer would repeat. LPIB must stay frame-aligned below CBL, the stream status must show no FIFO or descriptor error, and some progress is required.

Stop clears RUN and reads it back, pulses SRST, stops CORB and RIRB, clears BME, then checks for 250 ms that LPIB and both ring pointers stay unchanged, and finally puts the link in reset. Only then are the pages freed, whether the playback itself succeeded or not. A stop that cannot be proven leaves BME cleared and the 48 pages quarantined for the boot, and nothing retries.

`start` runs once on Adam after `usb::start` and before `desk_init`, with interrupts on. It calls no HolyC code and exports nothing.

## Acceptance fixture

`py -I tools/scripts/test_hda.py [case ...]` boots, one VM at a time under `-accel whpx -M pc -smp 1`, with `-audiodev wav` (48 kHz, s16, two channels) into `target/hda/<case>-<id>/audio.wav`, `-device intel-hda,msi=off` and `-device hda-duplex`. Each boot reaches the desktop prompt, and the runner then types `Reboot;`. QEMU's `-no-reboot` exit skips the WAV backend's teardown, so both RIFF lengths stay zero. The script completes only that exact header into `audio.finalized.wav` and passes it to `hda_wav.py`, whose oracle is unchanged.

| Case | Build | Required evidence |
| --- | --- | --- |
| `square`, `sine` | `KERNEL_HDA_CASE` as named | `hda: pass`, progress, proven stop; `hda_wav.py tone` passes |
| `silence` | zero Hz | `hda: pass`; `hda_wav.py silence` passes |
| `early` | stop after 100 ms | `hda: pass` with proven stop |
| `nocodec` | no `hda-duplex` device | `absent or unsupported codec`, no DMA allocated |
| `mixeroff` | `hda-duplex,mixer=off` | `hda: codec 0x1af40021`, `unsupported codec`, no DMA allocated |
| `ich9` | `ich9-intel-hda` (`8086:293e`) | `unsupported controller`, refused before any claim |
| `default` | no `KERNEL_HDA` | no `hda:` line at all |
| `timeout`, `frozen` | injected playback timeout / frozen clock | the error, proven stop, pages freed |
| `stop` | injected stop timeout | `stop=Err("timeout")`, 48 pages quarantined |

Every case must also reach the prompt with no panic or fault.

## Evidence

Run on 2026-12-09 under WHPX with QEMU 11.1.0 and the bundled OVMF (lane 4). All nine cases passed. Each square/sine capture showed a single 250 ms active span starting at 0 ms, 440.04 Hz (square) and 439.99 Hz (sine), equal channels, peak 8,192 and a silent tail, in 741 to 749 ms captures. The silence capture had a maximum window RMS of 0. In the square run, LPIB read 149,592 bytes at the 750 ms stop.

The repository gates also passed on that head: `cargo fmt --check`, both Clippy lines warning-free, `cargo test`, the release kernel build, and `test_kernel.py`, `test_kernel_ref.py` (52 facts) and `test_kernel_diff.py` (45 programs) under WHPX. After later rebases onto the merged multi-core, AHCI and HID work (I46, I48, I49), only the quick checks were repeated. With the subsystem and immediate-command admission checks added, on WHPX lane 3: `cargo fmt --check`, the kernel build, both Clippy lines (also with `KERNEL_HDA=qemu`) warning-free, `test_run_kernel.py`, one `test_kernel_diff.py` boot (46 programs) and all eleven `test_hda.py` cases, all passing.

## Limits

- One controller model, one codec personality, one output stream, polling only. No interrupts, no input, no position buffer, no hotplug, no second attempt in a boot.
- The tone is a boot diagnostic. Routing `Snd` (or `Snd(0)`) to HD Audio remains open; the PC speaker stays the `Snd` device. No PC-speaker WAV capture was run; its code is untouched and the compatibility gates still exercise it.
- The fixture relies on a fresh QEMU/OVMF machine: no firmware audio driver, no started engine at hand-off. That is not a firmware hand-off proof for any other platform.
