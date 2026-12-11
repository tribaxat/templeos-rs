#!/bin/sh
# T1 probe (docs/AD17-Route-Probe.md), step 2: build rustc.wasm (wasm32-wasip1, Cranelift
# only) with the sysroot for x86_64-unknown-none, and wild.wasm, inside templeos-build.
# Usage (from Windows): wsl -d templeos-build -- sh /mnt/c/<worktree>/tools/prototypes/ad17/build.sh
# Needs setup.sh first. Four parallel jobs; about an hour the first time.
set -eu
WORK=${WORK:-/work}
. "$HOME/.cargo/env"
W=$WORK/wasi-sdk-34.0-x86_64-linux
cd "$WORK/rust"
/usr/bin/time -v ./x.py install --ci=false 2>&1 | tee "$WORK/build-rustc.log" | grep -E '^(Building|Installing|Build completed|error)|Elapsed|Maximum resident'
test -f build/wasm32-wasip1/stage2/bin/rustc.wasm
cd "$WORK/wild"
CC_wasm32_wasip1="$W/bin/clang" AR_wasm32_wasip1="$W/bin/llvm-ar" \
  CFLAGS_wasm32_wasip1="--sysroot=$W/share/wasi-sysroot" CARGO_BUILD_JOBS=4 \
  cargo +nightly-2026-10-19 build --release --target wasm32-wasip1 -p wild-linker 2>&1 | tail -3
ls -l "$WORK/rust/build/wasm32-wasip1/stage2/bin/rustc.wasm" target/wasm32-wasip1/release/wild.wasm
