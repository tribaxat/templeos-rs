# P7-audio host preparation

This is an independent preparatory slice of [issue #27](https://github.com/AMisljenovic/templeos-rs/issues/27). `klib::hda` runs without hardware under `no_std + alloc`. It does not initialize a controller, play audio or complete the issue's acceptance criteria. The kernel and its PC-speaker path are unchanged.

## Implemented contract

- Controller capability/version/state-change decoding, including reserved serial-output encoding and masking reserved STATESTS bit 15.
- CORB/RIRB models for 2, 16 and 256 entries. Reset pointers are zero; the first write uses slot 1. One unused slot distinguishes full and empty. The RIRB model's full error is a conservative software bound: real hardware does not wait for a consumer and may overwrite entries.
- Response metadata decoding and solicited-response matching by codec. RIRB has no per-entry valid bit. Only a newly published pointer slot without overrun is eligible for decoding. Zero and all-ones payloads are transport data, not validity sentinels. Reserved extended bits and codec address 15 are rejected.
- Finite observation budgets, verb words for the seven requested commands, node ranges, widget types/capabilities, pin defaults and amplifier capabilities.
- A bounded breadth-first graph walk from a DAC to a connected analog output pin. Connection lists point upstream, so the walk follows their reverse edges. It rejects duplicate nodes, missing nodes and oversized lists; visits each node once; and terminates on cycles. Inputs must already have short/long connection entries and ranges expanded. It returns node IDs, not an executable codec configuration.
- The `0x0011` PCM format, explicit little-endian 16-byte BDL entries, and interleaved signed 16-bit stereo square/sine buffers at 48 kHz. BDL construction checks this slice's 128-byte buffer alignment, full frames, address overflow and the 32-bit DMA ceiling. It neither allocates DMA memory nor makes a Rust vector DMA-safe.

Tone requests accept finite Hz in 0 through 24,000 and durations in 0 through 1,000 ms. Zero Hz fills silence, and zero duration returns an empty buffer. The maximum allocation is 192,000 PCM bytes. Allocation failure is returned. Square waves have amplitude 8,192; sine uses a range-reduced polynomial tested against the host sine function. PCM samples must be serialized little-endian for a hardware buffer. At exactly Nyquist the sampled sine is zero; this is not an audible test frequency.

The original `Snd` takes an `I8` piano-key number, with zero meaning rest (`Kernel/KMisc.HC:179-204`). The port converts a nonzero key with `Ona2Freq` and clamps a PIT divisor in `kernel/src/api/desk.rs`; `kernel/src/snd.rs` controls the gate. The new Hz helper is downstream preparation, not a replacement ABI. It does not emulate PIT divisor quantization, mute/semaphore behavior, screencast records or persistent playback until the next `Snd` call.

## Integration checkpoint

Before issue #27 can meet its acceptance criteria, a separate authorized kernel slice must:

1. Discover a supported PCI HD Audio controller, map its BAR with correct memory attributes, enable bus mastering and reset it with both finite polling and monotonic deadlines. Treat STATESTS as codec state-change evidence after reset, acknowledge it correctly, and validate the discovered codec.
2. Allocate pinned, coherent, correctly aligned physical CORB/RIRB/BDL/audio storage within GCAP's address width. Publish and consume entries with the required ordering. Handle pointer reset handshakes, RIRB overrun, controller errors, unsolicited traffic and timeouts. Serialize commands or track their ordering; codec matching alone cannot identify a verb response. Observation budgets here do not measure elapsed time.
3. Enumerate the audio function group, decode connection-list ranges, verify PCM/rate/width support (including function-group inheritance), and select the analog route. Program power states, connection selectors, converter stream/channel, pin controls and amplifier gains/mutes, including EAPD where required. A topology path alone does not guarantee a usable route.
4. Configure an output stream, CBL, LVI and BDL, run the bounded tone, and stop/reset the stream before reclaiming DMA memory. A short cyclic buffer still repeats until RUN is cleared: buffer length alone does not stop hardware. Verify both normal stop and timeout cleanup, and route `Snd(0)` to an immediate stop while retaining the existing PC speaker where available.
5. Define and run an isolated QEMU capture fixture using `-device intel-hda -device hda-duplex`, with an explicit audio backend/capture destination and the repository's OVMF setup. Record controller/codec identity, route and format, captured duration/frequency/stereo/silence, stop behavior and bounded failure logs. The exact capture command and pass thresholds remain a readiness prerequisite; this slice ran no QEMU or VM boots.

## Validation

The host gate is `cargo test -p klib`; eight HDA tests cover wire words, decode boundaries, ring wrap/full/empty, response classification, exhausted waits, graph cycles and malformed edges, maximum graph size, BDL layout/address limits, and PCM frequency/stereo/silence/duration. Repository formatting, host Clippy and the UEFI target build are also required. No test of these pure helpers proves DMA coherency, codec behavior or audible output.

Local validation on 2026-12-08 passed `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test -p klib` (103 unit tests and 9 integration tests), `cargo build --target x86_64-unknown-uefi`, and `cargo clippy -p kernel --target x86_64-unknown-uefi`. Both Clippy runs were warning-free on the final code. The TCG timing marker was absent before the heavy gates. No kernel boot gates or QEMU audio capture ran. The coordinator's independent Opus review of the exact PR head remains required.

Protocol reference: Intel [High Definition Audio Specification, revision 1.0a](https://www.intel.la/content/dam/www/public/us/en/documents/product-specifications/high-definition-audio-specification.pdf), controller registers, command/response rings, stream descriptors and codec verbs/parameters. Command and field values were cross-checked against the Linux [HDA verb definitions](https://raw.githubusercontent.com/torvalds/linux/master/include/sound/hda_verbs.h).
