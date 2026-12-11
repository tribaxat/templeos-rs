#!/bin/sh
# T2 (docs/AD17-Linker.md): measure wild.wasm as the guest linker. Needs setup.sh, build.sh,
# probe.sh (for the precompiled modules) and wild_nozstd.sh.
# Usage (from Windows): wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/linker.sh
# For the T1 build of wild.wasm and the one without default features: size, imports, and on
# the archives rustc.wasm makes of files.rs and shell.rs, three link times and the peak linear
# memory of the link alone. Then the relocation survey of relocs.sh on both archives.
set -eu
WORK=${WORK:-/work}
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
P=$WORK/probe
A=$P/archives
WT=$WORK/wasmtime-v50.0.2-x86_64-linux/wasmtime
FULL=$WORK/wild/target/wasm32-wasip1/release/wild.wasm
MIN=$WORK/wild/target-min/wasm32-wasip1/release/wild.wasm
D15="--edition 2024 --target x86_64-unknown-none -C code-model=small -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo"
mkdir -p "$A"
"$WT" compile "$MIN" -o "$P/wild-min.cwasm"

echo "== archives from rustc.wasm"
for app in files shell; do
  # shellcheck disable=SC2086
  sh "$HERE/compile.sh" "$A/$app.ELF" "$REPO/tools/apps/$app.rs" $D15
  cp "$P/root/out/$app.ELF.a" "$A/$app.a"
  ls -l "$A/$app.a" "$A/$app.ELF" | awk '{print $5, $9}'
done

for w in wild wild-min; do
  m=$FULL; [ $w = wild-min ] && m=$MIN
  echo "== $w: $(stat -c %s "$m") bytes, $(stat -c %s "$P/$w.cwasm") precompiled"
  python3 -I "$HERE/wasm_imports.py" "$m"
  # The name section keeps C function names: zstd's start with ZSTD_ (or HUF_, FSE_).
  echo "-- distinct zstd C function names: $(grep -a -o -E '(ZSTD|HUF|FSE)_[A-Za-z0-9_]+' "$m" | sort -u | wc -l)"
  for app in files shell; do
    rm -f "$P/times.log"
    for _ in 1 2 3; do
      # shellcheck disable=SC2086
      WILD=$P/$w.cwasm sh "$HERE/compile.sh" "$A/$app.$w.ELF" "$A/$app.a" $D15
    done
    echo "-- $app: $(awk '{printf "%s s / %s KiB, ", $3, $5}' "$P/times.log")(wall / host peak RSS)"
    lo=1; hi=32768
    while [ $((hi - lo)) -gt 1 ]; do
      mid=$(((lo + hi) / 2))
      # shellcheck disable=SC2086
      if WILD=$P/$w.cwasm MAXMEM=$((mid * 65536)) sh "$HERE/compile.sh" "$A/peak.ELF" "$A/$app.a" $D15 >/dev/null 2>&1
      then hi=$mid; else lo=$mid; fi
    done
    echo "-- $app: peak linear memory $hi pages = $((hi * 64)) KiB; image $(stat -c %s "$A/$app.$w.ELF") bytes"
  done
done
cmp "$A/files.wild.ELF" "$A/files.wild-min.ELF" && cmp "$A/shell.wild.ELF" "$A/shell.wild-min.ELF" ||
  { echo "the two linkers give different images" >&2; exit 1; }
echo "both linkers give byte-identical images"
for app in files shell; do sh "$HERE/relocs.sh" "$A/$app.a" "$A/$app.wild.ELF"; done
