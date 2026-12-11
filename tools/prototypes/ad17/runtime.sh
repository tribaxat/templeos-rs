#!/bin/sh
# AD17 step T3 (docs/AD17-Runtime.md): measure the ways to run rustc.wasm and wild.wasm.
# Needs T1's setup.sh, build.sh and probe.sh (rustc.cwasm, wild.cwasm, $WORK/probe/root).
# Usage (from Windows): wsl -d templeos-build -u root -- sh /mnt/c/<worktree>/tools/prototypes/ad17/runtime.sh STEP
#   setup      fetch w2c2 and SIMDe (pinned), build w2c2; build wasmi-run (wasmi_run.rs), Wasmi 2.0.5
#   translate  Pulley bytecode of both modules (Wasmtime), and C by w2c2 compiled with gcc -O2
#              into static PIEs, timing each; at most 4 jobs
#   measure    build files.rs and shell.rs three times under each way; times, peak resident
#              set, output compared byte for byte with Wasmtime's; peak linear memory of
#              shell.rs; native stack the translated rustc needs
#   size       Wasmi (wasmi_size.rs) and Wasmtime with Pulley (wasmtime_size.rs), each alone
#              as a no_std static PIE for x86_64-unknown-none at opt-level 1 and 3
# Everything it fetches or builds stays in $WORK/t3 inside the distribution.
set -eu
WORK=${WORK:-/work}
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
T=$WORK/t3
ROOT=$WORK/probe/root
WT=$WORK/wasmtime-v50.0.2-x86_64-linux/wasmtime
RUSTC=$WORK/rust/build/wasm32-wasip1/stage2/bin/rustc.wasm
WILD=$WORK/wild/target/wasm32-wasip1/release/wild.wasm
W2C2_REV=b0df88f5f877aed16eae32b1699c55cd0b4d2027
S=$T/w2c2-src
SIMDE=$T/simde-src
SIMDE_REV=a4c71b1e3898044c2acebabf58919216bf373781
SIMDEDEF="-DW2C2_SIMDE_HEADER=\"$SIMDE/simde/wasm/simd128.h\""
LOG=$T/times.log
export PATH=/root/.cargo/bin:$PATH
mkdir -p "$T" && cd "$T"

setup() {
  if [ ! -d "$S" ]; then
    mkdir "$S" && git clone -q https://github.com/turbolent/w2c2 "$S"
    git -C "$S" checkout -q $W2C2_REV
  fi
  # rustc.wasm uses SIMD128; w2c2 maps it onto SIMDe (header-only).
  if [ ! -d "$SIMDE" ]; then
    mkdir "$SIMDE" && git clone -q https://github.com/simd-everywhere/simde "$SIMDE"
    git -C "$SIMDE" checkout -q $SIMDE_REV
  fi
  cmake -S "$S/w2c2" -B "$S/build-w2c2" -DCMAKE_BUILD_TYPE=Release >/dev/null && cmake --build "$S/build-w2c2" -j 4
  cmake -S "$S/wasi" -B "$S/build-wasi" -DCMAKE_BUILD_TYPE=Release >/dev/null && cmake --build "$S/build-wasi" -j 4
  mkdir -p "$T/wasmi-run/src"
  cat > "$T/wasmi-run/Cargo.toml" <<EOF
[package]
name = "wasmi-run"
version = "0.1.0"
edition = "2024"
[dependencies]
wasmi = { version = "=2.0.5", features = ["simd"] }
wasmi_wasi = "=2.0.5"
[profile.release]
lto = "fat"
codegen-units = 1
EOF
  cp "$HERE/wasmi_run.rs" "$T/wasmi-run/src/main.rs"
  (cd "$T/wasmi-run" && cargo +1.99.1 build --release -j 4)
}

native() { # module name, wasm file, w2c2 module prefix
  m=$1; D=$T/n-$1; MOD=$3
  rm -rf "$D" && mkdir -p "$D/O2" && cp "$2" "$D/$m.wasm"
  t "w2c2 $m" "$S/build-w2c2/w2c2" -t 4 -d gnu-ld -f 1000 "$D/$m.wasm" "$D/$m.c"
  start=$(date +%s)
  ls "$D"/*.c | S=$S D=$D LOG=$LOG SIMDEDEF=$SIMDEDEF xargs -P 4 -I{} sh -c \
    '/usr/bin/time -a -o $LOG -f "gcc %e s %M KiB {}" gcc -O2 "$SIMDEDEF" -I$S/w2c2 -I$D -c {} -o $D/O2/$(basename {} .c).o'
  (cd "$D/O2" && cp "../$MOD.data" . && ld -r -b binary -o data.o "$MOD.data" &&
    objcopy --redefine-sym "_binary_${MOD}_data_start=${MOD}Data" --redefine-sym "_binary_${MOD}_data_end=${MOD}DataEnd" \
      --redefine-sym "_binary_${MOD}_data_size=${MOD}DataSize" data.o)
  gcc -O2 -I"$S/w2c2" -I"$S/wasi" -I"$D" -DMOD="$MOD" "-DHDR=\"$m.h\"" -c "$HERE/w2c2_main.c" -o "$D/O2/main.o"
  t "link $m" gcc -static-pie "$D"/O2/*.o -o "$D/O2/$m" -L"$S/build-wasi" -lw2c2wasi -lm -lpthread
  echo "native $m: C files $(ls "$D"/*.c | wc -l), C bytes $(cat "$D"/*.c "$D"/*.h | wc -c), wall $(($(date +%s) - start)) s"
  grep "^gcc" "$LOG" | grep "n-$m/" | awk '{s += $2; if ($4 > m) m = $4} END {print "gcc: sum", s, "s, largest job", m, "KiB"}'
  ls -l "$D/O2/$m"; size "$D/O2/$m"
  echo "relative relocations: $(readelf -rW "$D/O2/$m" | grep -c R_X86_64_RELATIVE)"
}

translate() {
  rm -f "$LOG"
  mkdir -p "$T/pulley"
  t "pulley rustc" "$WT" compile --target pulley64 "$RUSTC" -o "$T/pulley/rustc.cwasm"
  t "pulley wild" "$WT" compile --target pulley64 "$WILD" -o "$T/pulley/wild.cwasm"
  ls -l "$T/pulley"
  native wild "$WILD" m4_wild
  native rustc "$RUSTC" m5_rustc
  cat "$LOG"
}

t() { # label, command: append wall time and peak resident set to $LOG
  l=$1; shift
  /usr/bin/time -a -o "$LOG" -f "$l %e s %M KiB" "$@"
}

D15="--edition 2024 --target x86_64-unknown-none -C code-model=small -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo"
LINK="-m elf_x86_64 -u _start --as-needed -Bstatic --eh-frame-hdr -z noexecstack --gc-sections -pie -z relro -z now --strip-debug --entry=_start --no-dynamic-linker"

run() { # label (- for untimed), way, step (rustc|wild), then the module's arguments; / is $ROOT
  l=$1; w=$2; s=$3; shift 3
  case $w in
    wasmtime) set -- "$WT" run --allow-precompiled -W unknown-imports-trap=y --dir "$ROOT::/" "$WORK/probe/$s.cwasm" "$@" ;;
    pulley) set -- "$WT" run --target pulley64 --allow-precompiled -W unknown-imports-trap=y --dir "$ROOT::/" "$T/pulley/$s.cwasm" "$@" ;;
    wasmi) eval "m=\$$(echo "$s" | tr a-z A-Z)"; set -- "$T/wasmi-run/target/release/wasmi-run" "$ROOT" "$m" "$@" ;;
    native) set -- env ROOT="$ROOT" "$T/n-$s/O2/$s" "$@" ;;
  esac
  if [ "$l" = - ]; then "$@"; else t "$l" "$@"; fi
}

build() { # way, app name, source path in the repository
  w=$1; a=$2; out=/out/$w.$a
  # shellcheck disable=SC2086
  run "$w $a rustc" "$w" rustc $D15 --sysroot /sysroot --crate-type staticlib -o "$out.a" "/src/$3" 2>/dev/null ||
    echo "$w $a: rustc failed"
  # shellcheck disable=SC2086
  run "$w $a wild" "$w" wild $LINK "$out.a" -o "$out" || echo "$w $a: wild failed"
  cmp "$ROOT$out" "$ROOT/out/wasmtime.$a" || echo "$w $a: output differs from Wasmtime's"
}

measure() {
  rm -f "$LOG"
  # A fresh root: the sysroot and the sources of this checkout (compile.sh copies them).
  # shellcheck disable=SC2086
  sh "$HERE/compile.sh" "$T/Base.ELF" "$REPO/tools/fixtures/ad8/hello.rs" $D15 2>/dev/null
  ulimit -s unlimited # the translated rustc recurses on the native stack
  for w in wasmtime pulley native wasmi; do
    for i in 1 2 3; do
      build $w files tools/apps/files.rs
      build $w shell tools/apps/shell.rs
    done
  done
  sort -s -k1,3 "$LOG"
  ls -l "$ROOT/out/wasmtime.files" "$ROOT/out/wasmtime.shell" | awk '{print $5, $9}'

  echo "== peak linear memory of shell.rs (64 KiB pages; both steps under the cap)"
  lo=1; hi=32768
  while [ $((hi - lo)) -gt 1 ]; do
    mid=$(((lo + hi) / 2))
    if MAXMEM=$((mid * 65536)) sh "$HERE/compile.sh" "$T/Peak.ELF" "$REPO/tools/apps/shell.rs" $D15 >/dev/null 2>&1; then hi=$mid; else lo=$mid; fi
  done
  echo "shell: $hi pages = $((hi * 64)) KiB"

  echo "== native stack the translated rustc needs for files.rs (KiB)"
  lo=64; hi=1048576
  while [ $((hi - lo)) -gt 64 ]; do
    mid=$(((lo + hi) / 2))
    # shellcheck disable=SC2086
    if (ulimit -s $mid && run - native rustc $D15 --sysroot /sysroot --crate-type staticlib -o /out/stack.a /src/tools/apps/files.rs) >/dev/null 2>&1
    then hi=$mid; else lo=$mid; fi
  done
  echo "files: $hi KiB"
}

size1() { # name, dependency line: one interpreter as a no_std static PIE for x86_64-unknown-none
  mkdir -p "$T/$1-size/src"
  cat > "$T/$1-size/Cargo.toml" <<EOF
[package]
name = "$1-size"
version = "0.1.0"
edition = "2024"
[dependencies]
$2
[profile.release]
panic = "abort"
codegen-units = 1
EOF
  cp "$HERE/$1_size.rs" "$T/$1-size/src/main.rs"
  for o in 1 3; do
    (cd "$T/$1-size" && CARGO_PROFILE_RELEASE_OPT_LEVEL=$o \
      RUSTFLAGS="-C code-model=small -C relocation-model=pie -C strip=debuginfo" \
      cargo +1.99.1 build --release -j 4 --target x86_64-unknown-none)
    f=$T/$1-size/target/x86_64-unknown-none/release/$1-size
    echo "$1 opt-level=$o: $(wc -c < "$f") bytes"; size "$f"; file "$f"
  done
}

guest_size() {
  rustup +1.99.1 target add x86_64-unknown-none
  size1 wasmi 'wasmi = { version = "=2.0.5", default-features = false, features = ["validate", "simd"] }'
  size1 wasmtime 'wasmtime = { version = "=50.0.2", default-features = false, features = ["runtime", "pulley"] }'
}

case ${1:-} in
  setup) setup ;;
  size) guest_size ;;
  translate) translate ;;
  measure) measure ;;
  *) sed -n '2,13p' "$0"; exit 2 ;;
esac
