#!/bin/sh
# T5 (docs/AD17-SDK.md): collect the files of the AD17 SDK volume into target/sdk/stage of this
# checkout, and write their pins to target/sdk/pins.txt, inside the templeos-build distribution.
# Needs tools/prototypes/ad17/setup.sh, build.sh and wild_nozstd.sh first. Usage (from Windows):
#   wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/sdk/stage.sh
# Then, on Windows: py -I tools/scripts/mksdk.py build target/sdk/stage target/sdk/sdk.img --pins target/sdk/pins.txt
set -eu
WORK=${WORK:-/work}
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
OUT=$REPO/target/sdk/stage
PINS=$REPO/target/sdk/pins.txt
LIB=lib/rustlib/x86_64-unknown-none/lib
test -f "$WORK/rust/.probe-patched" || { echo "run setup.sh and build.sh first" >&2; exit 1; }
rm -rf "$OUT"
mkdir -p "$OUT/sysroot/$LIB" "$OUT/licenses/rust" "$OUT/licenses/wild" "$OUT/doc"
cp "$WORK/rust/build/wasm32-wasip1/stage2/bin/rustc.wasm" "$OUT/rustc.wasm"
cp "$WORK/wild/target-min/wasm32-wasip1/release/wild.wasm" "$OUT/wild.wasm"
cp "$REPO/tools/sdk/tos.rs" "$OUT/tos.rs"
# The agent's context pack (AD25, #445): the SDK reference, the system calls, an example.
cp "$REPO/tools/sdk/doc/SDK.TXT" "$REPO/tools/sdk/doc/Calls.TXT" "$REPO/tools/sdk/doc/Hello.rs" "$OUT/doc/"
# The .rmeta files stay: these .rlib files hold only a metadata stub. Each name loses its
# "-<hash>" part, which rustc does not need: libcompiler_builtins-<hash>.rlib is 42 bytes,
# above RedSea's 37.
for f in "$WORK/rust/dist/$LIB"/*.rlib "$WORK/rust/dist/$LIB"/*.rmeta; do
  cp "$f" "$OUT/sysroot/$LIB/$(basename "$f" | sed 's/-[0-9a-f]*\././')"
done
cp "$WORK/rust/COPYRIGHT" "$WORK/rust/LICENSE-APACHE" "$WORK/rust/LICENSE-MIT" "$OUT/licenses/rust/"
cp "$WORK/wild/LICENSE-APACHE" "$WORK/wild/LICENSE-MIT" "$OUT/licenses/wild/"
{
  echo "rust-base b6eeb93c992027a03e1fd120b6652546396b142c nightly-2026-10-19"
  echo "rust-patched $(git -C "$WORK/rust" rev-parse HEAD)"
  for p in "$WORK"/playground/patches/rust/*.patch \
    "$WORK"/cogwasm/compiler/patches/rust/0001-wasm-run-compiler-and-codegen-on-calling-thread.patch \
    "$REPO"/tools/prototypes/ad17/patches/rust/*.patch; do
    echo "rust-patch $(sha256sum "$p" | cut -d' ' -f1) $(basename "$p")"
  done
  echo "bootstrap.toml $(sha256sum "$REPO/tools/prototypes/ad17/bootstrap.toml" | cut -d' ' -f1)"
  echo "wild $(git -C "$WORK/wild" rev-parse HEAD) --no-default-features"
  for p in "$WORK"/cogwasm/compiler/patches/wild/*.patch; do
    echo "wild-patch $(sha256sum "$p" | cut -d' ' -f1) $(basename "$p")"
  done
  echo "wasi-sdk wasi-sdk-34.0-x86_64-linux.tar.gz b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4"
} >"$PINS"
cat "$PINS"
du -sb "$OUT"
