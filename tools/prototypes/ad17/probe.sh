#!/bin/sh
# T1 probe (docs/AD17-Route-Probe.md), step 3: measure. Needs setup.sh and build.sh.
# Usage (from Windows): wsl -d templeos-build -- sh /mnt/c/<worktree>/tools/prototypes/ad17/probe.sh
# Prints the file sizes, the imports, the WASI calls made, the times and the peak linear
# memory of each step, and leaves Hello.ELF and Files.ELF in $WORK/probe/.
set -eu
WORK=${WORK:-/work}
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
P=$WORK/probe
WT=$WORK/wasmtime-v50.0.2-x86_64-linux/wasmtime
RUSTC=$WORK/rust/build/wasm32-wasip1/stage2/bin/rustc.wasm
WILD=$WORK/wild/target/wasm32-wasip1/release/wild.wasm
mkdir -p "$P"
rm -f "$P/times.log"

echo "== precompile (Wasmtime translates each module to native code once)"
/usr/bin/time -f "rustc.wasm compile %e s %M KiB" "$WT" compile "$RUSTC" -o "$P/rustc.cwasm"
/usr/bin/time -f "wild.wasm compile %e s %M KiB" "$WT" compile "$WILD" -o "$P/wild.cwasm"

D15="--edition 2024 --target x86_64-unknown-none -C code-model=small -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo"
build() { # repeat, then the compile.sh arguments
  n=$1; shift
  while [ "$n" -gt 0 ]; do sh "$HERE/compile.sh" "$@"; n=$((n - 1)); done
}
echo "== builds, three each"
# shellcheck disable=SC2086
build 3 "$P/Hello.ELF" "$REPO/tools/fixtures/ad8/hello.rs" $D15
# shellcheck disable=SC2086
build 3 "$P/Files.ELF" "$REPO/tools/apps/files.rs" $D15
cat "$P/times.log"

echo "== WASI calls made (files.rs)"
# shellcheck disable=SC2086
TRACE=1 sh "$HERE/compile.sh" "$P/Files.trace.ELF" "$REPO/tools/apps/files.rs" $D15
cmp "$P/Files.ELF" "$P/Files.trace.ELF" && echo "traced build is byte-identical"
for s in rustc wild; do
  echo "-- $s"
  grep 'result=' "$P/Files.trace.ELF.$s.trace" | grep -o 'function="[a-z_]*"' |
    sed 's/function=//; s/"//g' | sort | uniq -c | sort -rn
done

echo "== peak linear memory: the smallest cap under which the step still succeeds"
peak() { # label, then compile.sh arguments; bisects MAXMEM in 64 KiB pages
  label=$1; shift
  lo=1; hi=32768 # 64 KiB .. 2 GiB
  while [ $((hi - lo)) -gt 1 ]; do
    mid=$(((lo + hi) / 2))
    if MAXMEM=$((mid * 65536)) sh "$HERE/compile.sh" "$@" >/dev/null 2>&1; then hi=$mid; else lo=$mid; fi
  done
  echo "$label: $hi pages = $((hi * 64)) KiB (both steps run under the cap)"
}
# shellcheck disable=SC2086
peak hello "$P/Peak.ELF" "$REPO/tools/fixtures/ad8/hello.rs" $D15
# shellcheck disable=SC2086
peak files "$P/Peak.ELF" "$REPO/tools/apps/files.rs" $D15

echo "== imports"
for m in "$RUSTC" "$WILD"; do echo "-- $m"; python3 -I "$HERE/wasm_imports.py" "$m"; done

echo "== sizes (bytes)"
ls -l "$RUSTC" "$WILD" "$P/rustc.cwasm" "$P/wild.cwasm" "$P/Hello.ELF" "$P/Files.ELF" | awk '{print $5, $9}'
ls -l "$P/root/out" | awk 'NR > 1 {print $5, $9}'
ls -l "$P/root/sysroot/lib/rustlib/x86_64-unknown-none/lib" | awk 'NR > 1 {print $5, $9}'
du -sb "$P/root/sysroot"
sha256sum "$RUSTC" "$WILD" "$P/Hello.ELF" "$P/Files.ELF"
