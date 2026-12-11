"""T1 probe (docs/AD17-Route-Probe.md), Windows side: check the images the wasm-hosted
compiler built, then run a QEMU test with every guest image built by it.

Usage: py -I tools/prototypes/ad17/probe.py check
       py -I tools/prototypes/ad17/probe.py ad7|ad10

check: copies Hello.ELF and Files.ELF from the templeos-build WSL distribution (probe.sh
leaves them in /work/probe) to target/ad17 and runs klib::elf::check_app on them.
ad7, ad10: runs test_ad7_loader.py or test_ad10_files.py unchanged, except that each rustc
call for x86_64-unknown-none runs compile.sh in WSL instead (rustc.wasm and wild.wasm under
Wasmtime), with the test's own source, flags and AD7_BAD. Exit status is the test's.
"""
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


def run_test(which):
    import test_ad6_memory as ad6
    real = subprocess.run
    script = wsl_path(os.path.join(ROOT, 'tools', 'prototypes', 'ad17', 'compile.sh'))

    def run(cmd, *a, **kw):
        if not (isinstance(cmd, list) and cmd and cmd[0] == ad6.RUSTC and 'x86_64-unknown-none' in cmd):
            return real(cmd, *a, **kw)
        out = cmd[cmd.index('-o') + 1]
        src = os.path.join(kw.get('cwd') or os.getcwd(), cmd[-1])
        env = dict(kw.get('env') or os.environ)
        env['WSLENV'] = 'AD7_BAD/u'
        print(f'ad17: {os.path.basename(out)} from {os.path.relpath(src, ROOT)} by rustc.wasm', flush=True)
        return real(['wsl', '-d', DISTRO, '--', 'sh', script, wsl_path(out), wsl_path(src), *cmd[1:-1]],
                    check=kw.get('check', False), env=env)

    subprocess.run = run
    if which == 'ad7':
        import test_ad7_loader as t
    else:
        import test_ad10_files as t
    return t.main()


if __name__ == '__main__':
    arg = sys.argv[1] if len(sys.argv) > 1 else ''
    if arg == 'check':
        sys.exit(check())
    if arg in ('ad7', 'ad10'):
        sys.exit(run_test(arg))
    sys.exit(__doc__)
