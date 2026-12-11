# AD17 route 4, step T5: the SDK volume

Status: done on 2026-12-11 (issue #322, step T5 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #62, decisions D19, D24, D25 and I101). The guest sees the offline SDK as a read-only drive `L`, and `SdkChk` verifies every file of it against its manifest inside the guest. Nothing runs the compiler in the guest yet; that is T6.

## What the volume is

A GPT disk image built on the host and attached as namespace 2 of QEMU's NVMe controller, beside drive C on namespace 1. Its one partition, at block 2048, holds a RedSea file system formatted in place:

| Path | Bytes | What |
|---|---|---|
| `rustc.wasm` | 147,100,296 | The compiler for `wasm32-wasip1` with Cranelift, T1's build with T2's patch 0004 ([AD17-Route-Probe.md](AD17-Route-Probe.md)); Wasmi runs it in the guest (D25) |
| `wild.wasm` | 9,551,125 | The linker, Wild without its default features (D24, [AD17-Linker.md](AD17-Linker.md)) |
| `sysroot/lib/rustlib/x86_64-unknown-none/lib/` | 85,648,415 | `libcore`, `liballoc` and `libcompiler_builtins`, each as `.rlib` and `.rmeta` |
| `tos.rs` | 21,449 | `tools/sdk/tos.rs`, the application SDK |
| `licenses/rust/`, `licenses/wild/` | 23,108 | `COPYRIGHT`, `LICENSE-APACHE` and `LICENSE-MIT` of the two projects |
| `Manifest.TXT` | 5,951 | Every other file's SHA-256 and size, and the pins |

The image is 244,318,208 bytes (233 MiB): 242,344,393 bytes of files, the RedSea directories and bitmap, the GPT and padding to a whole MiB. The image of the files staged on 2026-12-11 has SHA-256 `f8ddd3786716c9fa589e9d92fc4a31da4910fe872345a6b09606d350e3f8852f`.

### What drives the size

The compiler is 61 % of it and the sysroot's `.rmeta` files 33 %: `libcore.rmeta` alone is 68.5 MB. The decomposition document's estimate of at least 512 MiB predates T1; T1 measured 244 MB. Two reductions were tried or considered:

- The `.rmeta` files cannot be dropped. These `.rlib` files hold only a metadata stub, and `rustc.wasm` refuses a sysroot without them ("only metadata stub found for `rlib` dependency `core`").
- `rustc.wasm` includes the playground series' wasm backend and Wasmi for wasm procedural macros, which the guest does not use. Removing them would need new patches to the compiler; it was not tried.

### File names

RedSea names are at most 37 bytes of `A-Z a-z 0-9 _ . -`. The sysroot files are named `lib<crate>-<hash>.rlib` by the build, and `libcompiler_builtins-1ed0f4b45619967d.rlib` is 42 bytes, so `tools/sdk/stage.sh` drops the `-<hash>` part. rustc finds the crates without it: `hello.rs` built against the renamed and the original sysroot links to byte-identical images.

## The manifest

`Manifest.TXT` is LF-separated ASCII, parsed by `klib::sdk::parse`:

```text
TempleOS SDK 1
# <pin>
...
<sha256 hex, lowercase> <size, decimal> <path>
...
```

The first line is the format's name and version. Comment lines (`#`) may follow it, never an entry. Each entry names one file by its path from the volume's root, components separated by `/`, each a RedSea name; entries are in strictly ascending byte order of the path, so a path appears once. The manifest does not list itself. Limits: 64 KiB, 1,024 entries, 255-byte paths.

The comment lines are the pins, from `target/sdk/pins.txt`, which `stage.sh` writes from the build it copies: the nightly (`rust-lang/rust` `b6eeb93c992027a03e1fd120b6652546396b142c`, nightly-2026-10-19), the patched head, the SHA-256 of each of the 28 compiler patches (the playground's 23, CogWasm's one, this project's four), of `bootstrap.toml`, Wild's revision and features, its two patches, and wasi-sdk 34's archive. `tools/sdk/Manifest.TXT` is the manifest of the pinned SDK; a rebuilt volume is compared with it byte for byte. Since the volume holds `tos.rs`, a change to `tools/sdk/tos.rs` changes the manifest: restage, rebuild and commit the new `tools/sdk/Manifest.TXT` with it.

## In the guest

A `KERNEL_NVME=qemu` build asks the controller for namespace 2 after namespace 1. When it exists, its RedSea partitions are mounted from letter `L`, the last letter of the ATA devices, so namespace 1 keeps `C` to `K`, at most nine RedSea partitions. A tenth is not mounted: `klib::dsk::gpt_drvs_add` stops at the last free letter of the device's type and keeps the drives it has mounted, so `C` to `K` stay and the log reads `nvme: 9 of 10 partitions mounted`. When drive `C` fails, because namespace 1 has no valid GPT or no RedSea partition, the controller stays online for drive `L`. No journal is attached, even if the disk has a journal partition, and every drive of it is read-only twice over: by the drive's bound in `klib::dsk`, and by the NVMe driver, which refuses a write to that namespace in `rw_ns` before any command is built. A flush of it does nothing. QEMU's `readonly=on` adds a third refusal, but the test attaches the fixture writable so that only the kernel refuses.

`SdkChk(U8 drv_let=0)`, declared in `patches/Kernel/KernelUEFI.HH`, reads `Manifest.TXT` of the drive (`L` when 0; `l` is the same drive), checks each entry's size against its directory entry and its SHA-256 over the file's run of blocks, read 1 MiB at a time, and returns how many files match, or -1 without a valid manifest. Any other drive letter returns -1 at once, with `sdk: drive <letter in hex> is not the SDK drive` in the log: `SdkChk('C')` reads nothing. Each failure is logged on the serial port as `sdk: <path>: <Missing|Size(n)|Digest|Io>`, then `sdk: <good> of <n> files verified`. It throws nothing.

The modern profile mounts the volume the same way, since it starts the same driver. Its file service still reaches only `C:/Modern/Files/`; how the runtime reads the SDK is T6's work.

## Soft float

T1 found that `x86_64-unknown-none` is a soft-float target and that Cranelift ignores this: `rustc.wasm` warns "target feature `soft-float` must be enabled to ensure that the ABI of the current target can be implemented correctly". The choice for this SDK: **the pinned compiler keeps accepting the target with this warning, and it stays pinned**; a later nightly must be checked for the warning having become an error before it replaces the pin.

The warning is real. The sysroot was built by LLVM with soft float, and no object of its `compiler_builtins` uses an SSE register; Cranelift passes floating-point values in SSE registers. A probe compiled `a % b` on `f64` and `u128 as f64` with `rustc.wasm`: Cranelift lowers them to calls of `fmod` and `__floatuntidf` with the operands in `xmm0` and `xmm1`, where the sysroot's functions read `rdi` and `rsi`. Such a program would compute wrong results. So, until the sysroot is built with Cranelift or Cranelift gains a soft-float mode:

- Applications built in the guest must not pass floating-point values to sysroot code: no `%` on floats, no conversions between floats and 128-bit integers, and no float arguments to any other sysroot function.
- Floating-point arithmetic that Cranelift compiles inline is correct, and the kernel saves the SSE state at every ring-3 entry.
- No application of `tools/apps` and nothing in `tools/sdk/tos.rs` uses `f32` or `f64` today.

## Tests

`py -I tools/scripts/test_sdk.py` (about 2 minutes) builds a three-file fixture SDK twice and requires identical bytes, checks it on the host, and boots the compatibility profile five times under WHPX with the `mknvme_fixture.py` disk as drive C. With the fixture attached writable, `SdkChk` verifies 3 of 3 files (also as `SdkChk('l')`), `SdkChk('C')` returns -1, a file reads back, `FileWrite` to `L` throws `'Drv'`, `BlkWrite` throws `'BlkDev'`, and the image's SHA-256 is unchanged after the boot. That boot's kernel is built with `KERNEL_NVME_FAULT=sdkwrite` (debug builds only), which makes the driver write block 0 of namespace 2 through `rw_ns` once the SDK is mounted, past both bounds of `klib::dsk`; the log must show `nvme: sdk: injected write of lba 0: Err(BlkDev)`, so the driver's own refusal is tested apart from the drive bounds. With one byte of a 1.5 MiB file changed, the host check fails and `SdkChk` logs `sdk: sysroot/lib/big.bin: Digest` and verifies 2 of 3. Three boots then change namespace 1: with no valid GPT (`nvme: no drives: Gpt(`) and with a GPT whose RedSea partition lost its boot block (`nvme: no drive mounted: Ok(0)`), drive `L` still verifies 3 of 3 and the controller does not go offline; with ten RedSea partitions, `nvme: 9 of 10 partitions mounted`, `C:` and `K:` read back and drive `L` verifies 3 of 3. With `--real` it also boots with `target/sdk/sdk.img` attached read-only: on 2026-12-11 `SdkChk` verified 14 of 14 files, and the whole boot took 23 seconds. `klib::sdk` has host tests of the format and of the check.

## Commands

From Windows, in this repository, after T1's `setup.sh` and `build.sh` and T2's `wild_nozstd.sh` ([Commands.md](Commands.md)):

```sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/sdk/stage.sh          # target/sdk/stage, target/sdk/pins.txt
py -I tools/scripts/mksdk.py build target/sdk/stage target/sdk/sdk.img --pins target/sdk/pins.txt
py -I tools/scripts/mksdk.py check target/sdk/sdk.img --expect tools/sdk/Manifest.TXT
py -I tools/scripts/test_sdk.py --real
```

`build` takes about a second and writes `target/sdk/sdk.img.manifest` beside the image. To attach the volume to a QEMU run of a `KERNEL_NVME=qemu` kernel:

```sh
-drive file=<c.img>,format=raw,if=none,id=nv0 -drive file=target/sdk/sdk.img,format=raw,if=none,id=sdk,readonly=on
-device nvme,serial=<serial>,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2
```

## What T6 to T9 inherit

- **The SDK is drive `L`**, read-only, with files far above the file service's 4 MiB bound; T6's runtime reads `rustc.wasm`, `wild.wasm` and the sysroot by offset.
- **The sysroot lies at `L:/sysroot`**, so the guest passes `--sysroot` with that path as the runtime maps it.
- **Floats must not cross into the sysroot** (above); T7's `build` command may want to refuse sources that do.
- **The manifest pins the SDK**; `SdkChk` is the check a runtime or installer can run before trusting it.
