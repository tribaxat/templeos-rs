# Commands

Every build, test and run command of the project. Add or change a command here, in the same change as the script.

## Distributions and the host SDK

See [Distribution.md](Distribution.md) for profile contents and boot settings. Run from the repository root with Python, Cargo and rustc on PATH. Image builds need the installed `x86_64-unknown-none` target. Distribution images do not require the extracted tree. Each build takes a new output directory name under `target/distributions/`. Existing output is preserved.

```sh
py -I tools/scripts/distribution.py minimal minimal --boot
py -I tools/scripts/distribution.py desktop desktop --boot
py -I tools/scripts/distribution.py developer developer --boot
py -I tools/scripts/distribution.py sdk sdk
# Check the licence notices that ship with every image and kit, or write them again after a dependency change.
py -I tools/scripts/notices.py [--write]

# The first two commands also work with a relocated kit. Adjust the paths accordingly.
py -I target/distributions/sdk/build.py target/distributions/sdk/sdk/Hello.rs Hello.ELF
py -I target/distributions/sdk/build.py target/distributions/sdk/sdk/Hello.rs Hello.XFILE --version 1
py -I tools/scripts/app_export.py check Hello.XFILE
# Package a WASI module that needs version 2 or later of the installed runtime (docs/AD18-Packages.md, "Module packages").
py -I target/distributions/sdk/build.py lua.wasm lua.XFILE --version 1 --memory 256 --runtime 2

# Host build and package checks for all profiles.
py -I tools/scripts/test_distribution.py
# QEMU only. Recreates target/install/distribution.img, installs and boots twice.
# Requires the UEFI target and QEMU with WHPX.
py -I tools/scripts/test_distribution.py --boot target/distributions/minimal
py -I tools/scripts/test_distribution.py --boot target/distributions/desktop
py -I tools/scripts/test_distribution.py --boot target/distributions/developer
# GUI53 uses disposable copies of the installed disk at scales 1 and 2.
py -I tools/scripts/test_distribution.py --first-use target/distributions/minimal
py -I tools/scripts/test_distribution.py --first-use target/distributions/desktop
py -I tools/scripts/test_distribution.py --first-use target/distributions/developer
```

With `--boot`, the AD27 builder also writes a QEMU boot medium named `Boot.img` inside the output directory. It requires Python 3.11 or newer, the UEFI target and cached release dependencies. Omit the flag for the RedSea RAM disk alone. The installed-image test builds temporary live media if the directory lacks `Boot.img`. It verifies the installed disk with `check_install.py`. Image outputs include a packages directory. The optional `--memory MiB` argument applies to binary package builds. The guest compiler still requires the [AD17 SDK volume](AD17-SDK.md).

## Extraction, screenshots, host tools and recovery

```sh
# Extract a RedSea ISO or MBR disk image; an optional third argument picks the MBR slot (0-3)
py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS
# Build a RedSea data ISO from a directory
py -I tools/scripts/redsea_mkiso.py <srcdir> <out.iso>
# Save PPM or PNG screenshots in docs/screenshots/ as YYYY-MM-DD-HHMMSS-area-name.png.
# The gallery sorts newest first by local file modification time (the default and --date mtime).
# An explicit date replaces only the calendar day.
py -I tools/scripts/shots.py add <area> <image>... [--date YYYY-MM-DD|mtime] [--note <text>]
# Host tool tests
py -I tools/scripts/shots.py --test
py -I tools/scripts/test_redsea.py
py -I tools/scripts/test_guest_events.py
# Recovery: deterministic host fixtures, then real WHPX acceptance (requires VM/cargo leases).
# Set TOS_TREE to a read-only extracted tree; the evidence directory must be new.
py -I tools/scripts/test_dev_recovery.py
py -I tools/scripts/test_dev_recovery_vm.py target/evidence/ad4-recovery
# Check a recorded recovery sample against its event/output/no-timeout specification.
py -I tools/scripts/test_dev_recovery_vm.py --check <recorded-run-directory>
```

## AD5 application prototype

```sh
# AD5 prototype on the host only: builds tools/prototypes/ad5 for Windows, x86_64-unknown-uefi and x86_64-unknown-none
# with rustc, runs the Windows control's cases, checks the map, inspects the PE32+ image with dumpbin and checks
# the ELF header against the loader rules of D15 (output in target/ad5/)
py -I tools/prototypes/ad5/run.py
# AD5 prototype in the kernel: run.py, then a debug kernel built with KERNEL_AD5=qemu boots three RAM disk images
# (normal with key a and a screenshot, missing Proto.TXT, broken ELF magic) under -accel whpx; the serial lines
# "ad5 text", "ad5 exit" and "ad5 load" are the oracle (about 2 minutes). Needs TOS_TREE or extracted/TempleOS.
py -I tools/scripts/test_ad5.py
```

## AD17 guest toolchain and SDK

```sh
# AD17 T1 probe (docs/AD17-Route-Probe.md): rustc built for wasm32-wasip1 with Cranelift, and the Wild linker,
# build guest applications under Wasmtime. Every third-party step runs inside the WSL distribution templeos-build.
# setup.sh fetches the pinned sources and tools and applies the patches; build.sh builds rustc.wasm, the
# x86_64-unknown-none sysroot and wild.wasm with four jobs (about 23 minutes); probe.sh prints the imports, WASI
# calls, times, peak linear memory and sizes (a few minutes, mostly the memory bisection); asm_diff.py compares
# patch 0001's assembler with GNU as on every form it accepts (about a minute).
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/setup.sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/build.sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/probe.sh
wsl -d templeos-build -u root -- python3 -I /mnt/c/<worktree>/tools/prototypes/ad17/asm_diff.py
# T2 (docs/AD17-Linker.md): wild_nozstd.sh builds wild.wasm without default features (no zstd C code, about
# 2.5 minutes); linker.sh measures both Wild builds and lists what the archives need from a linker (a minute).
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/wild_nozstd.sh
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/linker.sh
# T3 (docs/AD17-Runtime.md): runtime.sh setup fetches w2c2 and SIMDe and builds wasmi-run; translate makes Pulley
# bytecode and the w2c2 + gcc static PIEs (about 17 minutes, four jobs); measure builds files.rs and shell.rs under
# Wasmtime, Pulley, Wasmi and the translation (about 6 minutes); size builds the interpreters for x86_64-unknown-none.
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh setup
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh translate
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh measure
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh size
# Then on Windows: klib::elf::check_app on probe.sh's two images, and any QEMU test (named without test_ and .py)
# with every guest image it builds made by rustc.wasm and wild.wasm (compile.sh in WSL); --native builds with the
# test's own rustc as a staticlib and links with wild.wasm (for tests that need the tls crate). WILD=/work/probe/
# wild-min.cwasm selects the minimal Wild. Needs TOS_TREE or extracted/TempleOS.
py -I tools/prototypes/ad17/probe.py check
py -I tools/prototypes/ad17/probe.py ad7_loader
py -I tools/prototypes/ad17/probe.py --native ad15_agent
# T5 SDK volume (docs/AD17-SDK.md): stage.sh copies rustc.wasm, the minimal wild.wasm, the x86_64-unknown-none
# sysroot, tos.rs and the licences into target/sdk/stage and the pins into target/sdk/pins.txt (seconds; needs
# setup.sh, build.sh and wild_nozstd.sh). mksdk.py build writes the GPT + RedSea image and Manifest.TXT, the same
# bytes from the same stage (about a second); check rereads the image independently and compares the manifest with
# the pinned one. test_sdk.py boots a KERNEL_NVME=qemu kernel with an SDK as NVMe namespace 2 (drive L): fixture
# five times (two SDKs, namespace 1 without a usable table or RedSea partition, and with ten partitions),
# and with --real target/sdk/sdk.img read-only (about 3 minutes, more with --real). Needs TOS_TREE or extracted/.
wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/sdk/stage.sh
py -I tools/scripts/mksdk.py build target/sdk/stage target/sdk/sdk.img --pins target/sdk/pins.txt
py -I tools/scripts/mksdk.py check target/sdk/sdk.img --expect tools/sdk/Manifest.TXT
py -I tools/scripts/test_sdk.py --real
# T6 runtime (docs/AD17-WASI.md): the wasirt crate for the guest, then the runtime linked with plain rustc and
# --cfg tos_heap against it (test_ad17_wasi.py does both; -L dependency= for each build/*/*/out directory, as for
# tls). The host test runs rustc.wasm and wild.wasm from target/sdk/stage through wasirt on hello.rs and files.rs
# (about 25 s, ignored by plain cargo test). test_ad17_wasi.py boots the modern profile with target/sdk/sdk.img as
# drive L and builds both in the guest (see the document for its time); the stage's tos.rs must be this checkout's.
# The same boot runs T7's `build` command (docs/AD17-Build.md): tools/apps/build.rs, linked with plain rustc and no
# extra crate, builds a project with a compile error, then the fix, installs it and cancels a third build.
cargo build -p wasirt --release --target x86_64-unknown-none
cargo test -p wasirt --release --test host -- --ignored --nocapture
py -I tools/scripts/test_ad17_wasi.py
# AD26 runs project programs from Term, for example "cd demo" then "wasi run hello.wasm world".
# Prepare the pinned tool cache once on the host. This step needs network access on a cache miss.
# Use templeos-build WSL with wasi-sdk 34 in /work and rustup's wasm32-wasip1 target.
py -I tools/scripts/test_ad26_wasi.py --fetch
cargo test -p wasirt sqlite_snapshot -- --ignored
# The offline WHPX scenario rebuilds from target/ad26 and boots without a NIC or SDK drive.
py -I tools/scripts/test_ad26_wasi.py
# AD26.1 (docs/AD26-WASI-Survey.md): --fetch downloads the pinned sources and published modules, --build tries the
# unmodified sources in WSL (under a minute), --imports lists what each module needs. Without an option it runs the
# modules in two WHPX boots after an install (about 2.5 minutes) and needs the lua.wasm of the scenario above.
py -I tools/scripts/ad26_survey.py [--fetch | --build | --imports | --test | GROUP...]
# AD26.3 (#598, docs/AD18-Packages.md, "Module packages"): the same tools and a two-version C program as packages,
# installed, upgraded, returned to the previous version and removed over two boots, offline and without the SDK
# drive. Uses the same pinned cache and WSL; logs in target/ad26pkg/.
py -I tools/scripts/test_ad26_packages.py
# Phase 15 on installed Eve (#839, docs/AD18-Packages.md, "Module packages"): builds a developer medium that also
# carries the tool packages, installs it with the live session's Install onto a blank disk, then boots that disk alone
# five times with -nic none: the four workflows typed into Term, a release control, upgrade, rollback and removal
# (about 9 minutes). Same pinned cache and WSL, no TOS_TREE; logs and screenshots in target/ad26eve/.
py -I tools/scripts/test_ad26_eve.py
# T8 acceptance (docs/AD17-Build.md, "Acceptance"): two modern boots under WHPX with -nic none and the SDK image as
# drive L; keys typed into the terminal and the editor build, fix, install and launch an application, cancel a build
# while rustc runs, then the supervisor builds and runs a floating-point program, cancels a build during its link,
# runs a build past its memory grant and one stopped at 120 s (about 11 minutes).
py -I tools/scripts/test_ad17_local.py
# T9 evidence (docs/AD17-SDK.md, "Host and guest builds"): runs test_ad17_wasi.py, reads the installed hello, pwd
# (files.rs) and Fixed images back from its drive C, rebuilds the three on the host with the SDK image's own
# rustc.wasm, wild.wasm and sysroot under Wasmtime in WSL (templeos-build, T1's /work) with the guest's arguments
# and paths, and compares each pair byte for byte (about 6 minutes; --reuse skips the boot, about 40 s, and
# needs a disk built from this checkout's sources). Needs Wasmtime already installed in templeos-build by
# tools/prototypes/ad17/setup.sh; without it, or without target/sdk/sdk.img, it exits 2 (not run).
py -I tools/scripts/test_ad17_bytes.py [--reuse]
```

## Rust host tests and lint

```sh
# Pure guest event formatter tests (after cargo creates target/; no VM).
rustc --edition=2024 --test kernel/src/serial_events.rs -o target/test-serial-events.exe
./target/test-serial-events.exe
# Rust: tests (the corpus test needs extracted/TempleOS), lint, no_std build
cargo test
# Host-only production AP mailbox and deadline tests; no VM.
cargo test -p klib --test ap_startup
# Static check of the copied AP bytes after building the kernel; no VM.
py -I tools/scripts/test_ap_trampoline.py
# Reference-comparator boundary fixtures only; no VM.
py -I tools/scripts/test_kernel_ref_host.py
# Suite and multicore result parsers (skips, core-count warning, MPAdd sums, required demos); no VM.
py -I tools/scripts/test_suite_host.py
cargo fmt && cargo clippy --all-targets
```

## AD13 and AD14: TLS, network, model, bridge and remote build

```sh
# AD13 TLS client (docs/AD13-TLS.md): host tests against a rustls server over an in-memory pipe, with pinned
# clocks; the test PKI in tls/tests/certs/ is regenerated with openssl 3.4 or later by gen.py.
cargo test -p tls
py -I tls/tests/certs/gen.py
# Guest build of the tls crate. .cargo/config.toml gives x86_64-unknown-none builds the D15
# code and relocation models and these --cfg flags: aes_backend, chacha20_backend, poly1305_backend, polyval_backend
# and sha2_backend="soft" and curve25519_dalek_backend="serial" (the target has no SSE, so the SIMD backends do not
# compile), and getrandom_backend="rdrand" (RDRAND, no fallback). x86_64-unknown-uefi builds get the same --cfg flags without the models, only so that
# cargo build --target x86_64-unknown-uefi of the default members still builds tls; no UEFI image links it.
# An application links
# it with rustc --extern tls=target/x86_64-unknown-none/release/libtls.rlib plus one -L dependency=<dir> per
# target/x86_64-unknown-none/release/build/*/*/out and target/release/build/*/*/out directory.
cargo build -p tls --release --target x86_64-unknown-none
# AD13 HTTPS in QEMU (WHPX, -cpu host, about 1 minute): the host test server's own check, then six HTTPS cases from
# a protected application through virtio-net and call 35 to the host server (docs/AD13-TLS.md).
py -I tools/scripts/https_server.py --selftest
py -I tools/scripts/test_ad13_https.py
# AD13 DHCP and DNS in QEMU (WHPX, -cpu host, about 1 minute): net_peer.py's own check, then a lease from the host peer
# and seven names through call 44 from a protected application, on -netdev dgram to net_peer.py (docs/AD13-IP-Stack.md).
py -I tools/scripts/net_peer.py --selftest
py -I tools/scripts/test_ad13_dns.py
# AD14 model contract and Anthropic adapter (docs/AD14-Model.md): host tests of klib::model.
cargo test -p klib --lib -- model::
# Live API checks require separate billing approval. Use Ctrl+K in AgentPanel
# and enter a session-only key manually. See AD15-Agent.md, Native credentials.
# AD14 in QEMU (WHPX, -cpu host, three boots): the fixture server's own check, then the install onto
# target/ad14model/disk.img with the fixture credential as C:/Modern/Files/Model.KEY, and eleven streamed cases
# (good, auth, overload, midstream, drop, early, garbage, cancel, wronghost, refused, silent with its 15 s deadline)
# and a child process without a key file, from protected applications (docs/AD14-Model.md). A fourth boot on
# target/ad14direct drives the installed agent by name (#622): good with a tool call, wrong name, stale address,
# refusal, max_tokens, refused, drop, cancel then retry, timeout; --direct runs only that boot. About 8 minutes.
# --scrub KEY deletes the fixture key's copies under target/runs (never pass a real key on a command line).
py -I tools/scripts/model_server.py --selftest
py -I tools/scripts/test_ad14_model.py
# Run just the installed Responses portion with a disposable dummy and local TLS fixture.
py -I tools/scripts/test_ad14_model.py --responses
# Native key-file runners are disabled. Use Ctrl+K in AgentPanel for approved native sessions.
# AD14 Codex bridge (#540). These checks use no subscription. The last boots the normal agent in WHPX.
# Set $cli to the absolute path of the native Codex 0.177.3 executable, not a shell wrapper.
py -I tools/scripts/test_ad14_codex.py --host
py -I tools/scripts/test_ad14_codex.py --host --probe $cli
py -I tools/scripts/test_ad14_codex.py
# PowerShell, on the host. Run init once outside any repository using the default data directory.
py -I tools/scripts/codex_bridge.py init
# In a separate PowerShell window, set the dedicated home for this sign-in, choose ChatGPT and close
# the window afterwards. Keep the entire codex directory on the host.
$env:CODEX_HOME = "$env:LOCALAPPDATA/TempleOS/codex-bridge/codex"
& $cli login
# In the original window, serve on 127.0.0.1:47822. For guest setup see AD14-Bridge.md. Without --cli,
# serve uses CODEX_CLI or the native codex.exe inside npm's global @openai/codex package.
py -I tools/scripts/codex_bridge.py serve [--cli $cli]
# Only with separate approval for one live subscription request, use a disposable installation,
# no other clients and the default 110-second bridge deadline. From another window ask for pong
# once, then stop the listener. Do not retry or run the #444 ladder. No live call runs in tests.
py -I tools/scripts/codex_bridge.py smoke
# All three actions accept --dir DIR. Use DIR/codex for that installation's sign-in.

# AD14 Claude Code bridge (docs/AD14-Bridge.md). Its own check (needs openssl; about 10 seconds): init and serve in a
# temporary directory against the CLI stand-in claude_standin.py with Python's TLS client. Then the QEMU test
# (WHPX, -cpu host, three boots, about 3 minutes): the fixture in the guest against the bridge and an impostor bridge,
# both with the stand-in, so no subscription is used: good, badkey, fail, crash, timeout, cancel, impostor.
py -I tools/scripts/claude_bridge.py --selftest
py -I tools/scripts/test_ad14_bridge.py
# The user's manual check against the real subscription, never run by tests or agents: sign in to Claude Code first
# (`claude` once, interactively), then run the same QEMU test with the real `claude` from PATH and the one case live.
# It spends a little of the subscription's usage and wants a reply that ends with end_turn and contains "pong".
py -I tools/scripts/test_ad14_bridge.py --live
# Using the bridge by hand: make the bridge directory (default %LOCALAPPDATA%/TempleOS/claude-bridge; --dir to change),
# copy its guest/Bridge.KEY and guest/Bridge.CA to C:/Modern/Files/ on drive C, then serve on 127.0.0.1:47821.
# The bridge runs only claude-sonnet-5-6 at medium effort; the Agent.CFG model line must name that model.
py -I tools/scripts/claude_bridge.py init
py -I tools/scripts/claude_bridge.py serve
# Choose which bridge serves Eve (I82d; claude unless `use codex` ran). show prints the active profile and its
# Agent.CFG model line; serve starts the active listener and passes further options through. guest boots this
# checkout's kernel twice on a stopped, installed disk image (WHPX, TOS_TREE in a worktree, about 2 minutes) and stores
# the active Bridge.KEY, Bridge.CA and model line, keeping Agent.CFG's other lines. --selftest needs no QEMU.
py -I tools/scripts/bridge_profile.py show
py -I tools/scripts/bridge_profile.py use claude|codex
py -I tools/scripts/bridge_profile.py serve [listener options]
py -I tools/scripts/bridge_profile.py guest <disk image>
py -I tools/scripts/bridge_profile.py --selftest
# AD14 remote build in QEMU (WHPX, -cpu host, needs openssl; about 7 minutes): the fixture build service's own check,
# then drive C installed by two compatibility boots and one modern boot with eight adapter cases and the install check (docs/AD14-Remote-Build.md).
py -I tools/scripts/build_server.py --selftest
py -I tools/scripts/test_ad14_build.py
```

### ChatGPT in Agent Panel

Use the installed developer desktop with QEMU user networking and
Internet access. Leave `Agent.CFG` without a bridge profile. Run the
helper on the QEMU computer once for each sign-in. It needs Python
and OpenSSL 3.4 or newer.

```sh
py -I tools/scripts/chatgpt_signin.py
```

1. Open a project in Agent Panel. Press **Ctrl+K**, then **4**. Pick
   an account slot with **1** to **4** and press **Enter**. Choose
   an empty slot to add a registration. **M** edits the model ID.
2. For first pairing enter the helper's public 32-digit hexadecimal
   certificate fingerprint. **P** pairs a replacement helper.
3. On the same PC open [the sign-in page](http://127.0.0.1:47824/).
   Verify that its eight-character code matches Eve before continuing.
   Approve plan use on OpenAI's site. Never put a password, API key
   or browser callback in the project or task field.
4. Press **Enter** on the ready page and give the agent a task.
   **Ctrl+K** signs out. **Esc** cancels approval. Check the result
   and disconnect in ChatGPT settings if revocation is uncertain.
   [Plan limits and enabled credits](https://chatgpt.com/settings/usage)
   apply. See the [account contract](AD34-Subscription-Paths.md#agent-panel).

The helper uses loopback ports 47823 and 47824. It closes after approval.
If the certificate expires, stop the helper and move the
`TempleOS/chatgpt-signin` directory under the host's local application
data directory aside before restarting and pairing again.

```sh
# Offline host tests, then a disposable installed disk, tool call and reboot.
py -I tools/scripts/test_chatgpt_signin.py --host
py -I tools/scripts/test_chatgpt_signin.py
# Options include deny, signature, scope, state, cancel, expired, nonce,
# mismatch, limit and cut-refresh.
py -I tools/scripts/test_chatgpt_signin.py --case cut-refresh
```

Only with separate authorization for a live sign-in and up to two plan
requests, run `py -I tools/scripts/test_chatgpt_signin.py --live` with
the regular helper stopped. The launcher pairs a disposable guest and
prints the browser link. The smoke build permits only the sample folder
listing and refuses a third request. No automated gate runs this mode.

### ChatGPT plan prototype

Run from the repository root with the normal guest build and QEMU tools,
OpenSSL 3.4 or newer and cached Cargo dependencies. The
[standalone experiment](AD34-Subscription-Paths.md#direct-chatgpt-plan-prototype)
uses a fresh RAM image and leaves the installed desktop alone.

```sh
# No Internet or account. The second command includes a WHPX boot.
py -I tools/prototypes/siwc/run.py --host
py -I tools/prototypes/siwc/run.py
# Choose cancel, deny, state, signature, nonce, expired, scope, cut-grant, truncated, limit or revoke.
py -I tools/prototypes/siwc/run.py --case scope
# Contact public OpenAI endpoints from the guest without credentials or inference.
py -I tools/prototypes/siwc/run.py --probe
```

Only for a separately approved live check, run
`py -I tools/prototypes/siwc/run.py --live`. Open the printed loopback
address on the QEMU computer within nine minutes. Choose **Continue with
ChatGPT**, check the intended account and workspace, then approve plan use
on OpenAI's site. No one needs to copy codes or tokens. The test uses
one GPT-6.3 Astra request at medium effort under the account's [plan and credit settings](https://chatgpt.com/settings/usage).
It asks for `EVE_OK` and signs out automatically. Confirm both the completed
reply and revocation in the terminal. A browser redirect alone proves neither.
Never include this command in automated tests.

## AD15 agent and AD25 repair

```sh
# AD15 agent runtime (docs/AD15-Agent.md): host tests of klib::agent, then in QEMU (WHPX, -cpu host, needs openssl):
# drive C installed by two compatibility boots, the agent and adapter built with tls at opt-level z in
# target/ad15guest, and two modern boots: the agent sessions of docs/AD15-Agent.md's acceptance table against the
# scripted model fixture and the build service, then the resume after the reboot. Logs in target/ad15agent/first.log and second.log.
cargo test -p klib --lib -- agent::
py -I tools/scripts/test_ad15_agent.py
# Repeat both modern boots at 1920x1080, retaining separate logs in target/ad15agent-2/.
py -I tools/scripts/test_ad15_agent.py --scale 2
# AD15 desktop panel and the phase 11 scenario (#60, WHPX, about 15 minutes; with target/sdk/sdk.img also a boot
# that builds in the guest with the agent through `build`, T7, and a boot of supervisor phase `real` on a fresh drive
# where the scripted model builds, installs without `RBuild check`, tests and launches Hello's App, #464): drive C as above, the panel and its
# session supervisor, and two modern boots driven by keys through the QEMU monitor, each key after the log line
# it waits for (run_kernel.py's byte 0x05). Logs and the confirmation's screen dump in target/ad15ui/.
py -I tools/scripts/test_ad15_ui.py
# Repeat the scripted panel scenario at 1920x1080. The second set of logs and captures goes to target/ad15ui-2/.
py -I tools/scripts/test_ad15_ui.py --scale 2
# GUI14 choices use the same fixture in standalone mode without networking or an SDK volume.
# Run this explicitly during focused and final validation. Both WHPX boots try to shrink below
# 384x172 before checking keyboard selection and focus at scales 1 and 2. See target/ad15ui/choices-*.ppm.
py -I tools/scripts/test_ad15_ui.py --widgets
# Run GUI14 menus explicitly as well. Two standalone WHPX boots use keyboard and pointer input
# to select and cancel, dismiss during minimum-size setup, reopen, grow and shrink above the
# panel, and drag from Open to Properties. The press selects Open. See target/ad15ui/menus-*.ppm.
py -I tools/scripts/test_ad15_ui.py --menus
# GUI14 reading preferences use the AD7 installer on target/ad15ui/reading.img and two modern
# WHPX boots with networking disabled. Check visible scroll rows, wheel routing, queued drags
# in both directions, focus interruption, progress and multiline text. See target/ad15ui/reading-*.ppm.
py -I tools/scripts/test_ad15_ui.py --reading
# AD34.3. Synthetic panel entry, lock, possession mismatch, Save refused without the protected
# modal, journal failure, reboot, unlock and forget.
cargo test --locked -p tls --lib --test credentials
py -I tools/scripts/test_ad15_ui.py --vault
# AD34.4 account page on a restricted network. Exercise plan selection and back, invalid model,
# offline test, cancel and retry, OpenAI and back to Anthropic, save, restart and unlock.
py -I tools/scripts/test_ad15_ui.py --vault accounts
# AD34.3 fixed credential modal through the production code display. Check untrusted launches, compare desktop and window
# PPMs at both scales before and after protection, and scan the installed disk.
py -I tools/scripts/test_ad15_ui.py --capture
# Exercise Session admission and settlement with a synthetic publication callback.
py -I tools/scripts/test_ad15_ui.py --settlement
# Subscription bridge (I82d). The model defaults to the active
# bridge_profile.py profile: claude-sonnet-5-6, or gpt-6.2-sol after `use codex`. With gpt-6.2-sol it
# starts the Codex bridge from codex_bridge.py's default directory (made and signed in once, see the Codex bridge
# above) with the native Codex of `serve`. With claude-sonnet-5-6 it starts the Claude bridge from claude_bridge.py's
# default directory (made once with `py -I tools/scripts/claude_bridge.py init`) with `claude` from PATH. Either
# way it stores that directory's Bridge.KEY and Bridge.CA and also wants the bridge to log `served`.
# test_ad20_product.py --bridge chooses its bridge the same way.
py -I tools/scripts/test_ad15_ui.py --bridge [model name, default from bridge_profile.py]
# One step (1 to 4) of the real model's ladder (#444, docs/AD15-Agent.md "Real-model ladder"), on the same bridge:
# a fresh drive whose supervisor installs the local build and makes the workspaces Hello and Fresh, the step's
# task typed into the panel, its install question answered y. Needs target/sdk/sdk.img; up to 35 minutes, usually
# 3 to 5. Keeps target/ad15ui/ladder-<n>.log and the panel's screen dumps panel-ladder-<n>.ppm and, when the step installs,
# panel-ladder-<n>-confirm.ppm (<n> is the step; a later run of the same step replaces them). Each run spends
# the user's subscription; run it by hand only.
py -I tools/scripts/test_ad15_ui.py --bridge [model name] --step <n>
# AD25 (#445): an installed application faults, and the agent, with a scripted model, finds the fault in the
# system log, its source project, repairs, builds in the guest, reinstalls and tests it; at scale 1 and 2, WHPX.
# Needs the SDK image with the context pack (target/sdk/sdk.img by default, docs/AD17-SDK.md); about 10 minutes.
# Logs and the panel's screen dumps in target/ad25repair/.
py -I tools/scripts/test_ad25_repair.py [sdk image]
# AD18 (#63, docs/AD18-Packages.md): Tally built in the guest is installed with its build record and a revision,
# refused with records that do not match, updated, removed, returned to its previous version across a commit and a
# data cut, exported as one .XFILE in the guest (equal to the host's export of the disk), and installed from the
# package in a blank VM, where its sources rebuild the same bytes. WHPX, -nic none; needs target/sdk/sdk.img by
# default; about 15 minutes; logs and Tally.XFILE in target/ad18pkg/.
py -I tools/scripts/test_ad18_packages.py [sdk image]
# AD20 (#65, docs/AD20-Product.md) uses scripted acceptance only. The debug fixture runs the product scenario
# on an installed disk through the AD19 selector without a build host. Stages are create, reboot, update (a halting
# system candidate, rolled back), fault (AD25 repair) and offline (model recovery). Saves target/ad20/after-<stage>.img.
# --from <stage> reruns from its predecessor's disk. WHPX needs target/sdk/sdk.img by default. Allow about 10 minutes
# with cached builds. Logs, screen dumps and evidence.txt (revision, image digests, run directories) in target/ad20/.
py -I tools/scripts/test_ad20_product.py [--from create|reboot|update|fault|offline] [sdk image]

# The installed I120 release session covers the local-build chain. Requires target/sdk/sdk.img, WHPX and openssl.
# Optional stage resumes from the previous disk and the saved model port in target/ad20release.
# With TOS_KERNEL_JOBS=2 a full run boots the branch stages partial, retained, launch and restart beside the main
# chain, each as its own process with its disk, logs and evidence in target/ad20release/STAGE/.
py -I tools/scripts/test_ad20_release.py [partial|retained|refusal|create|launch|restart|reboot|update|fault|offline]
# X3 separately checks the scripted model and remote builder in target/ad20x3 with the SDK detached.
py -I tools/scripts/test_ad20_release.py x3
# AD34.6 (#627) repeats the loop in target/ad20live with a direct provider and no host service. `live dry` is the
# unbilled rehearsal. The fixture model answers the live prompts and the network is cut after the offline task's
# second exchange. Then the production image takes a synthetic key with the link down, once for Anthropic and once
# for OpenAI chosen in the panel, and a reboot must not restore it. It also checks the spend estimator.
# `live anthropic KEYFILE` and then `live openai KEYFILE gpt-4.1-mini` are billed and need the user's approval.
# PRICES in the script holds the per-token prices used (OpenAI's unverified against a bill); change them with the
# model. `live openai` reuses the disk the Anthropic run left. The key file holds one line (a UTF-8 BOM is dropped)
# of 40 to 512 of A-Z a-z 0-9 _ -: sk-ant- for Anthropic, sk-proj-, sk-svcacct- or a plain sk- key for OpenAI. Any
# other file is refused and left as it is. The key is read once and typed into Ctrl+K from memory, so run.json
# records only the label `key`. The run scans every output for the key, its hex, UTF-16 and base64 after each stage.
# Once the key was typed the key file is wiped at the end, also on failure; a run that fails earlier keeps it.
# --keep-key (the user's choice for capped keys) only skips that wipe and says so; the scan and every other rule stay.
# A refused key's error can quote its last four characters: the run masks them in the logs and fails the stage.
# Never publish target/runs or target/ad20live. spend.json lives in target/ad20live, so cargo clean resets it.
# If the harness is killed hard, QEMU keeps running with the key and can still bill: stop it with
# `taskkill /F /IM qemu-system-x86_64.exe` after checking that no other owner's VM runs.
# test_ad20_live.py checks the harness on the host: judge, ledger, scan, key file, ordering and service check.
py -I tools/scripts/test_ad20_live.py
# A billed run refuses to start while this project's bridges, fixtures, builders or proxies run, and fails when a
# new TCP listener (IPv4 or IPv6) appears. QEMU networking is not restricted: the check that every exchange reached
# the provider is post-hoc, from the host each exchange announced. A watcher stops QEMU after 25 exchanges in a stage
# (3 for a ping) or before the next exchange could pass an estimated 5 USD for the provider (the hard cap is 5 USD at the provider). spend.json keeps the
# estimates across runs. ledger.txt, services.txt and evidence.txt hold the record.
py -I tools/scripts/test_ad20_release.py live dry
# `--resume repair` after `live anthropic KEYFILE` or `live dry` runs repair, offline and the last stage from the
# last.img the previous run saved after fault. It refuses unless evidence.txt's last run started at this head or an
# ancestor, judged create and fault ok and no later stage, and saved that last.img. The dry rehearsal lives in
# target/ad20live-dry: there `--resume repair` first runs create and fault on the fixture, then resumes.
py -I tools/scripts/test_ad20_release.py live dry --resume repair
# #641 uses WHPX, the extracted tree (TOS_TREE), openssl and one new target/preview directory.
# Keep the release medium and SDK unchanged for the entire chain. Run from the checkout root.
py -I tools/scripts/test_eve_preview.py --check
py -I tools/scripts/gate_overlap.py --sdk
py -I tools/scripts/mkrelease.py
py -I tools/scripts/test_eve_preview.py
# Resume only at a committed boundary on the original clean revision. Keep target/runs,
# target/preview and the same disk file. Archive pending or failed runs before starting fresh.
py -I tools/scripts/test_eve_preview.py --resume
# With an existing complete chain, --check verifies disk, evidence and negative controls.
# After a rebase supply the SHA-256 recorded independently for that completed chain.
py -I tools/scripts/test_eve_preview.py --check [chain-sha256]
rustc --edition 2024 --test tools/apps/session_requests.rs -o target/session_requests.exe
target/session_requests.exe
# Historical debug fixture bridge checks are outside AD20 acceptance. No live smoke is required.
# The host-only harness checks use stand-ins and need no VM or live inference.
py -I tools/scripts/test_ad20_bridge.py
# Exports an installed application of a disk image as one .XFILE package (D27), the bytes the guest's app_export
# writes for the same disk; check verifies a package's digest and format and lists its members (AD18).
py -I tools/scripts/app_export.py export <disk.img> <app> <out.XFILE>
py -I tools/scripts/app_export.py check <file.XFILE>
cargo build --target x86_64-unknown-uefi
# Kernel: lint, then build and boot in QEMU under OVMF to the desktop. run_kernel.py prints the serial log.
# Once both terminals log "prompt" and Adam logs "Adam serves", it opens a third with <CTRL-ALT-T> and
# types "Reboot;", which ends the run (about 20 seconds with -accel whpx). With a screenshot path nothing is typed by default and the
# screen is saved at the timeout. In typed keys, bytes 0x14, 0x03 and 0x04 are <CTRL-ALT-T>, -C and -D, 0x01 waits
# two seconds, 0x02 runs a QEMU monitor command up to the next line feed, and 0x05 waits until a line of the log starts with the text
# up to the next line feed after the place the previous 0x05 found (texts joined by byte 0x1F must each start such a line,
# in any order, and the next 0x05 searches after the last of them; past the deadline the run fails at stage keys); after 0x14 the rest waits until the terminal it opened prompts (the prompt.task of the task its ctrlaltt.task event names),
# and without that prompt, or past the deadline, the run fails at stage keys and run() raises. The debugger logs "dbg prompt" when it waits
# for a line. The whole edit, build, boot, accept, evidence, keep-or-revert loop is docs/AD3-Development-Recipe.md.
# test_kernel.py boots it fifteen times (six deliberate faults, seven machine set-ups, one of them with
# -accel whpx, tools/scripts/test_jobs.HC, and the debugger driven on the desktop under -accel whpx); on the
# desktop it types RawPrint lines into a terminal and finds their output in the log (allow 10 minutes).
# test_kernel_ref.py runs probes/CpuState.HC on the reference machine and compares its "ref key=value" lines
# with the kernel's (about 110 seconds under the default TCG, 75 under WHPX). It types nothing, and the kernel must
# still run at the 60 s limit. Needs vm/ref-base.img.
# Built with KERNEL_TRACE set, the kernel logs each HolyC function's address and every throw; the linker
# writes target/kernel.map, which names the Rust function a fault dump's rip lies in.
# Every boot is recorded in target/runs/<id>/: its own esp/ (kernel, RAM disk image, Test.HC), ovmf-vars.fd,
# serial.log, kernel.map, source.diff and run.json (source revision and dirty state, toolchain versions, build
# settings, QEMU command line, firmware and image hashes, typed keys, and the result or the stage that failed).
# run.json also holds guest_events: bounded decoded serial events, counters, limits and recording errors,
# recorded after the VM stops. The runner's dev-guest-events build emits bounded events; release does not.
# For one known run in PowerShell, check run.json for revision and result before narrowing the log.
# Select-String -LiteralPath target/runs/<id>/serial.log -Pattern 'termination[.]' -Context 2,2
# This excerpt shows termination only. Keep the run ID and line number. Inspect the original around
# the first relevant diagnostic if events are missing, truncated or inconsistent with the result.
# Once a protocol marker appears, key injection waits for validated ready/prompt counts instead of text.
# --replay boots a recorded run's kernel, image and firmware again with its QEMU arguments and keys, and
# refuses when any of them no longer has its recorded hash. Of the finished runs, the TOS_RUNS_KEEP (default 20)
# that ended last are kept, failed runs included; a run without a result is never removed.
# In a worktree without extracted/, TOS_TREE names a read-only extracted tree, for example the main checkout's
# (run_kernel.py and test_kernel_suite.py). test_run_kernel.py tests the run records without booting.
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
# Optional Ctrl-Alt-D development trace; adds dev-debugkey-trace to dev-guest-events and records the
# environment value and build command in run.json. Only the exact value 1 enables it; default unchanged.
TOS_DEBUGKEY_TRACE=1 py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
# Boot profile (I54, #775): TOS_PROFILE is written to Profile.TXT of the boot volume. run_kernel builds KERNEL_ADAM=dev
# unless the environment or build_env sets it (build_env None removes it). In that build compatibility, or no file,
# boots Adam; a kernel without it boots Eve without the file and refuses compatibility. Release media never have it; modern starts the protected runtime (#38) with the supervisor of /Modern/Run.TXT, or without that file the session
# supervisor /Modern/Session.ELF (I106), and halts when neither is there; any other value is refused.
TOS_PROFILE=modern py -I tools/scripts/run_kernel.py [timeout-seconds]
# Seven boots under -accel whpx: no file, compatibility, modern (with -cpu host), an invalid name and a 65-byte file,
# then a kernel without KERNEL_ADAM: no file boots Eve, compatibility is refused (about 2 minutes).
py -I tools/scripts/test_profile.py
# Modern display (AD11, I57): TOS_DISPLAY is written to Display.TXT, the resolution the modern profile asks for.
TOS_PROFILE=modern TOS_DISPLAY=1920x1080 py -I tools/scripts/run_kernel.py 25 target/modern.ppm
# Eight boots, seven modern with geometry and halt screen hash checks, one compatibility.
py -I tools/scripts/test_display.py
```

## Modern profile tests: AD6 to AD16 and the GUI

```sh
# AD6 protected processes (#38): builds the debug kernel and the tools/fixtures/ad6 programs (rustc, x86_64-unknown-none),
# boots the modern profile once under "-accel whpx -cpu host" and checks the supervisor's S2 to S6 and S13 test events,
# equal start and end counts, and no halt (about 30 seconds). Exit 2 means not run: the CPU lacks SMEP, SMAP, NX or syscall.
# This test, test_ad6_sched.py and test_ad7_loader.py add "-cpu host" to a TOS_QEMU_ARGS that names WHPX but no CPU:
# QEMU's default model under WHPX lacks SMEP and SMAP, which the modern profile refuses (#332).
py -I tools/scripts/test_ad6_memory.py
# AD6 preemption and cancellation (#39): the same build with tools/fixtures/ad6/sched.rs as the supervisor, one modern
# boot under "-accel whpx -cpu host"; checks the S7 to S10 and stray-interrupt test events, a call that used up its slice, both CPU counters across yields, T_peer and T_clean under 50 ms, equal counts at
# the start and the end and after S10's first and last measured cycle (after 128 that fill the system log), and no
# halt (about 30 seconds). Exit 2 means not run.
py -I tools/scripts/test_ad6_sched.py
# AD7 application loader (#40): the same build with tools/fixtures/ad7/loader.rs as the supervisor, the AD6 peer, the
# application tools/fixtures/ad7/app.rs with three arguments and nine malformed copies of it; one modern boot under
# "-accel whpx -cpu host". Checks the S11 and S13 test events, each copy refused with its klib::elf reason (the last,
# too large to map, with its mapping failure) and no process,
# equal counts around the refusals and at the start and the end, the arguments and exit status 42, the map_anon
# refusal at the 16 MiB bound, and no halt. Also the memory grants of X2 (#321): the S13grant event (S13 at a
# 64 MiB grant, its page refusal at that bound) and the grant event (refused grants and a cancelled process
# holding 1 GiB, with equal counts around both and the pool 1 GiB lower while it held it); QEMU's default -m 2048
# gives a pool of about 1,450 MiB (about 30 seconds). Exit 2 means not run.
py -I tools/scripts/test_ad7_loader.py
# AD7 application services (#41, docs/AD7-Services.md): installs onto target/ad7svc/disk.img with a
# KERNEL_NVME=qemu compatibility boot and puts an oversized and a compressed file on drive C with a second
# one, then boots the modern profile with that disk on QEMU NVMe: standard streams, exit status 7, a file
# round trip through the journal of drive C, the file, handle and diagnostic bounds, source-linked
# diagnostics, a crash of one of two applications, equal counts; then a modern boot without the disk and one
# of a KERNEL_JOURNAL_FAULT=io kernel (writes fail with E_IO, drive C turns read-only), and a host read of
# the disk (five boots, about 5 minutes). Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides
# "-accel whpx -cpu host".
py -I tools/scripts/test_ad7_services.py
# AD8 projects, checkpoints and installed applications (#43, docs/AD8-Install.md): installs onto
# target/ad8inst/disk.img, seeds it with what the file service cannot write in a second compatibility boot,
# then modern-profile boots: installs with a build record refused over a regular file without a changed byte on
# the disk, unapproved and approved, and their successful controls (#827), projects, checkpoints and restore, their bounds,
# manifest refusals, install and launch, the same after a reboot, a version-2 manifest whose memory=64 grant the
# launched process gets (X2, #321), an install cut after and one cut before the
# journal's commit point (KERNEL_JOURNAL_FAULT=commit and data kernels), removal, and a host read of the disk
# (about 7 minutes under WHPX). Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
py -I tools/scripts/test_ad8_install.py
# AD9 command shell (#44, #45, docs/AD9-Shell-Contract.md): installs onto target/ad9shell/disk.img, then one
# modern-profile boot where a session installs fixture commands and types 62 lines into tools/apps/shell.rs:
# quoting, variables, globs, redirection, pipelines and their 1 MiB bound, exit statuses, launch failures, terminal input and
# cancellation, compared line by line, with equal counts (about 2 minutes). Exit 2 means not run.
# TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host". The parser and expander alone:
# cargo test -p klib --lib shell
py -I tools/scripts/test_ad9_shell.py
# AD10 file commands (#46, docs/AD10-Files-Contract.md): installs onto target/ad10files/disk.img, then one
# modern-profile boot where a session installs pwd, ls, find, cp, mv, rm and mkdir (tools/apps/files.rs), makes
# a tree with 400 files in eight projects, checks calls 32 and 33 and types 97 lines into the AD9 shell: empty
# directories, names with spaces, large traversals, denied paths and three cancellations, compared line by line,
# with equal counts. Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
# The in-place rename alone: cargo test -p klib --test dsk renames
py -I tools/scripts/test_ad10_files.py
# AD10 text commands (#47, docs/AD10-Text-Contract.md): installs onto target/ad10text/disk.img, then one
# modern-profile boot where a session installs tools/apps/text.rs as cat, grep, head, tail, wc, sort, uniq and diff
# and types 39 lines into the shell: the reference pipeline cat | grep | sort | uniq, recursion, errors, empty and
# large input, a 1 MiB middle stage, typed input and a cancel, each stream compared line by line, with equal counts
# (about 2 minutes). Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host". The commands
# alone, against the contract's vectors: cargo test -p klib --lib text
py -I tools/scripts/test_ad10_text.py
# AD11 windows, focus and input (#49, docs/AD11-Windows.md): two wheel boots, at 1280x800 and
# 1920x1080, in which a culprit makes malformed window calls and faults, and the host types keys and moves and
# clicks the PS/2 mouse and turns its wheel (GUI9) through the QEMU monitor. The test checks the Alt+Tab
# preview and restore (GUI10), snap preview, tiling and drag-away restore (GUI21). After force close, check modal routing and menu dismissal (GUI13), then the
# final frame against the logged hash. A third boot drops the wheel ID and checks a three-byte mouse drag
# and a keyboard move after reset (130 s deadline per boot). Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides
# "-accel whpx -cpu host".
py -I tools/scripts/test_ad11_windows.py
# GUI41 USB input in the modern profile (#392, docs/AD11-Windows.md W6): the same two boots in a KERNEL_USB=qemu
# build on a machine without an i8042, with usb-kbd and usb-mouse on qemu-xhci, so the monitor's keys and mouse
# reach the desk over USB. Check that unplugging a mouse with a snap preview clears the outline and leaves
# the window floating. The final frame check and 140 s deadline apply. Exit 2 means not run.
# TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
py -I tools/scripts/test_gui41_usb.py
# AD12 desktop shell (#50, docs/AD12-Shell.md): installs onto target/ad12shell/disk.img, then two
# modern-profile boots of a KERNEL_NVME=qemu kernel on it, at 1280x800 and 1920x1080, without a network
# device: the supervisor installs one application under three names, and the host drives the launcher, the
# panel, leap day in UTC and March 1 with UTC+13 seeded between boots (GUI16), call 34 in UTC,
# 16 tasks with overflow and middle-click close (GUI7), screen and focused-window captures
# compared with QEMU pixels after extracting drive C (GUI25),
# the clipboard, the agent placeholder and a failed launch
# through the QEMU monitor. Check the screen hash after Alerts opens on the failed launch, app notification and fault (150 s deadline per desktop boot).
# Exercise shot-read alone and with a distinct same-boot retry, then shot-home and shot-replay.
# Compare raw RedSea entries across the volume. Verify a small SDK fixture on namespace 2,
# reject pending, damaged or duplicate journals and degraded GPTs,
# check restored AD8 and AD19 layouts for missing journals, then check recovery and directory collisions on C.
# Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
py -I tools/scripts/test_ad12_shell.py
# GUI24 session supervisor (#375, I106, docs/AD12-Shell.md): installs onto target/gui24/disk.img, then five
# modern-profile boots of a KERNEL_NVME=qemu kernel: a Run.TXT boot that seeds Notes and Startup.TXT and is not
# restarted (the negative control), the session without Run.TXT at 1280x800 and 1920x1080 starting Notes from
# the list and the launcher, session.rs built with --cfg session_test, which exits at its first launch request
# and is restarted with "restart" to serve the launcher without the list (#467), and a Session.ELF that ends,
# restarted 8 times and then refused (about 7 minutes).
# Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
py -I tools/scripts/test_gui24_session.py
# AD12 editor (#52, #366, #386, #578, #580, #698, docs/AD12-Editor.md). Two setup boots install
# target/ad12edit/disk.img. The full run adds fourteen boots per scale at 1280x800 and 1920x1080 without networking.
# One extra default boot checks Escape after a refused draw with and without a queued resize (60-second timeout).
# --drafts adds nine per scale (20 total). Test two journal cuts and reboots, guarded initialization,
# fragmented refusal, autosave, collision, legacy recovery and confirmed orphan removal (180 s per boot).
# --recover adds two per scale (6 total), GUI71 recovery (600 s timeout)
# and the Save As conflict boot (150 s). These cover competing writers, crashes and full-drive refusal.
# Use --project for only the confined Editor boot
# with active scan cancellation, query replacement, partial results, draft preservation, stale targets,
# highlighted source and quick-open. Another boot covers find and replace, redo, a typed
# tab and Save As over an existing file. The others exercise Open, Save As, replacement and dirty prompts,
# parent input blocking, saved bytes, source locations and stale handles. The second editor starts with
# "hits.txt:2", is resized and stays open for the final screen hash comparison: the dump at the timeout must
# equal one of the last four logged hashes, since the fixture keeps logging until QEMU quits (#749).
# test_ad12_editor_oracle.py checks that comparison without a VM. The project boot checks
# a 64 KiB CRLF save byte for byte. Other editor boots have a 150 s timeout. Exit 2 means not run.
# TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host".
py -I tools/scripts/test_ad12_editor.py
py -I tools/scripts/test_ad12_editor_oracle.py
# AD12 desktop terminal (#51, #485, docs/AD12-Terminal.md): three modern-profile boots per scale of a KERNEL_NVME=qemu kernel,
# at 1280x800 and 1920x1080, without a network device, each on target/ad12term/disk-<width>.img installed afresh: the
# host starts the terminal from the launcher, runs the reference pipeline, cancels a runaway command while Notes
# answers, runs the pipeline from /t/src (GUI30), copies and pastes, cancels a queued command that writes prompt and control bytes (GUI48),
# forces a shell restart, recalls a line, types input to sort, resizes, maximises
# and restores (GUI5), minimises and restores (GUI6) the window, turns the mouse wheel one step up and back (GUI9) and ends both applications; the counts before
# and after must match, nine dumps are checked by their pixels and
# the first boot ends with a screen dump whose hash must equal the logged one. A reboot of the same drive C
# checks recall, call 55 output bounds, install and removal during Tab completion, nested files, confinement,
# echo, clear, ps and kill (#486), including a separate test shell with the right to end a process.
# GUI65 (#574) checks examples against the distribution lists, compares Terminal keys with Settings
# and exercises offline search, remaps, missing topics, Ctrl+K and scrolling on a third boot.
# target/ad12term keeps help-manifest.txt (ELF source, length, CRC32 and SHA-256),
# <size>-help.log, <size>-bindings.ppm, <size>-input-full.ppm and <size>-help{,-up,-back}.ppm for each scale.
# cargo test -p klib --lib offline_help
# Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host". The scrollback alone:
# cargo test -p klib --lib term
# cargo test -p klib --lib shell_session
# Verify target/sdk/sdk.img, attached read-only as NVMe namespace 2 on all terminal boots.
py -I tools/scripts/gate_overlap.py --sdk
py -I tools/scripts/test_ad12_terminal.py
# The modern desktop's fonts (docs/AD12-Look.md): cuts DejaVu Sans and DejaVu Sans Mono from <dir> to
# printable ASCII into tools/fonts/Sans.TTF and Mono.TTF; needs fontTools. matplotlib ships both
# under mpl-data/fonts/ttf. run_kernel.py puts them in Fonts/ of the boot volume of every boot that sets
# a profile; the AD12 tests build applications that include desktop/src/look.rs against the guest build
# of fontdue and tiny-skia (test_ad6_memory.look_args).
py -I tools/scripts/make_fonts.py <dir>
# AD16 workspace confinement (#58, docs/AD16-Policy.md): one modern-profile boot of a KERNEL_NVME=qemu kernel on
# target/ad16policy/disk.img installed afresh. The supervisor launches the probe confined to the project ws and
# checks refused launch flags, nested operations and every route out of ws, inheritance by its children, read-only confinement,
# cancellation of a tool holding a file open to write, and a flooding tool's bounded queue; the counts at the
# start and the end must match (about 2 minutes). Exit 2 means not run. TOS_QEMU_ARGS_BASE overrides
# "-accel whpx -cpu host". The rules alone: cargo test -p klib --lib policy
py -I tools/scripts/test_ad16_policy.py
# GUI26 process and resource calls (#377, docs/AD6-Process-Contract.md, I111): installs onto target/gui26procs/disk.img,
# then two modern-profile boots of a KERNEL_NVME=qemu kernel from a copy of it, at 1280x800 and 1920x1080: the supervisor
# checks the list and the totals, a confined probe that sees only itself, a culprit's bad arguments and its end of a
# spinner once granted the right, a force close by two Alt+F4 presses that also ends the spinning grandchild of the
# window's process (GUI4), and a window drawing both records. Counts before and after must match. The host pauses
# QEMU for each of two dumps and acknowledges each after resuming. Guest hashes bracket each dump. At least one
# pair must agree, and each dump must match its geometry and a bounding hash. The last hash ends the boot
# (150 s deadline). Run py -I tools/fixtures/gui26/test_frame.py for the host redraw controls. Exit 2 means
# not run. TOS_QEMU_ARGS_BASE overrides "-accel whpx -cpu host". The rules alone: cargo test -p klib --lib procs
py -I tools/scripts/test_gui26_procs.py

# GUI28 (#379). Refuse live RAM and journal-free C. Replace a 48 MiB settings file
# with 62 journal slots and refuse with 20, then verify a separate write in each case.
# With Modern absent and a full 24-block root, verify creation and reboot with
# 35 slots, refusal with 20 and a follow-up write in both cases.
# Install on target/gui28/disk.img.
# Check a successful write, pre-header failure and reset at scale 2. Use X4's
# post-header home-write fault, reboot normally and verify the replayed file.
py -I tools/scripts/test_gui28_settings.py
# GUI29 (#380). Install on target/gui29/disk.img. Run only Display on a disposable
# copy with --display, or only the Updates page (fresh, trial, rollback, refusals) with --updates. The full command also checks a live
# palette change, a draft across two external writes, clean refresh and composed frames.
# On three release boots (scales 1, 2, 1) the launcher copy refuses +15:00 and saves +5:30, a
# copy typed in Term is refused E_RIGHTS, each reboot reads the last value back and
# scale 2 also saves -3:30 and shows the other pages. Guest Print Screen files must
# show the correct message or page body and palette. Logs and dumps in target/gui29/.
# Exit 2 means not run. The rules alone: cargo test -p klib --lib prefs
py -I tools/scripts/test_gui29_settings.py
# GUI32 (#383). Install on target/gui32/disk.img, then boot at scales 1 and 2: bad app_open and app_spawn
# arguments, files no application opens, a confined caller, the full launcher queue, the default application,
# the settings' choice and its clearing, two editors of the opened file and the stored settings file. Exit 2 means
# not run. The rules alone: cargo test -p klib --lib app settings
py -I tools/scripts/test_gui32_open.py
# GUI33 (#384). Five boots on one installed C. Check both settings files, event 7,
# a failed theme write, an offset change with a file choice, pixels and screen hashes.
# To run the offset boot with the previous kernel, set GUI33_PREVIOUS_EFI to an
# absolute path to its debug kernel.efi (GUI32 aca92cf5, KERNEL_NVME=qemu,
# cargo build -p kernel --target x86_64-unknown-uefi --features dev-guest-events).
# Without this variable the current kernel handles all five boots.
py -I tools/scripts/test_gui33_themes.py
# GUI34 (#385). Regenerate the checked-in raw artwork only when the prototype paths change.
powershell -NoProfile -STA -File tools/scripts/gui34_icons.ps1
# Launch with valid, missing and invalid icons and change the icon while a window is open.
# Check package limits and source membership without QEMU.
py -I tools/scripts/test_gui34_icons.py --host
# WHPX boots cover both scales, full 128-block Modern, Apps and history directories,
# guarded installs, short journals for install
# and rollback, checkpoint replay, install and rollback cuts,
# revision restore and matching guest and host exports. Evidence goes to target/gui34/.
py -I tools/scripts/test_gui34_icons.py
# Check bundled artwork and host export after a fresh desktop distribution boot.
py -I tools/scripts/distribution.py desktop gui34fresh
py -I tools/scripts/test_distribution.py --boot target/distributions/gui34fresh
py -I tools/scripts/test_gui34_icons.py --product target/distributions/gui34fresh
# GUI37 (#388). Choose layout, repeat delay and rate, and pointer speed through Settings
# on a blank journaled NVMe C. Scale 1 types de on PS/2 at 200 % pointer speed;
# scale 2 types us-intl on USB at 50 % and holds X for five characters at 1000 ms and 2 a second.
# A granted culprit passes bad arguments to calls 56 and 57 in both boots (about 2 minutes).
# Use --host for the klib rules alone. Screen dumps and logs go to target/gui37/.
py -I tools/scripts/test_gui37_input.py
# GUI55 (#563). Two boots on one blank journaled NVMe C: scale 1 moves keys with Settings'
# Shortcuts page by keyboard alone and checks refusals and the keys a window gets; scale 2
# loads them at boot and resets all. Use --host for the klib rules alone. Output: target/gui55/.
py -I tools/scripts/test_gui55_keys.py
# GUI20 (#371). The power menu and call 64: two development boots (scale 1 asks about unsaved
# work, cancels, then shuts down through S5; scale 2 uses the Power button and restarts). Kind 2,
# the compatibility restart, was removed (#775) and is refused. --host runs the host tests alone;
# --runner runs the same two boots. Output: target/gui20/.
py -I tools/scripts/test_gui20_power.py
# GUI56 (#564). Two boots on one blank journaled NVMe C: scale 1 pins, moves and inspects
# panel entries by keyboard and marks attention; scale 2 loads the pins and recent projects,
# launches from a pin, removes an application and clears the history (about 1 minute under WHPX).
# Use --host for the klib rules alone. Output: target/gui56/.
py -I tools/scripts/test_gui56_pins.py
# GUI18 (#369). Two boots without a NIC at scales 1 and 2: the status area's first states, Settings
# from each indicator by pointer and keys, and the agent indicator through a stand-in agent's run,
# fault and exit (about 1 minute under WHPX). Use --host for the desktop rules alone.
# Output: target/gui18/.
py -I tools/scripts/test_gui18_status.py
# GUI36 (#387). Use --host for the viewer and controlled window event tests alone.
# The full run also installs a disposable desktop with a synthetic fault fixture,
# launches Logs from Eve and the shell, and checks its initial filter and minimum
# size at both scales. See target/gui36/ for logs and screen dumps.
py -I tools/scripts/test_gui36_log.py
# GUI27 (#378). Use --host for the task manager's sorting, shares, histories and end rules alone.
# The full run installs a disposable desktop with the culprit and spinner Spin, marks it not
# responding, opens Tasks with Ctrl+Shift+Esc, refuses two unconfirmed ends, ends it, then starts
# Logs and the task manager again, at both scales (about 4 minutes). See target/gui27/.
py -I tools/scripts/test_gui27_tasks.py

# GUI31 (#382). With no argument, build desktop. Optionally supply a fresh desktop
# or developer build. Check Files, Edit and saved bytes at both scales on installed
# QEMU disks. Check wide moves, parent links, budget refusal and journal replay
# before and after the durable commit on separate copies of the installed disk.
py -I tools/scripts/test_gui31_files.py
py -I tools/scripts/test_gui31_files.py target/distributions/desktop
```

## Release kernel, replay and the kernel gates

```sh
# The release kernel (dev features compiled out, so no guest events; readiness uses the "prompt" text).
# TOS_RELEASE=1 makes run_kernel.py build and boot it and records profile "release" in run.json.
cargo build -p kernel --target x86_64-unknown-uefi --release
TOS_RELEASE=1 py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
py -I tools/scripts/run_kernel.py --replay target/runs/<id>
py -I tools/scripts/test_run_kernel.py
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
```

## Multicore and power

```sh
# Multicore. TOS_SMP=<n> gives every boot of test_kernel.py "-smp <n>"; test_kernel_ref.py takes -smp from
# TOS_QEMU_ARGS for both machines. test_mp.HC (jobs, Spawn, Kill, ticks and lock{} on every core) runs as
# TOS_TEST_HC and with tos_ref.py run under the same -smp, with identical output. test_multicore.py runs every
# Demo/MultiCore program on both desktops at each core count and compares them (about 10 minutes a count).
TOS_SMP=4 py -I tools/scripts/test_kernel.py
TOS_QEMU_ARGS="-accel whpx -smp 4" TOS_TEST_HC=tools/scripts/test_mp.HC py -I tools/scripts/run_kernel.py 120
py -I tools/scripts/test_multicore.py [cores ...]
# The multicore fault and cancellation paths, one KERNEL_FAULT build each under WHPX: cmp_pause (Kill of a task inside a
# compiler operation waits for its end), ap_slow, ap_stuck and ap_noack (the Seth hand-over's fence, NMI and fail-closed
# panic); about 2 minutes.
py -I tools/scripts/test_mp_faults.py [cmp_pause|ap_slow|ap_stuck|ap_noack ...]
# Reset and power-off under -accel whpx: Reboot on -M pc and -M q35, PowerOff on both, and PowerOff refused
# with SCI_EN clear; checks the logged path and QEMU's exit code (five boots, about 2 minutes).
py -I tools/scripts/test_power.py
```

## Release workflow

[release.yml](../.github/workflows/release.yml) builds the look-only preview on GitHub from the source and the original disc, whose SHA-256 it checks. It starts only by hand. The first command builds and keeps the files as an artifact for a test. GitHub offers it once the workflow is on `main`, and in a public repository any signed-in user can download the artifact. A version tag also makes a **draft** release with [these notes](../.github/release-notes.md), which describe 5.1 and need an update for a later version. Nobody else sees the draft until a person publishes it on the Releases page.

```sh
gh workflow run release.yml --ref BRANCH
git tag v5.1 && git push origin v5.1
```

The workflow does not boot the image. Its SHA-256 is in the run's summary. A local build has a different one, because the programs contain folder names of the computer that built them. So before publishing, run the checks of `test_preview.py` on the downloaded image. The script has no option for this and always builds its own image. Keep the full image and the compiler volume out of releases ([licence notices](Distribution.md#licence-notices)).

## NVMe and install

Build the AD27 release medium for QEMU with the UEFI and bare-metal Rust targets installed and the locked crates cached. Set `TOS_TREE` to the read-only extracted tree in a worktree without it. The build replaces only `target/TempleOS.img` as its output and accepts no destination argument. The raw 130 MiB GPT disk has one 128 MiB FAT32 ESP. `EFI/BOOT/BOOTX64.EFI` starts the selector. `E` tries Eve from `EFI/TOS/KERNEL.EFI` and the `TEMPLEOS.IMG` built with `mkimage.py --live`, without mounting NVMe. The release kernel has no Adam (#775): only a `KERNEL_ADAM=dev` build adds `A` (Try Adam). Distribution bundles use the same selector, release kernel settings and Eve installer. Eve starts the [desktop applications](Distribution.md#image-contents) on a fresh 32 MiB RedSea drive C in RAM. The panel warns that changes are lost at power-off. Choose `I` then `Y` at the live menu, or Try Eve, then open the launcher with Super+Space and choose Install. Select a blank QEMU NVMe disk by number, choose `E` for Eve, then press `Y` to install or Esc to cancel. Remove the live image before rebooting the [installed system](P7-Install.md).

Each invocation builds both EFI programs and stages the session in a fresh directory under `target/`. It sets `KERNEL_PRIVATE_MAP=1` so the linker map stays in Cargo's private output directory. Ordinary builds keep `target/kernel.map`. The release script disables PDB generation to omit path-dependent debug identifiers and defaults `SOURCE_DATE_EPOCH` to 1767225600 (2026-01-01 UTC). RedSea tools use this variable as UTC seconds when set and retain local time otherwise. The script replaces the image only after writing it completely and removes its build directory on success or failure.

The release builder uses Python 3.11 or newer to read the UEFI flags from `.cargo/config.toml`. For the kernel and selector it passes those flags and `-Clink-arg=/DEBUG:NONE` through `CARGO_ENCODED_RUSTFLAGS`. This overrides ambient Rust flags for that Cargo invocation only.

The test builds twice in independent directories at the fixed epoch with different ambient flag overrides and checks the GPT and ESP against the source files. WHPX boots with networking disabled check the idle menu without an Adam entry, cancellation, Try Eve, refusal of a disk with only byte 511 set and both installations. Install from the live menu writes Eve on a 512 MiB disk, and Try Eve then installs on a second 544 MiB disk. `check_install.py` verifies both layouts and the selected profiles. Each installed disk boots alone. The first disk must keep its SHA-256 throughout the second install. Two more boots use a separate `KERNEL_AHCI=qemu` kernel and verify that Try Eve and confirmed Install both skip AHCI and leave a disposable RedSea disk unchanged. On the release medium alone, Try Eve launches Edit and Term, saves and reopens a file, then boots again to check that the file is gone. The test checks the full launcher list and opens the Agent placeholder by keyboard and mouse without replacing the power-off notice. The same save with an installed disk attached must leave its SHA-256 unchanged. Screens are saved as `target/live-{menu,eve,eve-file,eve-agent,install-live,install-confirm,install-eve,install-refused}.ppm` and `target/installed-eve.ppm`.

```sh
py -I tools/scripts/mkrelease.py
py -I tools/scripts/test_release.py [--host]  # --host skips QEMU
```

The look-only preview of Phase 8 (D41, #854) is a second image, `target/TempleOS-look.img`. Its kernel and selector are built without `KERNEL_NVME`, so no driver claims a disk controller, and neither the menu nor the launcher offers Install. Its kernel takes USB keyboards and mice from one approved controller, and only behind an AMD IOMMU ([the preview](P7-USB-Runtime.md#the-look-only-preview-808)). The image has run in QEMU and on the Phase 8 PC. Its test builds it and boots five machines: one with a writable USB stick and four writable disks, whose SHA-256 must not change, and without an IOMMU, so that USB is refused; one behind `amd-iommu` without a PS/2 controller, whose USB keyboard must save a file; one with a 32-bit HPET counter that wraps (`KERNEL_HPET=32`, debug builds only); one with a kernel fault when a second window opens (`KERNEL_FAULT=eve-ud`), whose halt screen must replace the desktop, have the logged hash and show the fault; and the preview itself, stopped by a double fault made over QEMU's gdb port, whose halt screen must show the fault and leave 4 KiB of the 16 KiB fault stack unused. Screens are saved as `target/preview-{menu,eve,usb,desk,halt,halt-release}.ppm`.

```sh
py -I tools/scripts/mkrelease.py --look-only
py -I tools/scripts/test_preview.py
```

```sh
# NVMe on QEMU's emulated device, image files under target/ only: builds with KERNEL_NVME=qemu (the development
# admission route) and boots: read, write with flush and an out-of-range throw on the GPT fixture, a host check of the
# image, persistence in a second QEMU process, a blank disk, a default build refused at admission, a corrupt table, and
# one boot per injected fault (KERNEL_NVME_FAULT=timeout|frozen|cid|status|offline|slow; sdkwrite is test_sdk.py's; another value fails a debug build, release builds ignore it), about 3 minutes.
# mknvme_fixture.py makes the 64 MiB GPT and RedSea image (or a corrupt one) and checks it afterwards.
py -I tools/scripts/test_nvme.py
py -I tools/scripts/mknvme_fixture.py make|make-corrupt|check <img> [text]
# Install onto QEMU NVMe images under target/install only (KERNEL_NVME=qemu KERNEL_USB=qemu, WHPX, about 7 minutes):
# an install stopped before the MBR (KERNEL_INSTALL_FAULT=stop), its recovery, refusals with unchanged hashes, and two boots
# of the installed image alone (run_kernel.run(esp=False)) with USB input, writing C:/P7Persist.TXT gen1 then gen2,
# then an install with the desktop's fonts and EFI/TOS/PROFILE.TXT "modern" (run_kernel.run(install_profile=...))
# whose installed image boots the modern profile with both fonts loaded; its screen goes to target/install/modern.ppm;
# a release kernel (TOS_RELEASE=1) that installs the image of mkimage.py --session and whose installed image boots
# into the session supervisor and opens its launcher (#467), screen target/install/release.ppm;
# and a reinstall over a disk with a zero LBA 0 but an old slot B and a newer record copy 1 (AD19). Disks are 512 MiB.
# Needs rustc with the x86_64-unknown-none target, for the modern desktop's test_ad11_windows fixtures and the session image.
# check_install.py reads an installed image independently (GPT, FAT32 ESP files, AD19 slots and boot-state record,
# RedSea data) or reports blank/installed; slots and record print the AD19 state; write-slot, flip and write-record
# make slot and record states on an image under target/ (docs/AD19-Update.md). test_check_install.py tests its
# readers and writers against fixed bytes, the same as klib/tests/ref/Update.txt (--write regenerates that file), no VM.
py -I tools/scripts/test_install.py
# Give the source kernel in its ESP directory. Direct boots use EFI/BOOT/BOOTX64.EFI with EFI/TOS/SELECT.EFI.
# AD28 live boots use EFI/TOS/KERNEL.EFI with the selector at EFI/BOOT/BOOTX64.EFI.
py -I tools/scripts/check_install.py check <img> <source-kernel> <TempleOS.IMG> [data-out-dir] | state <img>
py -I tools/scripts/check_install.py slots <img> | record <img>
py -I tools/scripts/check_install.py write-slot <img> <a|b> <kernel> <image> [manifest signature] | write-slot <img> <a|b> zero
py -I tools/scripts/check_install.py flip <img> <a|b> <offset> | write-record <img> <0|1> zero | write-record <img> <0|1> [torn=N] [field=value ...]
py -I tools/scripts/test_check_install.py [--write]
```

## AD19 updates

```sh
# AD19 boot selector (docs/AD19-Update.md): a second UEFI program, built only for x86_64-unknown-uefi. It writes the
# boot-state record only when built with KERNEL_NVME=qemu (D16). run_kernel.run(selector=True) builds it with the run's
# KERNEL_NVME, makes it EFI/BOOT/BOOTX64.EFI of the run's ESP with bootindex=0 and keeps the run's kernel as kernel.efi
# beside the ESP. test_ad19_select.py (WHPX, about 6 minutes, disks under target/select/) installs a 512 MiB disk,
# boots slot A through the selector in test mode, boots a disk with both record copies zeroed (the selector writes
# copy 0), checks that a disk with another layout and a selector built without KERNEL_NVME write nothing, and
# measures the verification of a full slot.
KERNEL_NVME=qemu cargo build -p select --target x86_64-unknown-uefi
KERNEL_NVME=qemu cargo clippy -p select --target x86_64-unknown-uefi
py -I tools/scripts/test_ad19_select.py
# AD19 update signing (U5): init makes the user's P-256 key pair in ~/.templeos-update (or --dir; inside the repository
# only under target/, never replaced); sign writes OUT.MAN and OUT.SIG for a kernel and a RAM disk image; key prints
# the public key's 130 hex digits. test_ad19_stage.py (WHPX with -cpu host, about 5 minutes, disk under
# target/ad19stage/) installs, copies a signed candidate to drive C and runs the supervisor fixture through the
# selector: staging and activation with calls 37 and 38 on A, the trial's confirmation on B, then B kept.
# KERNEL_UPDATE_FAULT=halt|slot|state|state-flushed|confirm|confirm-flushed (debug kernels) halts at that AD19 write;
# any other value fails a debug build, and release builds ignore the variable.
py -I tools/scripts/update_sign.py init [--dir DIR]
py -I tools/scripts/update_sign.py sign <kernel> <image> <version> <out> [--dir DIR] [--source REV]
py -I tools/scripts/test_ad19_stage.py
# AD19 good, bad and cut updates (U6): test_ad19_update.py (WHPX with -cpu host and QEMU's user network, about
# 8 minutes, disks under target/ad19update/) serves a signed candidate over TCP from update_server.py and runs the
# good update, bad manifests, wrong signature, a candidate that halts, the slot, state and confirmation cuts, a flipped
# byte, a torn record copy and an activation of a damaged slot; Keep.TXT on drive C keeps its SHA-256 throughout.
# update_server.py alone runs its self-check.
py -I tools/scripts/test_ad19_update.py
# AD19 recovery menu (U7): test_ad19_menu.py (WHPX with -cpu host, about 5 minutes, disks under target/ad19menu/)
# types keys after `select: any key opens the menu` with QEMU's sendkey: the menu's list, `b` boots the confirmed
# previous slot and makes it active. AD31 boots installed NVMe alone with the AD11 windows fixture (needs the
# x86_64-unknown-none target). Press `c` for Adam or `e` for Eve once. Both leave the opposite PROFILE.TXT and
# pending trial intact, then the next boot tries B with the saved profile.
# Both slot headers zeroed give "no slot can be booted" and no boot, both record copies zeroed boot A with a
# fresh record, and a slot B that is not an EFI image fails to load, gives back its pages and lets `a` boot.
# Screens under target/ad19menu/ include menu.ppm, none.ppm and the confirmations Adam.ppm and Eve.ppm.
py -I tools/scripts/test_ad19_menu.py
py -I tools/scripts/update_server.py
```

## Durability, AHCI, USB, audio and the network device

```sh
# AD8 durability on a QEMU NVMe image under target/durable only (KERNEL_NVME=qemu, WHPX):
# install, write C:/Dur.TXT, cut three commits with KERNEL_JOURNAL_FAULT=data|commit|home (debug builds stop QEMU there),
# check the journal header on the host and what the next boot replays and reads, then check_install.py reads the image;
# a copy of the disk on ich9-ahci (KERNEL_AHCI=qemu) gets one commit cut and must replay it (ten boots, about 4 minutes).
py -I tools/scripts/test_durable.py
# AHCI on QEMU's ich9-ahci with an ide-hd image under target/ahci only, WHPX: read, write+flush, a 300 KiB multi-chunk
# file, persistence in a second QEMU process (normal); default-build refusal, corrupt GPT, blank disk, non-QEMU disk model (refusal); five
# injected faults and a failed flush via KERNEL_AHCI_FAULT=timeout|frozen|status|short|offline|flush, debug builds (faults); compat runs the
# kernel, reference and differential gates under WHPX. No argument runs normal, refusal and faults (about 6 minutes).
py -I tools/scripts/test_ahci.py [normal|refusal|faults|compat]
# QEMU-only USB enumeration, hotplug, descriptor/timeout/STALL faults and refusal; WHPX, one VM at a time.
# Requires the owner's VM and cargo leases. hid boots without an i8042 and drives the desktop, key repeat,
# <CTRL-ALT-C>, and keyboard and mouse reconnects through QMP input events to the USB devices; hid-fault
# (KERNEL_USB_FAULT=hid-error) fails the first keyboard report and types on the re-enumerated keyboard.
py -I tools/scripts/test_usb.py [normal|isolation|capacity|faults|refusal|hid|hid-fault]
# The same controller behind its own IOMMU domain (#761, docs/P7-USB-Runtime.md): intel-iommu under WHPX and TCG,
# amd-iommu, a transfer to a page never mapped or unmapped again (dma, stale, amddma, amdstale, loop; open without a domain), no IOMMU, and the hid
# scenario confined (adam). The USB input process crashes, hangs, answers nonsense, crashes four times, presses
# a key for a removed keyboard or tries foreign system calls (crash, hang, bad, crashloop, stick, reach). All by default, under a minute each; --host checks the oracle only.
py -I tools/scripts/test_usb_iommu.py [--host] [vtd] [tcg] [amd] [dma] [stale] [amddma] [amdstale] [loop] [open] [noiommu] [crash] [hang] [bad] [crashloop] [stick] [reach] [nec] [necdma] [refuse] [two] [foreign] [mute] [adam]
# Existing kernel, reference and differential gates, all under WHPX; optional TOS_REF_BASE is read-only.
py -I tools/scripts/test_usb.py compat
# QEMU-only HD Audio tone: one WHPX boot per case with a WAV audiodev under target/hda/, checked by hda_wav.py;
# square, sine, silence, early stop, absent codec, default build, and injected timeout, frozen clock and stop faults.
py -I tools/scripts/test_hda.py [case ...]
# Debug q35 VT-d and HD Audio, disposable compatibility boots. See AD22-IOMMU-Probe.md.
# Cases are whpx, tcg, absent, unsupported, nodevice, ich9, competing, extra, abort and default.
py -I tools/scripts/test_iommu_probe.py --host
# Synthetic ACPI memory descriptors, run from the root after creating target/.
rustc --edition=2024 --test kernel/src/acpi_span.rs -o target/acpi_span.exe
target/acpi_span.exe
py -I tools/scripts/test_iommu_probe.py [case ...]
# AD22 (#642): HD Audio in a protected driver process behind VT-d, modern profile of a debug
# KERNEL_HDA=qemu KERNEL_IOMMU=qemu build. Cases whpx (default), noiommu (default), tcg and quarantine
# (KERNEL_GRANT_FAULT=stop on releases that hold pages), under a minute each; --host checks the oracle only. WAVs are under target/ad22/.
py -I tools/scripts/test_ad22_driver.py [--host] [whpx] [noiommu] [tcg] [quarantine]
# Eve's start-up sound in the same build: the recording QEMU makes equals docs/art/Ascension.wav, and Eve runs
# without a codec or a controller. WAVs are under target/sound/.
py -I tools/scripts/test_startup_sound.py
# AD22.1 (#759): the same scenario with QEMU's edu device in a second VT-d domain (KERNEL_IOMMU_EDU=qemu).
# Cases whpx, cm (caching-mode=on), regs (KERNEL_IOMMU_QI=off) and wait (KERNEL_GRANT_FAULT=wait, an
# invalidation wait that times out) are the default; tcg too. The default also runs amd, amdwait and amdnone
# (#855): a KERNEL_IOMMU_UNIT=amd kernel behind QEMU's amd-iommu, the same with a lost wait, and without a unit;
# amdtcg is the TCG run. About a minute each; --host checks the oracle only.
py -I tools/scripts/test_ad22_domains.py [--host] [whpx] [cm] [regs] [tcg] [wait] [amd] [amdtcg] [amdwait] [amdnone]
# AD23 driver workbench (#643, docs/AD23-Workbench.md): host tests with cargo test -p klib workbench
# (AD23_REGEN=1 rewrites the generated candidate and good.evidence). One boot on the AD22 fixture runs
# pci_list, a stale match, the generated candidate, the incomplete hypothesis and its correction, a passed
# deadline and a cancellation behind the grant. Cases whpx (default) and tcg; --host checks the oracle only.
py -I tools/scripts/test_ad23_workbench.py [--host] [whpx] [tcg]
# AD24 first new driver (#644, docs/AD24-First-Driver.md): host tests with cargo test -p klib rtl8139
# and, for the guest agent's unchanged driver, cargo test -p klib --test ad24_eve
# (AD24_REGEN=1 rewrites tools/fixtures/ad24/probe.evidence). Boots a debug KERNEL_NIC=qemu KERNEL_IOMMU=qemu
# kernel on q35 with intel-iommu and an rtl8139 at 00:07.0 on a restricted user network, captured to
# target/ad24/CASE.pcap. Cases whpx and control (a build without KERNEL_NIC: the arp case must fail) by
# default, tcg and noiommu too; about a minute each; --host checks the oracle only.
py -I tools/scripts/test_ad24_nic.py [--host] [whpx] [control] [tcg] [noiommu]
# AD24 offline controls (#644). --host uses synthetic observations. --probe tests restricted
# guestfwd cmd on WHPX (blocked on Windows QEMU 11.1). Default runs the AD15 local scripted
# build with restrict=off and a loopback mock only. No provider or candidate execution.
py -I tools/scripts/gate_overlap.py --sdk
# --restricted-tls uses two guest connections to a loopback TLS mock and two refused
# destinations on a restricted user network. No bridge or provider is contacted.
py -I tools/scripts/test_ad24_guest.py [--host | --probe | --restricted-tls]
# AD24 isolated trials (#644). --host checks admission, boot and installer completion,
# slot provenance and the holder's grant refusal without launching a VM.
# Default also boots the missing-holder, no-IOMMU and stock-reference controls on WHPX.
py -I tools/scripts/test_ad24_trial.py [--host]
# From a separate clean, detached cf622548 checkout, use the CURRENT harness by absolute
# path. It verifies that checkout's SDK, probes the unsupported NIC, then stages the
# unconnected authoring disk. Set TOS_TREE to the read-only extracted tree as usual.
py -I <absolute-path-to-current-test_ad24_trial.py> --baseline
# Same detached checkout. STAGE_DIR holds stage.json and disk.img from an approved
# baseline run. Supply the independently retained SHA-256 of that stage.json.
# Builds a unique sample locally on a fresh disk copy without a NIC or sample launch.
py -I <absolute-path-to-current-test_ad24_trial.py> --session STAGE_DIR APPROVED_SHA256
# Same detached checkout and approved inputs. Exercise the AD15 Messages client,
# guest patch and AD17 build through the restricted synthetic TLS listener. The host
# sender uses a dummy key, temporary approval and in-memory socket only. The isolated
# worker checks the CPython send audit event without logging its arguments.
# Add the full harness commit ID to exercise the operator provenance checks offline.
py -I <absolute-path-to-current-test_ad24_trial.py> --provider-mock STAGE_DIR APPROVED_SHA256 [REVIEWED_HEAD]
# From that detached baseline, check wrong project, no SDK and ordinary resume
# on a separate copy. Check restricted history rejection and resume on another
# copy, then boot the production Author locked with no NIC.
# Verify the installed Local project and tools, then build a disposable sample.
# The output directory holds plan-preflight.json, main.rs, App.TXT, Build.REC and App.ELF.
py -I <absolute-path-to-current-test_ad24_trial.py> --plan-preflight STAGE_DIR APPROVED_SHA256
# From a clean committed harness root, replay the approved offline panel launch.
# Keep both directories in the pinned baseline's target/ad24trial, alongside
# the original target/sdk and target/runs. The command copies the SDK,
# captures panel.ppm and closes the read-only status window automatically.
# Supply the full reviewed commit ID. Compilation uses its exported Git tree.
py -I tools/scripts/test_ad24_trial.py --plan-panel STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD
py -I tools/scripts/test_ad24_trial.py --plan-rehearse STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD
# --plan-rehearse probes synthetic routes, then drives an SDL window automatically.
# Leave the window untouched. The monitor checks the locked screen before arming.
# Live sign-in only. Wait for independent review and final checks on the exact
# commit, confirmation of prior disconnection and fresh operator consent.
# Use the reviewed full commit ID and the same pinned directories as rehearsal.
# The monitor opens the account screen automatically. Do not press Ctrl+K.
# Pair only with QEMU (AD24 Eve-0). Use the link when Browser ready appears.
py -I tools/scripts/test_ad24_trial.py --plan-operator STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-sign-in-only
# Separate one-response build. Rehearsal uses the local synthetic account and provider only.
py -I tools/scripts/test_ad24_trial.py --plan-build-rehearse STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD
# Live only after independent review, final checks on this head and fresh operator approval.
# One fixed prompt can use plan allowance or credits. No retry, installation or execution.
py -I tools/scripts/test_ad24_trial.py --plan-build STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-one-local-build
# Multi-turn work session with no turn or time limit. Rehearsal uses the synthetic provider only.
py -I tools/scripts/test_ad24_trial.py --plan-session-rehearse STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD
# Live only after independent review, final checks on this head and fresh operator approval.
# Every exchange can use plan allowance or credits until Eve finishes, a limit stops it or you press
# Ctrl+K in Eve. Nothing is installed or run. Work records are copied to records/ in the run directory.
py -I tools/scripts/test_ad24_trial.py --plan-session STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-work-session
# Boot the ELF of one live --plan-build or --plan-session run behind VT-d, after its no-holder control.
# Requires independent review of its receipt in BUILD_DIR, the retained SHA-256 and separate operator
# authorization. Contacts no provider. --host checks this path with synthetic receipts and boots.
py -I tools/scripts/test_ad24_trial.py --candidate STAGE_DIR BUILD_DIR RECEIPT_SHA256 REVIEWED_HEAD --authorize-candidate-trial
# Offline only, from the same detached baseline with an approved stage. Exercise the
# Agent Panel ChatGPT adapter, synthetic sign-in, native patch, local build
# and six refused calls under Author :ad24-build-only Local.
# The synthetic receipt cannot authorize a trial. No account or browser is needed.
py -I <absolute-path-to-current-test_ad24_trial.py> --plan-mock STAGE_DIR APPROVED_SHA256
# Operator only after independent review and explicit authorization. Same detached
# checkout. NEW_REVIEW_DIR must be absent under a private host directory. Follow
# AD24-First-Driver.md for proposal review, approval and terminal failure handling.
# Keep a separate clean harness checkout fixed at the reviewed commit through receipt capture.
py -I <absolute-path-to-current-test_ad24_trial.py> --provider-once STAGE_DIR APPROVED_SHA256 NEW_REVIEW_DIR REVIEWED_HEAD
# AD22.2a (#760): NVMe (00:04.0) and AHCI (00:05.0) each in its own VT-d domain, debug KERNEL_IOMMU=qemu
# builds on q35 with intel-iommu. Cases nvme, ahci (confined fixture runs and a forged read that must fault),
# tcg (the nvme forge under TCG), teardown (timeout faults: offline before release) and noiommu
# (unconfined compatibility, refused modern); all by default. AD22.2b (#767): driver (the modern profile's
# NVMe driver process serves drive C; crash, hang and forge fixtures, each a few minutes) and drivertcg
# (crash under TCG) and durable (an installed disk; the driver crashes during a file write's journal
# commit and the next boot recovers it).
py -I tools/scripts/test_storage_iommu.py [nvme] [ahci] [tcg] [teardown] [noiommu] [driver] [drivertcg] [durable]
# The durability and AD8 install scenarios with every boot confined the same way; their modern boots run
# the NVMe driver process (#767).
TOS_STORAGE_IOMMU=1 py -I tools/scripts/test_durable.py
TOS_STORAGE_IOMMU=1 py -I tools/scripts/test_ad8_install.py
# QEMU-only virtio-net transport (AD13): one WHPX boot per case on a restricted user-mode network; DHCP,
# ICMP echo to 10.0.2.2, a transport reset and the echo again (ping), injected bad RX head and oversized
# length (badhead, oversize), refused transitional and absent devices, default build, and modern: the modern
# profile with tools/fixtures/ad13/spin.rs, whose progress must continue across the reset. About 3.5 minutes.
py -I tools/scripts/test_ad13_net.py [case ...]
# AD20 X3 (I119). Seed an installed Net app in debug, then boot the release session without Run.TXT.
# Check DHCP and a TCP round trip to the host on WHPX. Allow about 3 minutes including the 90 s desktop run.
py -I tools/scripts/test_net_release.py
```

## Agent commands

Claude Code exposes [project skills](../CLAUDE.md#skills-to-use) as slash commands. In Codex and T3 use the [paired skills](../AGENTS.md) with the same arguments or ask for the workflow in plain language. In the [skill table](../AGENTS.md#skills-to-use), ↳ links the short Codex alias. For example, `$implement` follows `$templeos-implement` with exactly the same arguments and publication limits. Replace example IDs and counts with your own.

| Claude Code | Codex | Result |
|---|---|---|
| `/progress --phase 13 --remaining` | `$templeos-progress --phase 13 --remaining` | Report verified TempleOS progress, active milestones and remaining work. |
| `/fleet --reviewers --audit` | `$templeos-fleet --reviewers --audit` | Inspect live TempleOS workers, reviewers, capacity and coordinator drift. |
| `/blockers #123` | `$templeos-blockers #123` | Diagnose stalled TempleOS issues, gates or recurring review cycles. |
| `/next --top 5` | `$templeos-next --top 5` | Rank actionable TempleOS work using dependencies and milestone priorities. |
| `/investigate SDK layout --md` | `$templeos-investigate SDK layout --md` | Compare options and save an indexed report under docs. |
| `/plan-work #123 --md` | `$templeos-plan-work #123 --md` | Write an evidence-based implementation plan with decisions for the user, ordered steps and gates, and save it under docs. |
| `/implement recommendations --ship` | `$templeos-implement recommendations --ship` | Implement agreed work, validate and deliver through merge and cleanup. |
| `/ship --pr` | `$templeos-ship --pr` | Open or update a PR and stop before merge. |
| `/review-change #123` | `$templeos-review-change #123` | Review a TempleOS diff, branch, commit or PR for concrete regressions. |
| `/issues #123` | `$templeos-issues #123` | Show the proposed edge cases, acceptance, dependencies, overlap and review checkpoints without publishing. |
| `/roadmap-audit 13 --issues` | `$templeos-roadmap-audit 13 --issues` | Compare phase 13 with evidence and draft issues without publishing. |
| `/agent-doctor --context` | `$templeos-agent-doctor --context` | Diagnose TempleOS agent setup, command discovery and context overhead. |
| `/cleanup --worktrees` | `$templeos-cleanup --worktrees` | Preview eligible worktrees without deleting anything. |
| `/screenshots --latest 10` | `$templeos-screenshots --latest 10` | Show recent archived TempleOS screenshots with dates and source notes. |

### Scope and defaults

- Progress defaults to the whole project. Fleet includes owners and reviewers. Ask for --audit to check policy drift. Blockers defaults to the milestone. Next returns up to three recommendations. Screenshots shows the latest three archived images unless filtered by area or count.
- Investigation and plan-work report in chat unless --md is requested. Plan-work changes no code and publishes nothing. Review defaults to the local branch. Roadmap audit accepts a phase and optional --issues for drafts. These workflows never dispatch workers or publish reviews.
- Implement accepts an issue, plan or agreed recommendations and stops at a local commit unless --ship is explicit. Agent doctor diagnoses by default. Use --fix for repository repairs and --fix --ship for repairs with full delivery.
- [Ship](../.agents/skills/templeos-ship/SKILL.md) accepts one mode. Use --commit for a local commit, --pr through publication, --merge for an existing PR or --full for delivery through cleanup. Completion checks alone never authorize publication.
- [Issues](../.agents/skills/templeos-issues/SKILL.md) accepts an issue number, a plan ID or a description and is a dry run by default. With --apply and authorization it creates or updates the issue, replacing only its own marked block. `py -I .claude/skills/issues/block.py --test` checks the merge tool.
- Cleanup only handles finished worktrees. Explicit --worktrees --apply invokes the policy helper after ownership checks. Preview first to see exclusions. Unknown or conflicting options never authorize changes.

## Codex setup and verification

### Path-specific rules

Run `py -I tools/scripts/check_docs.py --guides Cargo.toml kernel/src/api/jobs.rs` from the root with intended file paths, including new files. Use Git spelling. Both slash styles work. Read canonical guides in parent order, any host instructions and matching rules. Skip rereading import-only adapters. Reasons identify a triggering target or rule. Direct guide links in rules are included. Follow semantic routes in the guides yourself. On an incomplete lookup check the [root routes](../AGENTS.md#read-before-working) and resolve missing instructions before proceeding.

Use direct paths without symlink aliases or parent traversal. For an unknown symbol, locate it first, then resolve its selected paths before reviewing code. Include new targets as scope grows. Ignore incidental hits. A graph response need not trigger native folder discovery. Prefer the exact symbol when known and check that the definition arrived before reading missing ranges. The lookup also works without an index. Never install CodeGraph's prompt hook, which `codegraph init` may offer. It adds matched source to every message, about 325,000 tokens in one coordinator session, and the user removed it on 2026-12-10. `py -I tools/scripts/check_docs.py --rules PATH...` remains available for path rules alone. Empty output there says nothing about directory guides.

In [.claude/rules](../.claude/rules/) use a YAML header between two `---` lines, with `paths:` followed by one double-quoted path per line indented as in the [ABI example](../.claude/rules/holyc-abi.md). Use literal paths or a single recursive `**/` before the filename. A final `*.ext` matches one file extension. Keep directory names to letters, digits, underscores and hyphens. Each pattern must match a tracked file. Keep shared requirements in the guides.

Run `py -I tools/scripts/check_docs.py --audit-rules` for committed coverage and overlap. Coverage above 5% prompts review. The guide size scan flags rules above 1,024 bytes. Neither threshold blocks a merge.

At coordinator rollover, run `py -I .claude/skills/guide-maintenance/sizes.py` from the root to review committed guide sizes. Add `--worktree` to measure tracked edits and staged additions. Follow [guide maintenance](../.agents/skills/templeos-guide-maintenance/SKILL.md) for findings.

### Local setup

Run `py -I tools/scripts/doctor.py` first. It checks Python, Cargo, both Rust targets, QEMU and its firmware, the original tree and the Git hooks, prints the fix for each miss and changes nothing. It exits 1 while a needed item is missing. `--test` is its self-test.

See [agent setup](AI-Setup.md) for staged checks, review criteria, `/agent-doctor --eval`, `--retro` and the measurement commands. In PowerShell use `$env:NAME = 'value'` and the installed Cargo under `$HOME/.cargo/bin` if PATH is overridden. T3 executes the documented procedure directly. Use available search, review and simplification equivalents for Claude-only commands. Review unsafe boundaries, untrusted disk and firmware inputs and JIT memory where applicable. Report unavailable checks.

Run these in the working checkout. The Windows setup preserves an existing
local config. The hook tests use a temporary repository and perform no merge.

```sh
py -I .codex/setup_local.py
py -I .claude/hooks/test_guard.py
py -I .codex/hooks/test_guard.py
codex debug prompt-input
```

In the local prompt, look for the [project skills](../AGENTS.md) and the root
instructions. Repeat from a crate or the probe directory to check its local
instructions. Keep the prompt private. The Windows hooks look for their script from the current folder upward, so a worktree uses its own copy and a nested clone such as `tools/ree` uses the one above it. They check the proposed commit with the checker from
`origin/main`. If the revision or checker cannot be read, the hook can pass
without checking. Verify the revision directly before merging in that case.

## Verification lanes

Under the dispatch lock, import `verification` from the trusted main checkout's `tools/scripts` in the coordinator's ledger update. After assigning the primary lane for final validation, call `second = verification.spare(ledger, primary, request)` with the primary lane name and its fresh request ID. Save once with `ledger_io.save_ledger`. A returned name reserves that lane for the same owner. `None` means use one lane. A stale grant raises an error. Reconcile the ledger before retrying. Before freeing the primary, call the same function with `release=True` in that update. Never infer a grant from idle processes.

An owner frees its own primary and attached secondary lanes at the focused checkpoint, at PR-ready and when blocked, after its VMs stop. `release` trusts its caller: only the owner, or the coordinator acting for it, passes the owner's thread ID. It refuses while a tool process (listed below) is attributed to the owner, and when the process list cannot be read. `release` ignores every unattributed process, the owner's own included: a VM started with relative paths from a shell that names no worktree does not stop it. The owner therefore stops its VMs before releasing. `reap` still keeps lanes for such processes. A coordinator that already holds the dispatch lock calls `verification.release(ledger, owner_thread, reason, processes=verification.host_processes)` and `verification.reap(ledger, verification.t3_threads(database), verification.host_processes)` on its locked snapshot instead. The released lane keeps the old grant, with its own `previousOwner` chain, as `previousOwner` and records a `reason`.

```sh
# Each command probes T3 and the processes first, then takes the dispatch lock itself. It writes the ledger
# by atomic replace only when it frees a lane, and prints JSON.
# BUSY: the lock is held and nothing was written; retry on the next tick.
py -I tools/scripts/verification.py release OWNER_THREAD [--reason TEXT] [--ledger PATH]
# Free the lanes of every owner whose T3 thread stopped. Prints the freed lanes and why the others were kept.
py -I tools/scripts/verification.py reap [--ledger PATH] [--database PATH]
```

`reap` frees all lanes of an owner only when every condition holds:

- Every lane of the owner was granted at least 30 minutes ago (`GRACE`). A fresh grant to a stopped owner comes before its resumed run, so it is kept. A missing, unreadable or timezone-less `grantedAtUtc` keeps the lanes. A lane whose grant or owner's T3 state changed between the probe and the lock is kept.
- The owner's T3 thread has no running run or turn, and its last run ended `completed` or `failed`. A usage limit ends a run either way. T3's state database is read read-only. A missing thread, an unknown status or an unreadable schema counts as unknown and keeps the lanes. Cancelled and interrupted runs keep them too.
- T3 lists no awaited background task for the thread. An owner that ended its turn to wait for a gate, or for a host without VMs, keeps its lanes wherever the task runs, and `kept` names the task. The owner must mark such a task with `t3_background_wait`. An unmarked task, such as a dev server, does not keep them.
- No tool process is attributed to the owner, and no tool process is unattributed. A process is attributed to a worktree or run directory when its own command line or that of any ancestor names it. Command lines are fixed at start, so a shell started for one worktree that later changes to another still attributes its children to the first. Windows reuses process IDs, so the ancestor chain stops at a parent created after its child or at an unknown time. Tools are QEMU, `cargo`, `cargo-clippy`, `clippy-driver`, `rustc`, `link`, `lld`, `lld-link`, `rust-lld`, and Python running `test_*`, `run_kernel` or `tos_ref`. `sh`, `bash`, `cmd`, `powershell` and `pwsh` count when their own command line names the owner's paths. The calling process and its ancestors never count, so an owner may run `release` from a shell in its worktree. Windows shows no process working directory. A tool process whose chain names no worktree at all, for example one started with only relative paths from a shell that has exited, may belong to anyone. It therefore keeps every owner's lanes from `reap`, but it does not block `release`. If the process list cannot be read, nothing is freed.
- No exclusive TCG hold is open in `exclusiveVmQueue` or `tcgHoldHistory`, and the lane is not itself an exclusive hold.

A secondary paired with a granted lane of another thread, in either direction, is a stale grant and keeps both lanes. An owner that resumes after a reap requests a new grant.

Every boot of `run_kernel.py` takes one of `TOS_VM_SLOTS` VM slots (default 8, the host's cores; 0 turns the limit off). The slots are lock files in `vm-slots/` of the main checkout's `.git`, shared by every worktree, and a boot waits for a free one before its timeout starts; `run.json` records the slot and the wait under `vm_slot`. Reference-machine boots (`tos_ref.py`) and the QEMU that `test_eve_preview.py` and `test_ad17_local.py` start themselves take no slot. For a final run on every free lane (policy item 2) give `gate_run.py --detach` one worktree per lane and set `TOS_KERNEL_JOBS=2` when there are at least two; the slots bound the total.

Pass `TOS_KERNEL_JOBS=2` and `TOS_SUITE_JOBS=2` for a double grant, otherwise set both to 1. Keep `CARGO_BUILD_JOBS=4`. Run the selected commands separately. The full kernel gate serializes six fault builds, then schedules machine, jobs and debugger boots with isolated arguments and run directories. Cargo and shared artifact preparation stay serialized. In `test_kernel.py`, a `KERNEL_NVME=qemu` run stays single lane. Smoke and typing diagnostics stay serial. After failure let admitted boots finish and inspect the failed case's own record.

`test_ad12_editor.py`, `test_ad12_terminal.py` and `test_gui31_files.py` run their boots through `verification.boots` with `TOS_KERNEL_JOBS` workers. `test_ad20_release.py` uses the same variable for its branch stages, as processes (see its command above). A case is a run of boots that share one disk image, in order, on its own copy. A case that starts from a disk another case wrote waits for that case. With 1 the boots run in today's order and print live. With 2 each case's output, stdout and stderr merged, is printed whole in case order, followed by a line with its time. After a failure no further case starts and the running ones finish. Every failed case is then reported with its failing boot's run directory, and the first one fails the test. On Ctrl-C the running boots stop their QEMU and record the stop. A case waiting for an installation lock still runs that installation. Each boot passes its disk in `qemu_args` and its fault build in `build_env`, never through `os.environ`. The exception is `ad7.install` in `test_ad12_terminal.py`: it sets `os.environ` for its own two boots while holding a lock, and the other size's boots do not read those variables. `run_kernel.py` builds the kernel and the NVMe selector, and copies them, under one lock. `test_ad12_shell.py`, `test_ad20_release.py` and `test_eve_preview.py` stay sequential: each boot reads the disk the previous one wrote (see [GT4](Gate-Speed-Plan.md#gt4-convert-the-other-slow-tests)).

Each full run prints a fresh `target/verification/kernel-*.jsonl` path. Each completed case records its name, UTC start, seconds waiting from matrix submission (including prerequisites), elapsed seconds including preparation, result and run directory when available. Missing rows after interruption are unverified. Overlapping durations do not add up to wall time. Run `py -I tools/scripts/test_verification.py` for host coverage.

## Focused checks

Before requesting review, exercise a successful control and the most relevant rejection on the same build. For mutations, verify the old state survives interruption and stale input. For directory operations, check malformed ancestors and mismatched parent and child metadata. For UI assertions, replay a wrong page, stale value or truncated capture and require rejection. Include the actual observed results and any untested cases in the focused evidence. Reuse valid captures and host fixtures.

1. During edits, pass a repository-relative path to `--focus` or omit paths for the branch. The command prints suggestions. Pick the smallest check that exercises the change. For host code, narrow the suggested crate test by test name and check that it ran at least one test.
2. Exercise the feature when it works. Use the relevant scenario from this guide. A WHPX smoke boot checks desktop startup, terminal input and the timer bounds. It omits the other machines, fault injections, jobs and debugger.
3. In coordinated work, commit a stable snapshot and report the focused checkpoint of [Fast path item 21](Coordination-Policy.md). The independent review runs before any long gate.
4. Before a PR, check merge order and use `--gates`. A changed test script also selects `gate_overlap.py --test`, because its imports and fixture paths feed the selection. For a changed `desktop`, `klib` or `kernel` file it also selects the scenario tests that exercise the module (GT6): tests named after a plan ID in the `//!` header of the file or its module root, tests that name the module, and the tests of apps that include it by `#[path]`, with their importers. `--focus` is unchanged and stays host-only. Run each selected command on stable inputs once. Keep feature evidence for an identical command on the same inputs. During long runs follow [review ownership](../.agents/skills/templeos-review-change/SKILL.md#independent-review). After a rebase use `--gated` as described below.

```sh
py -I tools/scripts/gate_overlap.py --focus [path ...]
py -I tools/scripts/gate_overlap.py --focus tools/fixtures/ad6/sched.rs
py -I tools/scripts/test_kernel.py --smoke
# D37 ratchet (docs/Architecture.md): crate graph, kernel layers, hardware access and per-file clippy counts
# against tools/arch/baseline.json. --no-lints skips clippy; --update shrinks the baseline and refuses growth.
py -I tools/scripts/arch_check.py [--no-lints | --update | --test]
# GT7 (docs/Gate-Speed-Plan.md). --prepare makes or copies what the selected gates need but the checkout does not
# build: the SDK image, vm/ref-base.img and the AD26 downloads (copied by pinned hash from another worktree;
# otherwise it names the --fetch command, which needs the network), and the release medium for
# test_eve_preview.py. gate_run.py runs the --gates commands (or a trusted FILE of py -I tools/scripts/*.py and
# cargo lines) on the lanes an owner holds: one worktree per lane at this head, each prepared once. The quick
# checks run first, alone, and a failure there ends the run: every cargo line, arch_check.py, check_docs.py and
# the canary boot test_kernel_diff.py. The rest runs longest first from a shared queue (times in
# target/gate_run/times.json of the main checkout), stdin closed, a --timeout per command (default 7200 s).
# --detach starts the run as its own process and returns, so an agent's two-hour command limit cannot end it;
# --status prints progress from results.jsonl (exit 3 running, 4 runner gone without a summary, else the run's status); --stop ends a detached
# run with its process tree; --resume skips the commands that already passed at this head in an earlier run. A failed gate with a row in
# docs/Gate-Flakes.md is rerun once alone in its own lane; exit 0 all passed, 2 passed only on such a rerun (the
# reviewer matches the log to the row), 1 otherwise. --evidence prints a finished run as the table for the pull request:
# the head, each result, and every command --gates selects now that the run lacks. Create a lane worktree: git worktree add --detach ../TempleOS-laneN HEAD
py -I tools/scripts/gate_overlap.py --prepare [FILE]
py -I tools/scripts/gate_run.py [--detach] [--resume] [--timeout S] [--commands FILE] ../TempleOS-lane1 ../TempleOS-lane2 [...]
py -I tools/scripts/gate_run.py --status [DIR]
py -I tools/scripts/gate_run.py --evidence [DIR]
py -I tools/scripts/gate_run.py --stop [DIR]
# AD17 preflight, no VM, a few seconds. --focus and --gates print it first when a listed test boots the volume.
# It rebuilds a missing or stale volume from the compiler cached for the pins in target/sdk-cache/ of the main
# checkout (the first use of a generation runs stage.sh in WSL, about 10 s). --manifest also rewrites
# tools/sdk/Manifest.TXT after a change to tools/sdk/. Changed compiler pins still need a compiler rebuild by hand.
py -I tools/scripts/gate_overlap.py --sdk [--manifest] [image]
# Shared inputs before dispatch or a scope change. Each group after -- is another owner's reservation or edits.
py -I tools/scripts/gate_overlap.py --plan [path ...] [-- path ...]...
# One machine set-up of the kernel gate, unchanged, up to count times. A diagnostic, never the gate.
py -I tools/scripts/test_kernel.py --typing smp4|ram5g|q35|ram256|cpu-max|whpx [count]
```

The preflight compares `tools/sdk/Manifest.TXT` with this checkout's `tools/sdk/tos.rs`, the three files of `tools/sdk/doc/`, the patches in `tools/prototypes/ad17/patches/rust/` and `tools/prototypes/ad17/bootstrap.toml`. It then rereads every file of the volume against that manifest with `mksdk.py check`. The volume defaults to `target/sdk/sdk.img` of the checkout that holds the script. If the worktree lacks a volume, copy a matching image under its own `target/` directory. Use the same local path for the preflight and the test. It exits 1 when a source, a pin or the image belongs to another generation. Restage and rebuild as in [AD17-SDK.md](AD17-SDK.md#commands) before any boot. It also prints a `stale` line for each disk image in `target/ad17wasi/`, `target/ad20/` and `target/ad20release/` that is older than the volume. The comparison uses modification times alone, so a volume copied with its old time preserved does not mark a cache from the previous generation. Run those tests from the start, without `--from`, a stage argument or `--reuse`. Run the preflight before the first boot and again after any of these inputs change.

`--plan` prints JSON. `inputs` lists the gated paths of the first group and the generated artifact they feed: `tools/sdk/Manifest.TXT` for `tools/sdk/` and the compiler pins, and both generated bindings for `hcbindgen/` and `kernel/exports.txt`. A path that ends in `/`, or names an existing directory, reserves that directory. Paths are resolved against the checkout first, so `./`, `..` and a different case on Windows still match, and a path outside the checkout is refused. Without a path the first group is this branch's edits, which shows whether an owner stayed inside its reservation. `conflicts` names each later group that shares an input, counted from 1, and the exit status is 1. Ungated paths never conflict. Two owners with a shared input run in sequence unless the coordinator records independent sections and an integration order.

`--typing` isolates an intermittent failure of a typed step. It stops at the first failing boot and leaves that run's directory under `target/runs/`. It refuses `TOS_SMP`, because that changes every set-up. The [kernel-gates](../.agents/skills/templeos-kernel-gates/SKILL.md) skill gives the order of the comparison with `main`.

The final selector reads the literal AD6 and AD12 image lists for individual fixture entry points. Unknown or shared inputs keep directory coverage. A change confined to the AD11 window or AD12 shell driver's main body or module description runs the driver alone when its known importers use only helpers. Shared code edits and unfamiliar importers keep transitive coverage. Changes to the selector run its self-test.

The full kernel gate builds each fault independently. For the nine ordinary boots it keeps one EFI binary and symbol map in memory. The command, recorded source, toolchain and environment except QEMU arguments must match. Untracked files disable reuse. Each boot still has its own ESP, firmware variables, hashes, log and input. A reused build names its source run in `build.reused_from`. Keep Cargo's incremental outputs local to the worktree so other tasks cannot overwrite a different kernel configuration.

## Gate selection, the documentation check, generated files and the RAM disk image

```sh
# Before a long gate: open pull requests that share files with this branch, and the merge order to fix first (needs gh).
# After a late rebase: whether the gate run finished at <sha> still stands. --gates lists the gates the
# branch's changed files need. --test is its self-check. --sdk and --plan are under "Focused checks".
py -I tools/scripts/gate_overlap.py [--gated <sha>|--gates|--test]
# The documentation check (a second, no VM): every docs/*.md and directory of docs/ is linked from docs/README.md,
# shared skills and Codex entries are paired and linked from their guides, local rules are linked,
# and relative links throughout docs/ and the guides resolve. Each checked repository path in a guide
# exists. The working-tree run also names documents and skills that are not tracked. --rev checks a
# commit from git; the merge hook (.claude/hooks/guard.py) runs that on the head of a pull request.
# Also checks duplicate decision and task IDs and the AD range in the documentation index.
py -I tools/scripts/check_docs.py [--rev <rev>|--test]
# Read-only Eve preview report. Run from a current checkout with gh authenticated.
# Without a local ledger the report marks the milestone unavailable. Live approval is checked separately.
py -I tools/scripts/preview_status.py [--ledger PATH]
# The fleet model set (Fast path item 19). set writes the ledger under the dispatch lock; --now rolls threads
# over at their next safe boundary instead of their next natural rollover. resolve prints the provider, model
# and options for delegate_task and t3_thread_configure. Roles are coordinator, implementer and reviewer.
# Codex also accepts discovery, monitoring and investigation for read-only assignments.
py -I tools/scripts/fleet_profile.py [--ledger PATH] show|set codex|claude [--now]|resolve ROLE [--set NAME]|--self-test
# Per-thread checkpoints (FA1, #710) in checkpoints/<thread>.json next to the ledger; --dir picks another directory.
# write replaces the file atomically from a JSON object (- reads stdin) with the fields issue, worktree, branch,
# head, pr, prHead, gates (command, inputsHead, result, log), lane, cargo, review and next (required); unknown
# fields, a malformed or oversized file (64 KiB) and an unknown schema version are refused with exit status 2.
# read takes a thread id or a checkpoint path and prints branch, head, gates and next action; --verify compares
# head and branch with the worktree and prints each mismatch with exit status 1. It checks only the local head and
# branch, not the pull request head on GitHub. Any printable T3 thread id up to 256 characters is accepted; an id
# that is not a safe file name (T3 ids hold ':' and '%', and device names such as nul or com1) is stored under a
# readable prefix and a hash of the id. Input and output are UTF-8. Host tests: test_checkpoint.py.
py -I tools/scripts/checkpoint.py [--dir DIR] write coordinator|implementer|reviewer THREAD --json FILE|-
py -I tools/scripts/checkpoint.py [--dir DIR] read THREAD|PATH.json [--verify] [--raw]
py -I tools/scripts/test_checkpoint.py
# Rollover and fleet switch of one thread (FA2, #720). plan refuses (exit 1) while a turn runs or without a
# checkpoint, and otherwise prints the calls in order: t3_thread_configure with the active set's model for ROLE,
# t3_thread_send with freshContext, mode queue, a clientRequestId stable until the thread runs again, and the
# checkpoint pointer, then the verify command. verify reads T3's database read-only and exits 0 pass, 1 fail,
# 2 pending, 3 unknown. It passes only when the sent run completed in a new provider session that starts at that
# run, received no T3 context handoff and runs the resolved provider and model. Occupancy is reported, not judged:
# a turn's only sample is taken at the end of its run. A model-only switch, carried context, the wrong model or a
# failed sent run fails; run plan again for a new send. Reuse a request id only while the send is not recorded.
py -I tools/scripts/rollover.py plan THREAD ROLE [--ledger PATH] [--database PATH] [--checkpoints DIR]
py -I tools/scripts/rollover.py verify THREAD ROLE --request-id ID|--since ISO [--ledger PATH] [--database PATH]
py -I tools/scripts/test_rollover.py
# Quota, stall and orphan watchdog (FA3 and FA5, #721). Classifies the coordinator, lane holders, checkpoint
# writers and the coordinator's children that ran in the last day (not archived) as ok, quota, switch,
# slow-gate, stuck or unknown. Events (quota, resume, thread-quota, switch, stuck, orphan) are recorded in the
# ledger's fleetWatch record under the dispatch lock and printed on every run until --ack KEY acknowledges them;
# one whose condition cleared first is dropped, except resume. --dry-run records nothing; a busy lock prints
# status busy and no events. Stuck means idle past --stall-minutes (default 45) while holding a lane, owing a
# report (last run not completed) or being the coordinator; a QEMU, Cargo or test process in the worktree makes it
# slow-gate instead.
py -I tools/scripts/fleet_watch.py [--dry-run] [--stall-minutes N] [--ledger PATH] [--database PATH] [--checkpoints DIR]
py -I tools/scripts/fleet_watch.py --ack KEY [KEY ...] [--ledger PATH]
py -I tools/scripts/test_fleet_watch.py
# The generated files: klib/src/hc.rs (from Kernel/KernelA.HH) and kernel/src/exports.rs (from kernel/exports.txt)
sh tools/scripts/gen.sh
# Which kernel symbols the HolyC code uses and the kernel does not export yet (-v prints the names)
py -I tools/scripts/gap.py [-v]
# The RAM disk image: the original tree with overlay directories laid over it. run_kernel.py builds the cache
# target/esp/TempleOS.IMG when it is missing and copies it into each run; TOS_IMAGE=new rebuilds it.
# --session makes a release modern boot volume: it adds /Modern/Session.ELF, built from tools/apps/session.rs
# and Agent, AgentPanel, wasi and build using Cargo and rustc for x86_64-unknown-none (I120).
# --live includes the installed session and adds /Modern/Live.ELF with the desktop packages.
py -I tools/scripts/mkimage.py [--free MB] [--session|--live] <out.img> <tree> [overlay ...]
```

## HolyC in the kernel and the differential tests

```sh
# HolyC inside the kernel: TOS_TEST_HC names a file the kernel compiles and runs instead of StartOS.HC.
# test_kernel_diff.py runs the differential programs that way and compares (one WHPX boot, about 60 seconds;
# TOS_QEMU_ARGS="-accel tcg" for a TCG run, which exceeds its 300-second bound with all programs, #233).
# Compile errors reach the serial log only in this mode; on the desktop they appear only on screen, so
# code that needs Adam (GetI64 and the like) is checked with a screenshot instead.
TOS_TEST_HC=Prog.HC py -I tools/scripts/run_kernel.py [timeout-seconds]
py -I tools/scripts/test_kernel_diff.py [Name ...]
# HolyC back end: the differential test (DIFF=Name runs one program; outputs go to target/tmp/diff/),
# and reference outputs for programs whose .txt is missing or stale (about 15 seconds each; --all redoes all)
cargo test -p holyc --test diff
py -I tools/scripts/diff_ref.py [Name ...|--all]
```

## Reference machine and the OS test suite

```sh
# Reference machine. make-base installs the original into vm/ref-base.img once (about 4 minutes).
# run executes a HolyC file there and prints its output as DolDoc text (about 12 seconds).
py -I tools/scripts/tos_ref.py make-base
# With a shots directory, each "shot <name>" line the program writes to port 0xE9 saves the screen there.
py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds] [shots-dir]
# Extra QEMU arguments for the reference machine come from TOS_QEMU_ARGS, for example "-accel whpx".
# The original OS test suite, split over parallel reference machines (about 15 minutes with WHPX)
TOS_QEMU_ARGS="-accel whpx -m 1024" py -I tools/scripts/tos_suite.py <workdir>
# The same chunks on the Rust kernel, one boot each (-accel whpx by default, built with KERNEL_TRACE).
# Prints each test's outcome and the throws and unbound functions logged in it; target/suite/ keeps the
# logs, result.md, the table, and shots/chunk<k>/, a screen at each closing point of each test (tos_suite.py saves the
# same under <workdir>/shots/ for comparison by eye, about 2 MB a screen). Up to about two hours; chunk numbers pick chunks (0-5, 6 is Titanium).
# TOS_SUITE_JOBS=N boots N chunks at once, each a QEMU that counts as one VM lane.
py -I tools/scripts/test_kernel_suite.py [chunk ...]
# New terminals spawned, sent text and keys, and ended in a loop, each wait with a deadline; a missed one logs the
# terminal's flags and job queues (docs/G8-Terminal-Stall.md). --ref runs it on the reference machine, --exe the
# TaskExe-before-keys case, --battle the suite's BattleLines test with the terminal's document dumped around Exit.
py -I tools/scripts/test_terminal_stall.py [--ref] [--exe|--battle] [cycles]
# --battle-suite repeats the suite's DoBattleLines step for step (with the runner's second before each DeathWait) for
# [cycles] (default 10); a stall dumps what Exit; left in the terminal's document and the job queues (issue #177).
py -I tools/scripts/test_terminal_stall.py [--ref] --battle-suite [cycles]
# The original ISO as a live CD, BIOS mode, with a window. It stops at "Install onto hard drive (y or n)?"
"C:/Program Files/qemu/qemu-system-x86_64.exe" -m 2048 -cdrom TempleOS_v5-03.ISO -boot d
```

When the kernel resets without a message, set `TOS_QEMU_ARGS="-d int,cpu_reset"` before `run_kernel.py`.
