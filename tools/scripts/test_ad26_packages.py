"""AD26.3, issue #598 (docs/AD18-Packages.md, "Module packages"): WASI modules installed, launched,
upgraded, returned to the previous version and removed as AD18 packages, with the project's files
kept, offline and without the compiler volume.

Usage: py -I tools/scripts/test_ad26_packages.py

1. Prepares the four offline tools of test_ad26_wasi.py from its pinned download cache and builds
   two versions of tools/fixtures/ad26/tool.c with wasi-sdk in WSL, then packs every package with
   tools/scripts/xfile.py, the refused ones included, into target/ad26pkg/packages.
2. Installs onto target/ad26pkg/disk.img (512 MiB) with compatibility boots, as
   test_ad7_services.py does.
3. Boots the modern profile twice on that disk with "-nic none" and no other drive, under
   TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"), with the supervisor
   tools/fixtures/ad26/pkg_sup.rs as the only image: phase `first`, then `again` after the restart.
Each boot needs its rows passing, the kernel's counts equal at its start and end, every process
ended, and no halt, panic or fault dump. Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, the WSL distribution of docs/AD17-SDK.md and
rustc with the x86_64-unknown-none target.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_ad17_wasi as ad17w  # noqa: E402
import test_ad26_wasi as ad26  # noqa: E402
import xfile  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = Path(ROOT, 'target', 'ad26pkg')
DISK = 'target/ad26pkg/disk.img'
PHASES = {'first': ['runtime', 'launch', 'refuse', 'upgrade', 'previous', 'export', 'tools'],
          'again': ['restart', 'remove']}
MEMORY = 256   # MiB: the interpreter, its copy of the module and up to 64 MiB of linear memory


def manifest(name, abi, version, image):
    return (f'name={name}\nabi={abi}\nversion={version}\nsize={len(image)}\n'
            f'crc={zlib.crc32(image):08x}\nmemory={MEMORY}\n').encode()


def packages():
    """Every package pkg_sup.rs includes, in OUT/packages."""
    ad26.OUT.mkdir(parents=True, exist_ok=True)
    ad26.tools()
    for v in (1, 2, 3):
        subprocess.run(['wsl', '-d', 'templeos-build', '--', '/work/wasi-sdk-34.0-x86_64-linux/bin/clang', '-Os',
                        f'-DVERSION={v}', '../../tools/fixtures/ad26/tool.c', '-o', f'tool{v}.wasm'],
                       cwd=OUT, check=True, timeout=90)
    ad17w.OUT = str(OUT)
    wasi = ad17w.build()
    out = OUT / 'packages'
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir()
    tool = {v: (OUT / f'tool{v}.wasm').read_bytes() for v in (1, 2, 3)}
    # wasi1 stands for the runtime of an older disk, which only its version tells apart.
    made = {'wasi1': xfile.binary('wasi', 1, wasi, 1024), 'wasi2': xfile.binary('wasi', 2, wasi, 1024),
            'later': xfile.binary('later', 1, tool[1], MEMORY, runtime=3)}
    for v in (1, 2):
        made[f'tool{v}'] = xfile.binary('tool', v, tool[v], MEMORY, runtime=2)
    for name, file in (('lua', 'lua'), ('js', 'quickjs'), ('jq', 'jq'), ('sql', 'sql')):
        made[name] = xfile.binary(name, 1, (ad26.OUT / f'{file}.wasm').read_bytes(), MEMORY, runtime=2)
    # Refused: each kind of image declared as the other, and a module under the ELF member's name.
    small = b'\x7fELF' + wasi[4:4096]
    made['wasm-as-elf'] = xfile.pack(manifest('tool', '1', 3, tool[3]), tool[3], None, [])
    made['elf-as-wasm'] = xfile.pack(manifest('tool', 'wasi 2', 3, small), small, None, [])
    text = manifest('tool', 'wasi 2', 3, tool[3])
    made['wasi-1'] = xfile.pack(manifest('tool', 'wasi 1', 3, tool[3]), tool[3], None, [])
    made['opens'] = xfile.pack(text + b'opens=lua\n', tool[3], None, [])
    named = xfile.pack(text, tool[3], None, [])[:-72].replace(b'member App.WASM ', b'member App.ELF ')
    made['named-elf'] = named + f'sha256 {xfile.hashlib.sha256(named).hexdigest()}\n'.encode()
    for name, data in made.items():
        (out / f'{name}.XFILE').write_bytes(data)
    (out / 'tool3.wasm').write_bytes(tool[3])
    (out / 'tool3.TXT').write_bytes(text)
    members = dict(xfile.unpack(made['tool1']))
    assert list(members) == ['App.TXT', 'App.WASM'] and members['App.WASM'] == tool[1]
    for what, call in (('a module named App.ELF', lambda: xfile.unpack(made['named-elf'])),
                       ('runtime 1', lambda: xfile.binary('tool', 1, tool[1], runtime=1)),
                       ('a module with endings', lambda: xfile.binary('tool', 1, tool[1], runtime=2, opens=['lua']))):
        try:
            call()
        except SystemExit:
            continue
        raise SystemExit(f'the host codec accepted {what}')
    return out


def supervisor(out):
    subprocess.run([ad6.RUSTC, *ad17w.FLAGS, '-C', 'opt-level=1', '-C', 'strip=debuginfo', '-o', str(OUT / 'Sup.ELF'),
                    os.path.join(ROOT, 'tools', 'fixtures', 'ad26', 'pkg_sup.rs')],
                   check=True, env=dict(os.environ, AD26_PACKAGES=out.as_posix()))


def image(phase):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = OUT / 'overlay'
    shutil.rmtree(over, ignore_errors=True)
    (over / 'Modern').mkdir(parents=True)
    shutil.copyfile(OUT / 'Sup.ELF', over / 'Modern/Sup.ELF')
    (over / 'Modern/Run.TXT').write_text(f'/Modern/Sup.ELF {phase}\n', newline='\n')
    path = OUT / 'TempleOS.IMG'
    path.write_bytes(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), str(over)]))
    return str(path)


def judge(log, rows):
    """The failures of one boot."""
    lines = log.splitlines()
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test ad26\.(\w+) (pass|fail)$', x) for x in lines) if m)
    fails = [f'ad26.{r}: {verdicts.get(r, "missing")}' for r in rows if verdicts.get(r) != 'pass']
    if 'proc 1: sup done' not in lines or 'modern: every process has ended' not in log:
        fails.append('the supervisor did not finish, or a process did not end')
    if any(x == 'halted' or x.startswith(('fault 0x', 'panic')) for x in lines):
        fails.append('the kernel halted, panicked or dumped a fault')
    counts = {m[1]: re.sub(r' heap \d+', '', m[2]) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    return fails


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    supervisor(packages())
    ad7.OUT, ad7.DISK = str(OUT), DISK
    ad7.install(base)
    fails = []
    for phase, rows in PHASES.items():
        log = run_kernel.run(keys=None, timeout=300, image=image(phase), boot_profile=b'modern', ready=('modern', 1),
                             qemu_args=f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
                                       '-device nvme,serial=ad26pkg,drive=nv0',
                             build_env={'KERNEL_NVME': 'qemu'})
        (OUT / f'{phase}.log').write_text(log, newline='\n')
        for x in log.splitlines():
            if re.match(r'(proc 1: (sup |test )|app (install|previous|export)|module refused)', x):
                print(f'  [{phase}]', x[:200])
        fails += [f'{phase}: {x}' for x in judge(log, rows)]
        if fails:
            break
    for f in fails:
        print('FAIL', f)
    print('test_ad26_packages:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
