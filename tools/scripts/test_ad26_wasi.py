"""Run project programs in Term on a disposable offline WHPX drive."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, os.path.dirname(__file__))
import run_kernel
import test_ad7_services as ad7
import test_ad12_terminal as term
import test_ad17_wasi as compiler
from test_ad17_local import key, mon, wait
from tos_ref import ROOT

OUT = Path(ROOT, 'target', 'ad26')
DISK = 'target/ad26/disk.img'

SOURCES = {
    'lua.tar.gz': ('https://www.lua.org/ftp/lua-5.4.8.tar.gz',
                   '4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae'),
    'jq.tar.gz': ('https://github.com/jqlang/jq/releases/download/jq-1.8.1/jq-1.8.1.tar.gz',
                  '2be64e7129cecb11d5906290eba10af694fb9e3e7f9fc208a311dc33ca837eb0'),
    'sql.zip': ('https://sqlite.org/2025/sqlite-amalgamation-3500400.zip',
                '1d3049dd0f830a025a53105fc79fd2ab9431aea99e137809d064d8ee8356b032'),
    'quickjs.wasm': ('https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-wasi.wasm',
                     '2c218412cb8b17e46ee91bea7556ec38f5b9b6bd6312fddd3ceeed14aa71eaaa'),
}


def tools():
    for name, (url, digest) in SOURCES.items():
        path = OUT / name
        if '--fetch' in sys.argv and not path.exists():
            subprocess.run(['curl.exe', '-fsSL', url, '-o', path], check=True, timeout=120)
        if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise SystemExit(f'missing or stale {path}, verify the cache or prepare with --fetch')
    subprocess.run(['wsl', '-d', 'templeos-build', '--', 'bash', '../../tools/fixtures/ad26/build.sh'],
                   cwd=OUT, check=True, timeout=180)

C = r'''
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <wasi/api.h>

__attribute__((import_module("fixture"), import_name("unsupported")))
extern void unsupported(void);

// Compare a fresh interval after calibration against two later RTC edges.
static int next_second(__wasi_timestamp_t *wall) {
    for (int i = 0; i < 2000000; ++i) {
        __wasi_timestamp_t next;
        if (__wasi_clock_time_get(0, 1, &next)) return 0;
        if (next == *wall) continue;
        if (next < *wall || next - *wall != 1000000000) return 0;
        *wall = next;
        return 1;
    }
    return 0;
}

static int one_second(__wasi_timestamp_t start, __wasi_timestamp_t end) {
    return end > start && end - start >= 900000000 && end - start <= 1100000000;
}

int main(int argc, char **argv) {
    if (argc < 2) return 1;
    if (!strcmp(argv[1], "sources")) {
        unsigned char a[32], b[32];
        __wasi_timestamp_t t, u, wall;
        if (__wasi_random_get(a, sizeof a) || __wasi_random_get(b, sizeof b) ||
            !memcmp(a,b,sizeof a) || __wasi_clock_time_get(1,1,&t) ||
            __wasi_clock_time_get(0,1,&wall) || !wall ||
            !next_second(&wall) || __wasi_clock_time_get(1,1,&t) ||
            !next_second(&wall) || __wasi_clock_time_get(1,1,&u) ||
            one_second(t,t) || !one_second(t,u)) return 12;
        printf("monotonic delta %llu ns\n", (unsigned long long)(u-t));
        puts("guest sources ok");
        return 0;
    }
    if (!strcmp(argv[1], "line")) {
        // Keep stdin open. An exact first-buffer read must not wait for another line.
        unsigned char line[8] = {0};
        __wasi_iovec_t parts[] = {{line, 4}, {line + 4, 4}};
        size_t n;
        puts("ready for input");
        fflush(stdout);
        if (__wasi_fd_read(0, parts, 2, &n) || n != 4 || memcmp(line, "abc\n", 4)) return 10;
        parts[0].buf_len = 2;
        puts("first line read");
        fflush(stdout);
        if (__wasi_fd_read(0, parts, 2, &n) || n != 4 ||
            memcmp(line, "de", 2) || memcmp(line + 4, "f\n", 2)) return 11;
        puts("both lines read");
        return 17;
    }
    if (!strcmp(argv[1], "grow")) {
        __builtin_wasm_memory_grow(0, 1024);
        return 2;
    }
    if (!strcmp(argv[1], "missing")) unsupported();
    if (!strcmp(argv[1], "hold")) {
        FILE *f = fopen("result", "w");
        if (!f || fputs("unfinished", f) < 0 || fflush(f)) return 3;
        fprintf(stderr, "holding file\n");
        for (;;) {}
    }
    if (argc != 3 || strcmp(argv[2], "--then")) return 4;
    char buf[5] = {0};
    if (read(0, buf, 1) != 1 || read(0, buf + 1, 3) != 3 || strcmp(buf, "data")) return 5;
    FILE *f = fopen("result", "w");
    if (!f || fputs(buf, f) < 0 || fclose(f)) return 6;
    if (fopen("../other/mark", "r")) return 7;
    // Keep each terminal line in one message across the two independent streams.
    char line[64];
    int n = snprintf(line, sizeof line, "C %s %s\n", argv[1], buf);
    if (n < 0 || n >= sizeof line || write(1, line, n) != n) return 8;
    if (write(2, "outside refused\n", 16) != 16) return 9;
    return 0;
}
'''

RUST = r'''
fn main() {
    let arg = std::env::args().nth(1).unwrap();
    let data = std::fs::read_to_string("result").unwrap();
    println!("Rust {arg} {data}");
}
'''

# Embed the project files in the test supervisor. Only the regular installed
# applications run in the terminal. No volume or packaged application is changed.
SUP = r'''
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../tools/sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../tools/fixtures/session.rs"]
mod session;
use tos::*;
use session::{install, put};

fn main() -> u32 {
    let a: alloc::vec::Vec<_> = args().collect();
    let manifest = [&b"name=wasi\nabi=1\nversion=1\nsize="[..], a[4],
                    b"\ncrc=", a[5], b"\nmemory=1024\n"].concat();
    if project_create(b"Pkg") != 0 || project_create(b"demo") != 0 ||
        project_create(b"other") != 0 || !put(b"other/mark", b"private") ||
        !install(b"shell", 1, a[0], a[1]) || !install(b"Term", 2, a[2], a[3]) ||
        !put(b"Pkg/App.TXT", &manifest) || app_install(b"Pkg", 3) != 0 ||
        !put(b"demo/c.wasm", include_bytes!("c.wasm")) ||
        !put(b"demo/lua.wasm", include_bytes!("lua.wasm")) ||
        !put(b"demo/js.wasm", include_bytes!("quickjs.wasm")) ||
        !put(b"demo/jq.wasm", include_bytes!("jq.wasm")) ||
        !put(b"demo/sql.wasm", include_bytes!("sql.wasm")) ||
        !put(b"demo/test.lua", br#"print('Lua '..(6*7))"#) ||
        !put(b"demo/data.lua", br#"print('{"answer":42}')"#) ||
        !put(b"demo/test.js", br#"print('QuickJS ' + (7*7))"#) ||
        !put(b"demo/init", b"begin; create table t(x); insert into t values(42); commit;\n") ||
        !put(b"demo/check", b"select 'saved ' || sum(x) from t;\n") ||
        !put(b"demo/hold", b"begin; insert into t values(100); select 'pending ' || sum(x) from t;\nwith recursive loop(n) as (values(1) union all select n+1 from loop) select sum(n) from loop;\n") ||
        !put(b"demo/r.wasm", include_bytes!("r.wasm")) || !put(b"demo/input", b"data") {
        debug(b"ad26 setup failed");
        return 1;
    }
    debug(b"counts before");
    let mut h = [0; 4];
    if launch(&[&2u32.to_le_bytes()[..], b"Term\0log\0/\0"].concat(), 0, &mut h) != 0 {
        return 2;
    }
    close(h[1]);
    close(h[2]);
    debug(b"ready ad26");
    wait(h[0]);
    close(h[0]);
    debug(b"counts after");
    0
}
'''


def build():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, text in [('demo.c', C), ('demo.rs', RUST), ('sup.rs', SUP)]:
        (OUT / name).write_text(text, newline='\n')
    for cmd in [['/work/wasi-sdk-34.0-x86_64-linux/bin/clang', '-Os', 'demo.c', '-o', 'c.wasm'],
                ['/root/.cargo/bin/rustc', '--target', 'wasm32-wasip1', '-O', '-C', 'strip=symbols',
                 'demo.rs', '-o', 'r.wasm']]:
        subprocess.run(['wsl', '-d', 'templeos-build', '--', *cmd], cwd=OUT, check=True, timeout=90)
    compiler.OUT = term.OUT = str(OUT)
    compiler.build()
    term.IMAGES = [('Sup.ELF', str(OUT / 'sup.rs')), ('Shell.ELF', 'tools/apps/shell.rs'),
                   ('Term.ELF', 'tools/apps/term.rs')]
    term.build()
    term.IMAGES.append(('Wasi.ELF', None))
    return term.image()


def check_results(lines):
    prefix = 'proc 2: term '
    first = prefix + 'out /demo $ wasi run lua.wasm data.lua | wasi run jq.wasm .answer'
    if first not in lines:
        raise SystemExit('missing jq pipeline')
    actual = [line[len(prefix):] for line in lines[lines.index(first) + 1:]
              if line.startswith((prefix + 'out ', prefix + 'err '))]
    expected = [
        'out 42',
        'out /demo $ wasi run jq.wasm . <input',
        'err jq: parse error: Invalid numeric literal at EOF at line 1, column 4',
        'out /demo $ wasi run sql.wasm db <init',
        'out /demo $ wasi run sql.wasm db <check', 'out saved 42',
        'out /demo $ wasi run sql.wasm db <hold', 'out pending 142', 'out ^C',
        'out /demo $ wasi run sql.wasm db <check', 'out saved 42',
    ]
    if actual != expected:
        raise SystemExit(f'unexpected jq or SQLite transcript: {actual!r}')


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    tools()
    if '--fetch' in sys.argv:
        return
    image = build()
    base = '-accel whpx -cpu host'
    ad7.OUT, ad7.DISK = str(OUT), DISK
    ad7.install(base)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
                                  '-device nvme,serial=ad26,drive=nv0')
    shot = OUT / 'terminal.ppm'
    shot.unlink(missing_ok=True)

    def terminal(text):
        return wait('proc 2: term ' + text)

    keys = ''.join([
        terminal('shell started'), 'cd demo\n', 'wasi run c.wasm hello --then <input\n',
        terminal('out C hello data'), 'wasi run r.wasm first\n', terminal('out Rust first data'),
        'wasi run c.wasm missing\n', terminal('err wasirt: c: trap:'),
        'wasi run c.wasm grow\n', terminal('err wasirt: c: trap:'),
        'wasi run c.wasm hold\n', terminal('err holding file'), key('ctrl-c'), terminal('cancel'),
        '\x01', 'wasi run r.wasm again\n', terminal('out Rust again data'),
        'wasi run c.wasm line\n', terminal('out ready for input'), 'abc\n',
        terminal('out first line read'), 'def\n', terminal('out both lines read'), '\x01',
        'wasi run c.wasm sources\n', terminal('out guest sources ok'),
        'wasi run lua.wasm test.lua\n', terminal('out Lua 42'),
        'wasi run js.wasm test.js\n', terminal('out QuickJS 49'),
        term.typed('wasi run lua.wasm data.lua | wasi run jq.wasm .answer\n'), terminal('out 42'),
        'wasi run jq.wasm . <input\n', terminal('err jq: parse error'),
        'wasi run sql.wasm db <init\n', wait('proc 17 exit 0'),
        'wasi run sql.wasm db <check\n', terminal('out saved 42'),
        'wasi run sql.wasm db <hold\n', terminal('out pending 142'), key('ctrl-c'),
        wait('proc 19 cancelled'), '\x01', 'wasi run sql.wasm db <check\n', wait('proc 20 exit 0'),
        '\x01', mon('screendump ' + shot.as_posix()), '\x01', key('ctrl-q'),
    ])
    log = run_kernel.run(timeout=180, keys=keys, ready=('ad26', 1), image=image, boot_profile=b'modern')
    (OUT / 'serial.log').write_text(log, newline='\n')
    for line in log.splitlines():
        if any(k in line for k in ('term ', 'counts ', 'wasirt:', 'cancelled')):
            print(line)
    before = term.counts(log, 'before')
    if None in before or before != term.counts(log, 'after'):
        raise SystemExit('missing or unequal resource counts')
    # The supervisor, Term and shell are 1..3. Each command launches exactly one child.
    lines = log.splitlines()
    for pid, result in enumerate(('exit 0', 'exit 0', 'exit 125', 'exit 125', 'cancelled',
                                  'exit 0', 'exit 17', *(['exit 0'] * 5), 'exit 5',
                                  'exit 0', 'exit 0', 'cancelled', 'exit 0'), start=4):
        if f'proc {pid} {result}' not in lines:
            raise SystemExit(f'expected proc {pid} {result}')
    for marker in ('term err outside refused', 'term out C hello data', 'term out Rust first data',
                   'proc 6: wasirt: c: trap: call outside the recorded set: fixture::unsupported',
                   'proc 7: wasirt: c: trap: growth operation limited', 'term cancel',
                   'term out Rust again data', 'term out both lines read'):
        if marker not in log:
            raise SystemExit('missing ' + marker)
    for marker in ('out guest sources ok', 'out Lua 42', 'out QuickJS 49'):
        if 'proc 2: term ' + marker not in lines:
            raise SystemExit('missing ' + marker)
    check_results(lines)
    for wrong in ('out 42', 'out pending 142', 'out saved 42'):
        changed = lines.copy()
        changed[changed.index('proc 2: term ' + wrong)] += '0'
        try:
            check_results(changed)
        except SystemExit:
            continue
        raise SystemExit('accepted wrong result for ' + wrong)
    if not shot.exists() or 'panic' in log or 'fault 0x' in log:
        raise SystemExit('missing screenshot or guest failure')
    print('test_ad26_wasi: ok')


if __name__ == '__main__':
    main()
