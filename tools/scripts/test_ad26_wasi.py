"""Run trusted wasi-sdk C and Rust Preview 1 fixtures in Term on a disposable WHPX drive."""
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

C = r'''
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <wasi/api.h>

__attribute__((import_module("fixture"), import_name("unsupported")))
extern void unsupported(void);

int main(int argc, char **argv) {
    if (argc < 2) return 1;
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

# Embed the two small binaries in the test supervisor. Only the regular installed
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


def main():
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
        mon('screendump ' + shot.as_posix()), '\x01', key('ctrl-q'),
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
                                  'exit 0', 'exit 17'), start=4):
        if f'proc {pid} {result}' not in lines:
            raise SystemExit(f'expected proc {pid} {result}')
    for marker in ('term err outside refused', 'term out C hello data', 'term out Rust first data',
                   'proc 6: wasirt: c: trap: call outside the recorded set: fixture::unsupported',
                   'proc 7: wasirt: c: trap: growth operation limited', 'term cancel',
                   'term out Rust again data', 'term out both lines read'):
        if marker not in log:
            raise SystemExit('missing ' + marker)
    if not shot.exists() or 'panic' in log or 'fault 0x' in log:
        raise SystemExit('missing screenshot or guest failure')
    print('test_ad26_wasi: ok')


if __name__ == '__main__':
    main()
