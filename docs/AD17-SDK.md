# AD17 route 4, step T5: the SDK volume

This volume supplies the guest compiler on drive L. For application builds outside the checkout on the host, see [the exported SDK](Distribution.md#host-sdk).

Status: done on 2026-12-11 (issue #322, step T5 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md), AD17 #62, decisions D19, D24, D25 and I101). The guest sees the offline SDK as a read-only drive `L`, and `SdkChk` verifies every file of it against its manifest inside the guest. Nothing runs the compiler in the guest yet; that is T6.

## What the volume is

The inventory and image digest below describe the **GUI49 image** with the installed application catalogue. See [the pinned manifest](../tools/sdk/Manifest.TXT) for individual file hashes and [the T9 comparison](#host-and-guest-builds-t9) for the historical SDK digest used to verify reproducibility.

GUI71 adds `directory_init(path, data)` to the shared host and guest wrapper and documents [operation 6](AD7-Services.md#files-workspace-operations-gui31) in the guest call reference. Regenerate the manifest and image together with `gate_overlap.py --sdk --manifest` after either source changes.

A GPT disk image built on the host and attached as namespace 2 of QEMU's NVMe controller, beside drive C on namespace 1. Its one partition, at block 2048, holds a RedSea file system formatted in place:

| Path | Bytes | What |
|---|---|---|
| `rustc.wasm` | 147,095,863 | The compiler for `wasm32-wasip1` with Cranelift, T1's build with T2's patch 0004 ([AD17-Route-Probe.md](AD17-Route-Probe.md)); Wasmi runs it in the guest (D25) |
| `wild.wasm` | 9,551,125 | The linker, Wild without its default features (D24, [AD17-Linker.md](AD17-Linker.md)) |
| `sysroot/lib/rustlib/x86_64-unknown-none/lib/` | 85,648,415 | `libcore`, `liballoc` and `libcompiler_builtins`, each as `.rlib` and `.rmeta` |
| `tos.rs` | 25,392 | `tools/sdk/tos.rs`, the application SDK |
| `doc/SDK.TXT`, `doc/Calls.TXT`, `doc/Hello.rs` | 10,429 | The agent's context pack (AD25, I113), from `tools/sdk/doc/`: the SDK reference, the system calls with their limits and an example application ([AD15-Agent.md](AD15-Agent.md), "System context and observation") |
| `licenses/rust/`, `licenses/wild/` | 23,108 | `COPYRIGHT`, `LICENSE-APACHE` and `LICENSE-MIT` of the two projects |
| `Manifest.TXT` | 6,341 | Every other file's SHA-256 and size, and the pins |

The image is 244,318,208 bytes (233 MiB): 242,360,673 bytes of files, the RedSea directories and bitmap, the GPT and padding to a whole MiB. The SDK with `window_child` (#364), `notify` (#368), `system_install` (#494) and `app_list` (#485) has SHA-256 `03d4091d77778f0635e13680be7e33799a8f77981c0a5dbb0d57e6ecfe38bc51`.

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

The comment lines are the pins, from `target/sdk/pins.txt`, which `stage.sh` writes from the build it copies: the nightly (`rust-lang/rust` `b6eeb93c992027a03e1fd120b6652546396b142c`, nightly-2026-10-19), the patched head, the SHA-256 of each of the 29 compiler patches (the playground's 23, CogWasm's one, this project's five), of `bootstrap.toml`, Wild's revision and features, its two patches, and wasi-sdk 34's archive. `tools/sdk/Manifest.TXT` is the manifest of the pinned SDK; a rebuilt volume is compared with it byte for byte. Since the volume holds `tos.rs`, a change to `tools/sdk/tos.rs` changes the manifest: restage, rebuild and commit the new `tools/sdk/Manifest.TXT` with it.

## In the guest

The source SDK exposes [`file_change(path, expected, replacement)`](AD7-Services.md#conditional-file-changes) for a conditional single-file write or delete. Use `None` for absence and `Some(&[])` for empty bytes. Zero means success. On `E_EXIST`, read the current file again before deciding whether to retry. An older kernel can return `E_NOSYS`. An unconditional retry would lose the protection.

A `KERNEL_NVME=qemu` build asks the controller for namespace 2 after namespace 1. When it exists, its RedSea partitions are mounted from letter `L`, the last letter of the ATA devices, so namespace 1 keeps `C` to `K`, at most nine RedSea partitions. A tenth is not mounted: `klib::dsk::gpt_drvs_add` stops at the last free letter of the device's type and keeps the drives it has mounted, so `C` to `K` stay and the log reads `nvme: 9 of 10 partitions mounted`. The AHCI driver mounts its disk through the same function, so an AHCI disk with more RedSea partitions than free ATA letters also mounts only part of them (`ahci: <n> of <m> partitions mounted`) instead of failing. In both logs `<m>` counts every GPT partition of the disk, the journal and the other non-RedSea partitions included, so an installed disk logs `nvme: 1 of 6 partitions mounted`. The third line, `nvme: sdk: <k> of <m> partitions mounted read-only` for namespace 2, counts the same way: its `<m>` is every GPT partition of that namespace. When drive `C` fails, because namespace 1 has no valid GPT or no RedSea partition, the controller stays online for drive `L`. The ordinary SDK has no journal. Namespace 2 requires two valid, matching GPT copies, a current protective MBR and at most one journal entry. A degraded table could hide a pending transaction. Firmware can also restore both copies from a table that omits the journal. The installer’s RedSea partition type (`install::DATA_TYPE`, used since before AD19), an AD19 boot-state partition or a system slot each require a journal. The SDK’s distinct partition type does not. The kernel checks these markers in the same validated GPT it uses for discovery. This restriction leaves namespace 1 and AHCI recovery unchanged. If namespace 2 contains a journal partition, the [AD8 mount check](AD8-Durability.md) requires an unambiguous RedSea volume and a cleared header. A pending, unreadable or damaged header prevents the mount. Namespace 2 never replays or attaches a writable journal. Every drive on it is read-only twice over: by the drive's bound in `klib::dsk`, and by the NVMe driver, which refuses a write to that namespace in `rw_ns` before any command is built. A flush of it does nothing. QEMU's `readonly=on` adds a third refusal, but the test attaches the fixture writable so that only the kernel refuses.

`SdkChk(U8 drv_let=0)`, declared in `patches/Kernel/KernelUEFI.HH`, reads `Manifest.TXT` of the drive (`L` when 0; `l` is the same drive), checks each entry's size against its directory entry and its SHA-256 over the file's run of blocks, read 1 MiB at a time, and returns how many files match, or -1 without a valid manifest. Any other drive letter returns -1 at once, with `sdk: drive <letter in hex> is not the SDK drive` in the log: `SdkChk('C')` reads nothing. Each failure is logged on the serial port as `sdk: <path>: <Missing|Size(n)|Digest|Io>`, then `sdk: <good> of <n> files verified`. It throws nothing.

The modern profile mounts the volume the same way, since it starts the same driver. Its file service still reaches only `C:/Modern/Files/`; how the runtime reads the SDK is T6's work.

## Soft float

`x86_64-unknown-none` is a soft-float target. The sysroot was built by LLVM with the soft-float ABI, which passes and returns floating-point values in integer registers, and no object of its `compiler_builtins` uses an SSE register. T1 found that Cranelift ignored this: it passed floats in SSE registers, and since its backend reported no target features for the target, `rustc.wasm` warned on every build "target feature `soft-float` must be enabled to ensure that the ABI of the current target can be implemented correctly" (#459). The host's LLVM compiler builds the same source with the same flags without the warning, so no flag of the guest's could remove it.

The fifth compiler patch of this project, `tools/prototypes/ad17/patches/rust/0005-cg_clif-pass-floats-in-integer-registers-on-soft-flo.patch`, implements the ABI in Cranelift's backend: on a soft-float target every float argument and return value travels as the integer of its size, at the call, the return, the function's parameters and the compiler's own library calls. Without SSE4.1 and FMA, Cranelift lowers `floor`, `ceil`, `trunc`, `round_ties_even` and `fma` to calls of its own with SSE registers, so on such a target these become library calls too. The backend then reports `soft-float` as enabled, and the warning is gone because the ABI holds. Code inside a function still uses SSE registers; the kernel saves the SSE state at every ring-3 entry.

A probe tested it on Linux: five float operations that cross into the sysroot or between functions (`a % b` on `f64` and `f32`, `u128 as f64`, `f64 as i128`, and a function taking and returning floats), built by `rustc.wasm` under Wasmtime with the guest's flags, linked with `ld` and run. With the earlier compiler rustc warned and four of the five results were wrong, because `fmod` received its operands in `xmm0` and `xmm1` where it reads `rdi` and `rsi`; with the patched compiler there is no warning and every result is right. Floating-point values may cross into the sysroot. A later nightly that replaces the pin must carry this patch or an upstream equivalent; `ad17.float` of `test_ad17_local.py` builds `tools/fixtures/ad17/float.rs` in the guest and runs it, so such a change is checked in QEMU ([AD17-Build.md](AD17-Build.md), "Acceptance").

A smaller change was rejected: patching the target specification of `x86_64-unknown-none` in `rustc_target` to the SSE2 hard-float ABI and rebuilding the sysroot with it. That is one hunk, but the guest's target would no longer be the stock `x86_64-unknown-none` of D15, whose soft-float ABI the host's builds keep, so guest-built and host-built code would disagree on how floats are passed.

One gap remains: the portable SIMD intrinsics `simd_floor`, `simd_ceil`, `simd_trunc` and `simd_fma` (cg_clif's `intrinsics/simd.rs`) still emit Cranelift's native operations, which without SSE4.1 and FMA become calls of its own with the lanes in SSE registers. They are reached only through `core::intrinsics::simd` directly; no application of `tools/apps` and nothing in `tos.rs` uses them.

## Tests

`py -I tools/scripts/test_sdk.py` (about 3 minutes) builds a three-file fixture SDK twice and requires identical bytes, checks it on the host, and boots the compatibility profile five times under WHPX with the `mknvme_fixture.py` disk as drive C. With the fixture attached writable, `SdkChk` verifies 3 of 3 files (also as `SdkChk('l')`), `SdkChk('C')` returns -1, a file reads back, `FileWrite` to `L` throws `'Drv'`, `BlkWrite` throws `'BlkDev'`, and the image's SHA-256 is unchanged after the boot. That boot's kernel is built with `KERNEL_NVME_FAULT=sdkwrite` (debug builds only), which makes the driver write block 0 of namespace 2 through `rw_ns` once the SDK is mounted, past both bounds of `klib::dsk`; the log must show `nvme: sdk: injected write of lba 0: Err(BlkDev)`, so the driver's own refusal is tested apart from the drive bounds. With one byte of a 1.5 MiB file changed, the host check fails and `SdkChk` logs `sdk: sysroot/lib/big.bin: Digest` and verifies 2 of 3. Three boots then change namespace 1: with no valid GPT (`nvme: no drives: Gpt(`) and with a GPT whose RedSea partition lost its boot block (`nvme: no drive mounted: Ok(0)`), drive `L` still verifies 3 of 3 and the controller does not go offline; with ten RedSea partitions, `nvme: 9 of 10 partitions mounted`, `C:` and `K:` read back and drive `L` verifies 3 of 3. With `--real` it also boots with `target/sdk/sdk.img` attached read-only: on 2026-12-11 `SdkChk` verified 14 of 14 files, and the whole boot took 23 seconds. `klib::sdk` has host tests of the format and of the check.

## Host and guest builds (T9)

Step T9 (issue #326, AD17 #62) shows that the guest's build is the pinned SDK's build and nothing else: the same samples, built in the guest and on the host by the same `rustc.wasm`, `wild.wasm` and sysroot, are byte-identical. `py -I tools/scripts/test_ad17_bytes.py` runs it:

1. **Guest.** It runs `test_ad17_wasi.py`, whose supervisor builds `tools/fixtures/ad8/hello.rs` and `tools/apps/files.rs` with the runtime (T6) and the project `app` (its `main.rs` and the SDK's `tos.rs`) with the `build` command (T7), and installs them as `hello`, `pwd` and `Fixed`. The script reads the three installed images back from drive C, `C:/Modern/Apps/<name>/App.ELF`, with the host's independent RedSea reader.
2. **Host.** It extracts every file of the SDK image, checked against `tools/sdk/Manifest.TXT`, precompiles both modules with Wasmtime 50.0.2 in the WSL distribution of T1, and runs them with the arguments the guest passes, read from the `RUSTC` and `WILD` constants of `tools/fixtures/ad17/sup.rs` and `tools/apps/build.rs`, so the two cannot drift apart. Each module gets the guest's `argv[0]` (`rustc`, `wild`), and the host builds in one tree preopened as `/` with the sources and the SDK at the guest's paths (`/src/tools/apps/files.rs`, `/src/tools/sdk/sysroot`, `/app/main.rs`, `/sdk/sysroot`).
3. **Comparison.** Each pair is compared byte for byte. A differing range is printed with the ELF section that holds it and fails the test unless the script's `EXPLAINED` table gives the reason it cannot change code.

On 2026-12-12 the WHPX guest and host built identical images for all three samples with the SDK pinned that day (SHA-256 `45a0930fdac74053b723c90cfee8aee69365ca5886660ee6aa9758c4311a36f2`). `EXPLAINED` is empty.

| Sample | Guest build | Bytes | SHA-256 of both images |
|---|---|---|---|
| `hello.rs` | runtime, 1 crate | 46,472 | `37cd3e7f964586ee865ae723061ed0c185598be23995f8bed20a68f6abd4279e` |
| `files.rs` (with `klib/src/shell`) | runtime | 293,112 | `137e500e0af99f0d73353c4fe881db16198aed1dc0a8d8705198d722f409b765` |
| `app/main.rs` | `build Fixed 1` | 46,080 | `01ca00c77cc2e0b69c47f25070b9d69329fe35b6c6f6923b77e7feb3d34cfdae` |

The comparison accounts for the following possible differences.

- **Path strings.** The images hold source paths: every panic location names its file as the compiler saw it (`/src/tools/apps/files.rs`, `/src/tools/apps/../sdk/tos.rs`, `/app/tos.rs`), and the sysroot's own as `library/core/src/...`. A host build at other paths would change `.rodata` and, through its length, the offsets after it. This is why the host builds at the guest's paths; it is the only input the comparison has to match by hand, and the image's code depends on the path only through these strings.
- **Timestamps.** None reach the image. The archive between the two modules lives in `/tmp` and is not part of the output, and the ELF has no time field. The guest's real-time clock is whole seconds and its monotonic clock the uncalibrated time stamp counter, where Wasmtime gives the host's: the identical output shows that the compiler's timing calls do not reach it.
- **Hash seeds and random numbers.** The guest's `random_get` is a fixed-seed generator (AD17-WASI.md), the host's is the host's entropy. rustc's symbol hashes come from the crate's name and `-C metadata` (none here) through `StableHasher`, and its own tables use the unseeded `FxHash`; whatever does call `random_get` (temporary names, `std`'s `RandomState`), the identical images with two different sources of randomness show that it does not reach the output.
- **Ordering.** The guest's `fd_readdir` lists a directory in name order, Linux in the directory's own order; the sysroot search and the archive's member order come out the same, since the images are identical.

So the guest build depends on nothing but the pinned SDK, the sources and their paths: the guest image is what the pinned toolchain makes. Byte equality alone does not show that no host compiled it; that evidence is T8's ([AD17-Build.md](AD17-Build.md), "Acceptance"): the build runs in a VM started with `-nic none`, on a drive C made fresh for the run, and the guest's runtime logs its own `wasirt: rustc: exit 0` notes for the build it ran. The remote build is unchanged and still announces itself as `rbuild Build location: Remote - <service> (<url>), ...` (`tools/apps/rbuild.rs`, `test_ad14_build.py`), beside the local `build Build location: Local - ...`.

## Commands

From Windows, in this repository, after T1's `setup.sh` and `build.sh` and T2's `wild_nozstd.sh` ([Commands.md](Commands.md)):

```sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/sdk/stage.sh          # target/sdk/stage, target/sdk/pins.txt
py -I tools/scripts/mksdk.py build target/sdk/stage target/sdk/sdk.img --pins target/sdk/pins.txt
py -I tools/scripts/mksdk.py check target/sdk/sdk.img --expect tools/sdk/Manifest.TXT
py -I tools/scripts/test_sdk.py --real
```

Before the first boot of any test that uses the volume, and after a change to `tools/sdk/` or the compiler pins, run `py -I tools/scripts/gate_overlap.py --sdk` ([focused checks](Commands.md#focused-checks)). It compares the pinned manifest with this checkout's sources and pins, runs the `check` above, and rebuilds a missing or stale image, so no owner runs the commands above by hand while the pins stay the same. The rebuild takes the compiler part of the stage (everything except `tos.rs` and `doc/`) from `target/sdk-cache/<pins>/` of the main checkout, which all worktrees share (`TOS_SDK_CACHE` overrides the place). The first use of a generation runs `stage.sh` in WSL and keeps its result only when `/work` holds the pinned compiler, and a kept generation is never changed. The new image replaces the old one in one step and only when its manifest is the pinned one. While a boot holds the old image open, Windows refuses the replacement, so the boot keeps its image and the preflight fails until the boot ends. After a change to `tools/sdk/`, `--sdk --manifest` also rewrites `tools/sdk/Manifest.TXT`, which is then committed with the change. A change to the compiler pins still needs the compiler rebuilt by hand.

`build` takes about a second and writes `target/sdk/sdk.img.manifest` beside the image. To attach the volume to a QEMU run of a `KERNEL_NVME=qemu` kernel:

```sh
-drive file=<c.img>,format=raw,if=none,id=nv0 -drive file=target/sdk/sdk.img,format=raw,if=none,id=sdk,readonly=on
-device nvme,serial=<serial>,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2
```

## What T6 to T9 inherit

- **The SDK is drive `L`**, read-only, with files far above the file service's 4 MiB bound; T6's runtime reads `rustc.wasm`, `wild.wasm` and the sysroot by offset.
- **The sysroot lies at `L:/sysroot`**, so the guest passes `--sysroot` with that path as the runtime maps it.
- **Floats follow the soft-float ABI** (above), so they may cross into the sysroot.
- **The manifest pins the SDK**; `SdkChk` is the check a runtime or installer can run before trusting it.
