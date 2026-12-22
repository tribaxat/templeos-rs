#!/bin/bash
# AD26.1: try unmodified upstream sources with wasi-sdk 34. Run in target/ad26-survey with the
# archives verified by ad26_survey.py. Each attempt leaves src-<name>.log with its exit status in the
# last line and, if it links, src-<name>.wasm. Arguments select attempts.
set -u
out=$PWD
sdk=/work/wasi-sdk-34.0-x86_64-linux
export CC="$sdk/bin/clang" AR="$sdk/bin/llvm-ar" RANLIB="$sdk/bin/llvm-ranlib"
emulated=(-D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_GETPID -D_WASI_EMULATED_MMAN)
libs=(-lwasi-emulated-signal -lwasi-emulated-process-clocks -lwasi-emulated-getpid -lwasi-emulated-mman)
sjlj=(-mllvm -wasm-enable-sjlj -mllvm -wasm-use-legacy-eh=false)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

unpack() { mkdir "$work/$name" && cd "$work/$name" && tar xf "$out/$1" && cd ./*/; }

# The upstream makefile alone, then with the emulation and setjmp options that wasi-sdk documents.
lua_plain() { unpack lua.tar.gz && make -C src lua CC="$CC" AR="$AR rcu" RANLIB="$RANLIB"; }
lua_sdk() {
    unpack lua.tar.gz && make -k -C src lua CC="$CC" AR="$AR rcu" RANLIB="$RANLIB" \
        MYCFLAGS="${emulated[*]} ${sjlj[*]}" MYLIBS="${libs[*]} -lsetjmp"
}
# An adapter: the sources stay unmodified and shim.c supplies the three calls that wasi-libc lacks.
lua_shim() {
    unpack lua.tar.gz && cd src &&
        "$CC" -O2 "${emulated[@]}" "${sjlj[@]}" -DL_tmpnam=20 $(ls *.c | grep -v '^luac.c$') \
            "$fixtures/shim.c" "${libs[@]}" -lsetjmp -o "$out/src-$name.wasm"
}
jq_src() {
    unpack jq.tar.gz &&
        CFLAGS="-O2 ${emulated[*]}" LIBS="${libs[*]}" ./configure --host=wasm32-wasi --disable-shared \
            --enable-static --disable-docs --with-oniguruma=builtin && make -j2 && cp jq "$out/src-$name.wasm"
}
sqlite() {
    mkdir "$work/$name" && cd "$work/$name" && python3 -I -m zipfile -e "$out/sql.zip" . && cd ./*/ &&
        "$CC" -O1 "${emulated[@]}" "$@" shell.c sqlite3.c "${libs[@]}" -o "$out/src-$name.wasm"
}
sqlite_plain() { sqlite; }
sqlite_nosystem() { sqlite -DSQLITE_NOHAVE_SYSTEM; } # an option of the upstream shell.c
curl() {
    unpack curl.tar.xz &&
        CFLAGS="-O2 ${emulated[*]}" LIBS="${libs[*]}" ./configure --host=wasm32-wasi --disable-shared \
            --without-ssl --without-libpsl --without-zlib --disable-threaded-resolver --disable-manual &&
        make -j2 && cp src/curl "$out/src-$name.wasm"
}
curl_p1() { curl; }
curl_p2() { CC="$CC --target=wasm32-wasip2" curl; } # Preview 2 has sockets
git_src() {
    unpack git.tar.xz && make git CC="$CC" AR="$AR" uname_S=WASI NO_OPENSSL=1 NO_CURL=1 NO_EXPAT=1 \
        NO_GETTEXT=1 NO_TCLTK=1 NO_PERL=1 NO_PYTHON=1 NO_PTHREADS=1 NO_MMAP=1 NO_ICONV=1 NO_REGEX=1 NO_RUST=1 \
        CFLAGS="-O1 ${emulated[*]}" EXTLIBS="${libs[*]}" && cp git "$out/src-$name.wasm"
}
busybox_src() {
    unpack busybox.tar.bz2 && make allnoconfig HOSTCC=gcc >/dev/null || return
    for applet in CAT ECHO GREP WC; do
        grep -v "CONFIG_$applet is not set" .config > "$work/config" && echo "CONFIG_$applet=y" >> "$work/config" &&
            cp "$work/config" .config || return
    done
    yes '' | make oldconfig HOSTCC=gcc >/dev/null &&
        make HOSTCC=gcc CC="$CC" AR="$AR" SKIP_STRIP=y EXTRA_CFLAGS="${emulated[*]}" EXTRA_LDLIBS="${libs[*]}" busybox &&
        cp busybox "$out/src-$name.wasm"
}

fixtures=$(realpath ../../tools/fixtures/ad26)
for name in ${*:-lua_plain lua_sdk lua_shim jq_src sqlite_plain sqlite_nosystem curl_p1 curl_p2 git_src busybox_src}; do
    (
        rm -f "$out/src-$name.wasm"
        "$name" > "$out/src-$name.log" 2>&1
        echo "exit $?" >> "$out/src-$name.log"
    ) &
done
wait
