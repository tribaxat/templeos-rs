#!/bin/bash
# Run in target/ad26 with the verified source archives.
set -eu
out=$PWD
src=$(realpath ../../tools/fixtures/ad26)
cc=/work/wasi-sdk-34.0-x86_64-linux/bin/clang
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
tar xf "$out/lua.tar.gz"
tar xf "$out/jq.tar.gz"
python3 -I -m zipfile -e "$out/sql.zip" .
flags=(-Os -Wl,--strip-all -D_WASI_EMULATED_SIGNAL -lwasi-emulated-signal)
cd lua-5.4.8/src
sed -i '/#include <setjmp.h>/d' ldo.c
sed -i 's/tmpfile()/((errno=ENOSYS), (FILE *)0)/' liolib.c
sed -i 's/tmpnam(b) == NULL/1/' loslib.c
# Wasmi lacks exception handling. A Lua throw terminates this command.
"$cc" "${flags[@]}" -DLUA_USE_C89 -D_WASI_EMULATED_PROCESS_CLOCKS -lwasi-emulated-process-clocks \
    '-DLUAI_THROW(L,c)=__builtin_trap()' '-DLUAI_TRY(L,c,a)={a}' -Dluai_jmpbuf=int \
    '-Dl_system(cmd)=(cmd ? (errno=ENOSYS,-1) : 0)' -DL_tmpnam=32 \
    $(ls *.c | grep -v '^luac.c$') -o "$out/lua.wasm"
cd "$work/jq-1.8.1"
echo '#define JQ_CONFIG "WASI without oniguruma or decnum"' > src/config_opts.inc
od -v -An -tu1 src/builtin.jq | awk '{for(i=1;i<=NF;i++) printf "%d,", $i}' > src/builtin.inc
"$cc" "${flags[@]}" -I. -Isrc -DHAVE_GETTIMEOFDAY -DHAVE_STRFTIME -DHAVE_GMTIME_R \
    -DHAVE_LOCALTIME_R -DHAVE_ALLOCA_H -DHAVE_MEMMEM -D_GNU_SOURCE -DIEEE_8087 -DHAVE_STRPTIME \
    $(ls src/*.c | grep -v inject_errors) -o "$out/jq.wasm"
cd "$work/sqlite-amalgamation-3500400"
"$cc" "${flags[@]}" -I. -DSQLITE_THREADSAFE=0 -DSQLITE_OMIT_LOAD_EXTENSION \
    -DSQLITE_OMIT_WAL -DSQLITE_TEMP_STORE=3 -DSQLITE_OMIT_DEPRECATED \
    sqlite3.c "$src/sql.c" -o "$out/sql.wasm"
