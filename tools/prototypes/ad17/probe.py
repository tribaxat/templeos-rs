"""AD17 probe (docs/AD17-Route-Probe.md, docs/AD17-Linker.md), Windows side: check the images
the wasm-hosted compiler built, then run a QEMU test with every guest image linked by wild.wasm.

Usage: py -I tools/prototypes/ad17/probe.py check
       py -I tools/prototypes/ad17/probe.py [--native] TEST

check: copies Hello.ELF and Files.ELF from the templeos-build WSL distribution (probe.sh
leaves them in /work/probe) to target/ad17 and runs klib::elf::check_app on them.
TEST names a QEMU test of tools/scripts without `test_` and `.py` (ad7_loader, ad10_files,
ad15_agent...). It runs unchanged, except that each rustc call for x86_64-unknown-none on a
source of this repository runs compile.sh in WSL instead, with the test's own source, flags
and AD7_BAD: rustc.wasm and wild.wasm under Wasmtime. With --native, the test's own rustc
builds the crate as a staticlib on Windows (so `--extern tls` works) and only the link step
runs wild.wasm. Exit status is the test's.
"""
import importlib
import os
import shutil
import subprocess
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), '..', '..', '..'))
sys.path.insert(0, os.path.join(ROOT, 'tools', 'scripts'))
DISTRO = 'templeos-build'
OUT = os.path.join(ROOT, 'target', 'ad17')


def wsl_path(p):
    p = os.path.abspath(p).replace('\\', '/')
    return f'/mnt/{p[0].lower()}{p[2:]}'


def check():
    os.makedirs(OUT, exist_ok=True)
    cargo = shutil.which('cargo') or os.path.expanduser('~/.cargo/bin/cargo.exe')
    rustc = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc.exe')
    subprocess.run([cargo, 'build', '-q', '-p', 'klib'], check=True, cwd=ROOT)
    exe = os.path.join(OUT, 'check.exe')
    deps = os.path.join(ROOT, 'target', 'debug')
    subprocess.run([rustc, '--edition', '2024', '-O', os.path.join(ROOT, 'tools', 'prototypes', 'ad17', 'check.rs'),
                    '--extern', f'klib={deps}/libklib.rlib', '-L', f'{deps}/deps', '-o', exe], check=True)
    names = []
    for n in ('Hello.ELF', 'Files.ELF'):
        shutil.copyfile(rf'\\wsl.localhost\{DISTRO}\work\probe\{n}', os.path.join(OUT, n))
        names.append(os.path.join(OUT, n))
    return subprocess.run([exe, *names]).returncode


def run_test(name, native):
    import test_ad6_memory as ad6
    real = subprocess.run
    script = wsl_path(os.path.join(ROOT, 'tools', 'prototypes', 'ad17', 'compile.sh'))

    def run(cmd, *a, **kw):
        if not (isinstance(cmd, list) and cmd and cmd[0] == ad6.RUSTC and 'x86_64-unknown-none' in cmd):
            return real(cmd, *a, **kw)
        src = os.path.join(kw.get('cwd') or os.getcwd(), cmd[-1])
        if not os.path.abspath(src).startswith(ROOT + os.sep):  # build_server.py's host builds stay as they are
            return real(cmd, *a, **kw)
        out = cmd[cmd.index('-o') + 1]
        args = cmd[1:-1]
        wild = os.environ.get('WILD', '/work/probe/wild.cwasm')  # compile.sh's default
        how = f"{'rustc (staticlib)' if native else 'rustc.wasm'} and {wild}"
        print(f'ad17: {os.path.basename(out)} from {os.path.relpath(src, ROOT)} by {how}', flush=True)
        if native:  # the test's rustc without its -o and link arguments, as a staticlib
            keep, i = [], 0
            while i < len(args):
                if args[i] == '-o' or args[i + 1:i + 2] and args[i + 1].startswith('link-arg='):
                    i += 2
                    continue
                keep.append(args[i])
                i += 1
            src = out + '.a'
            done = real([cmd[0], *keep, '--crate-type', 'staticlib', '-o', src, cmd[-1]], cwd=kw.get('cwd'),
                        env=kw.get('env'), check=kw.get('check', False))
            if done.returncode:
                return done
        env = dict(kw.get('env') or os.environ)
        env['WSLENV'] = 'AD7_BAD/u:WILD/u'
        return real(['wsl', '-d', DISTRO, '--', 'sh', script, wsl_path(out), wsl_path(src), *args],
                    check=kw.get('check', False), env=env)

    subprocess.run = run
    return importlib.import_module('test_' + name).main()


if __name__ == '__main__':
    argv = sys.argv[1:]
    native = '--native' in argv
    argv = [a for a in argv if a != '--native']
    if argv == ['check'] and not native:
        sys.exit(check())
    if len(argv) == 1 and os.path.isfile(os.path.join(ROOT, 'tools', 'scripts', f'test_{argv[0]}.py')):
        sys.exit(run_test(argv[0], native))
    sys.exit(__doc__)
