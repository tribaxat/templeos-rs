#!/bin/sh
# AD17 probe (docs/AD17-Route-Probe.md, docs/AD17-Linker.md): build one guest application with
# rustc.wasm and wild.wasm under Wasmtime, which sees one directory only ($ROOT, mapped to /).
# Usage: compile.sh OUT.ELF SRC.rs [rustc arguments, as the QEMU tests pass them]
#        compile.sh OUT.ELF IN.a [the same arguments]   (link only: IN.a is a staticlib)
# SRC is a path inside this repository. `-o` and `-C link-arg=` arguments are ignored: the
# crate is built as a staticlib (rustc cannot start a linker under WASI) and wild links it
# with the arguments rustc gives rust-lld for x86_64-unknown-none. Each step appends its
# wall time and peak resident set to $ROOT/../times.log. MAXMEM caps linear memory (bytes).
# WILD names the precompiled linker (default $WORK/probe/wild.cwasm).
set -eu
WORK=${WORK:-/work}
REPO=$(cd "$(dirname "$0")/../../.." && pwd)
ROOT=$WORK/probe/root
WT=$WORK/wasmtime-v50.0.2-x86_64-linux/wasmtime
WILD=${WILD:-$WORK/probe/wild.cwasm}
out=$1; src=$2; shift 2
name=$(basename "$out")
mkdir -p "$ROOT/out"
case $src in
  *.a) cp "$src" "$ROOT/out/$name.a" ;;
  *)
    rel=$(realpath --relative-to="$REPO" "$src")
    case $rel in ../*) echo "source outside the repository: $src" >&2; exit 1 ;; esac
    # The sysroot's x86_64-unknown-none libraries and the sources. Copied fresh each time, so
    # a rebuilt sysroot never leaves a stale libcore beside the new one.
    rm -rf "$ROOT/sysroot" "$ROOT/src" && mkdir -p "$ROOT/sysroot/lib/rustlib/x86_64-unknown-none" "$ROOT/src"
    cp -r "$WORK/rust/dist/lib/rustlib/x86_64-unknown-none/lib" "$ROOT/sysroot/lib/rustlib/x86_64-unknown-none/"
    (cd "$REPO" && find tools/apps tools/sdk tools/fixtures klib/src/shell -name '*.rs' | tar -cf - -T -) |
      tar -xf - -C "$ROOT/src" ;;
esac

# The tests' compile arguments, minus output and link arguments.
args=""; strip=""; skip=""
for a in "$@"; do
  if [ -n "$skip" ]; then skip=""; continue; fi
  case $a in
    -o) skip=1 ;;
    link-arg=*) args=${args% -C} ;;
    strip=debuginfo) args="$args $a"; strip=--strip-debug ;;
    strip=symbols) args="$args $a"; strip=--strip-all ;;
    *) args="$args $a" ;;
  esac
done
envs=""
[ -n "${AD7_BAD:-}" ] && envs="--env AD7_BAD=$AD7_BAD"
mem=""
[ -n "${MAXMEM:-}" ] && mem="-W max-memory-size=$MAXMEM"

step() { # label, then the command; TRACE=1 logs every WASI call to $WORK/probe/<name>.<label>.trace
  l=$1; shift
  if [ -n "${TRACE:-}" ]; then
    WASMTIME_LOG=wasmtime_wasi=trace "$@" 2> "$WORK/probe/$name.$l.trace"
  else
    /usr/bin/time -f "$name $l %e s %M KiB" -a -o "$WORK/probe/times.log" "$@"
  fi
}
case $src in *.a) ;; *)
  # shellcheck disable=SC2086
  # unknown-imports-trap: rustc.wasm imports playground::spawn (its linker hook, patch 0003 of
  # the playground series); a staticlib build never calls it.
  step rustc $WT run --allow-precompiled -W unknown-imports-trap=y $mem $envs --dir "$ROOT::/" "$WORK/probe/rustc.cwasm" \
    $args --sysroot /sysroot --crate-type staticlib -o "/out/$name.a" "/src/$rel" ;;
esac
# shellcheck disable=SC2086
step wild $WT run --allow-precompiled $mem --dir "$ROOT::/" "$WILD" \
  -m elf_x86_64 -u _start "/out/$name.a" --as-needed -Bstatic --eh-frame-hdr -z noexecstack -o "/out/$name" \
  --gc-sections -pie -z relro -z now $strip --entry=_start --no-dynamic-linker
cp "$ROOT/out/$name" "$out"
