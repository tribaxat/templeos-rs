#!/bin/sh
# T2 (docs/AD17-Linker.md): build wild.wasm without its default features (zstd, fork,
# plugins, wasm output), with no C compiler given, into $WORK/wild/target-min. Needs
# setup.sh and build.sh. Usage (from Windows):
#   wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/wild_nozstd.sh
# Prints the crates that have a build script, so a C dependency would show, and the size.
set -eu
WORK=${WORK:-/work}
. "$HOME/.cargo/env"
cd "$WORK/wild"
CARGO_BUILD_JOBS=4 /usr/bin/time -f "wild.wasm (no default features) %e s %M KiB" \
  cargo +nightly-2026-10-19 build --release --target wasm32-wasip1 -p wild-linker \
  --no-default-features --target-dir target-min 2>&1 | tail -3
echo "== crates with a build script"
ls target-min/release/build | sed 's/-[0-9a-f]*$//' | sort -u
echo "== zstd in the dependency graph"
cargo +nightly-2026-10-19 tree --target wasm32-wasip1 -p wild-linker --no-default-features -e normal |
  grep -i zstd || echo none
ls -l target-min/wasm32-wasip1/release/wild.wasm | awk '{print $5, $9}'
sha256sum target-min/wasm32-wasip1/release/wild.wasm
