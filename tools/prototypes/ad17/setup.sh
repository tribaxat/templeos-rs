#!/bin/sh
# T1 probe (docs/AD17-Route-Probe.md), step 1: fetch the pinned sources and tools
# into $WORK inside the templeos-build WSL distribution and apply every patch.
# Usage (from Windows): wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/setup.sh
# Safe to rerun: an existing checkout is left alone, and a rust checkout whose patches did not
# all apply is refused (delete $WORK/rust and rerun). Nothing here runs on Windows.
# Distribution packages: build-essential curl git python3 time xz-utils. cmake and ninja are not
# needed: bootstrap downloads the CI build of LLVM (download-ci-llvm) and its stage0 compiler
# (the beta of 2026-09-29 from static.rust-lang.org, pinned by the checkout's src/stage0).
# Only nightly-2026-10-19 is installed; it builds wild.wasm.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=${WORK:-/work}
mkdir -p "$WORK"
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq build-essential curl git python3 time xz-utils >/dev/null
cd "$WORK"

RUST_COMMIT=b6eeb93c992027a03e1fd120b6652546396b142c      # nightly-2026-10-19
PLAYGROUND_COMMIT=f5298630dda0f2dc2b44f6ae1b54add7a77d8316 # ryancbuckley/rust-playground-inbrowser
COGWASM_COMMIT=b28b22f9e09bf3aa5f562c06633a7916ec91a219    # TeamNodeCraft/CogWasm
WILD_COMMIT=fd79578abb968275788428a6c639d967d974128f       # the Wild CogWasm pins
WASI_SDK=wasi-sdk-34.0-x86_64-linux
WASMTIME=wasmtime-v50.0.2-x86_64-linux

checkout() { # dir url commit
  if [ ! -d "$1/.git" ]; then
    git init -q "$1"
    git -C "$1" fetch -q --depth 1 "$2" "$3"
    git -C "$1" checkout -q -b probe FETCH_HEAD
  fi
}

checkout playground https://github.com/ryancbuckley/rust-playground-inbrowser $PLAYGROUND_COMMIT
checkout cogwasm https://github.com/TeamNodeCraft/CogWasm $COGWASM_COMMIT
checkout wild https://github.com/wild-linker/wild $WILD_COMMIT
if [ ! -d rust/.git ]; then
  checkout rust https://github.com/rust-lang/rust $RUST_COMMIT
  git -C rust -c user.name=probe -c user.email=probe@localhost am -q "$WORK"/playground/patches/rust/*.patch
  git -C rust -c user.name=probe -c user.email=probe@localhost am -q \
    "$WORK"/cogwasm/compiler/patches/rust/0001-wasm-run-compiler-and-codegen-on-calling-thread.patch
  for p in "$HERE"/patches/rust/*.patch; do
    [ -f "$p" ] && git -C rust -c user.name=probe -c user.email=probe@localhost am -q "$p"
  done
  for p in "$WORK"/cogwasm/compiler/patches/wild/*.patch; do
    git -C wild apply "$p"
  done
  touch rust/.probe-patched
fi
test -f rust/.probe-patched || { echo "$WORK/rust is only partly patched: delete it and rerun" >&2; exit 1; }

if [ ! -d $WASI_SDK ]; then
  curl -fsSLO https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-34/$WASI_SDK.tar.gz
  echo "b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4  $WASI_SDK.tar.gz" | sha256sum -c
  tar xzf $WASI_SDK.tar.gz
fi
if [ ! -d $WASMTIME ]; then
  curl -fsSLO https://github.com/bytecodealliance/wasmtime/releases/download/v50.0.2/$WASMTIME.tar.xz
  echo "5db0ca8e838ab95a51ba9acdf11f42888bcd0092dda45a86129ae540c4fa952c  $WASMTIME.tar.xz" | sha256sum -c
  tar xJf $WASMTIME.tar.xz
fi
if [ ! -x "$HOME/.cargo/bin/rustup" ]; then
  curl -fsSL https://sh.rustup.rs -o rustup-init.sh
  # The script changes with rustup releases: a new one is checked by hand, then recorded here.
  # The rustup binary it downloads is not hashed here (accepted for the probe); rustup checks
  # the toolchain archives it installs against the channel's own SHA-256 manifest.
  echo "d890e2fef6fa991b19cde2e608199bc1dca4e37f41f884edf8849ff693048de6  rustup-init.sh" | sha256sum -c
  sh rustup-init.sh -y --profile minimal --default-toolchain none
fi
"$HOME/.cargo/bin/rustup" toolchain install nightly-2026-10-19 --profile minimal \
  --component rust-src --target wasm32-wasip1,x86_64-unknown-none
sed "s|@WASI_SDK@|$WORK/$WASI_SDK|g" "$HERE/bootstrap.toml" > rust/bootstrap.toml
git -C rust log --format='%H %s' -30 | cat
