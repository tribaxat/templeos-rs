"""The AD17 runtime in the guest, issue #323 step T6 (docs/AD17-WASI.md, decision I105), and the
local `build` command of step T7, issue #324 (docs/AD17-Build.md, I108), in one modern-profile
boot of the debug kernel under QEMU, with drive C and the SDK volume as two namespaces of QEMU's
NVMe controller.

Usage: py -I tools/scripts/test_ad17_wasi.py [SDK image]

The SDK image defaults to target/sdk/sdk.img, built by T5's commands (docs/AD17-SDK.md) from a
stage that holds this checkout's tools/sdk/tos.rs; without it the test is "not run" (exit 2).
1. Makes target/ad17wasi/disk.img (256 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does.
2. Builds the wasirt crate for x86_64-unknown-none with cargo and links the runtime
   tools/apps/wasi.rs against it with plain rustc (D15, I105), the supervisor
   tools/fixtures/ad17/sup.rs and tools/apps/build.rs. Modern/Run.TXT lists the supervisor with
   the sizes and CRC-32 of the runtime and of `build`, which it installs as `wasi` and `build`.
3. Boots the modern profile under TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host") with the
   SDK image attached read-only as namespace 2. The supervisor runs the rows of the scenario
   with the runtime confined to the project `ws`, without LAUNCH_NET, then `build` confined to
   the project `app`: a compile error, the fix, its install and run, and a cancel.
The test needs every row's `test ad17.<row> pass`, the runtime's notes for both modules of both
builds, the supervisor's set-up and end, the kernel's counts equal at the start and the end, and
no halt or fault dump. It prints the guest build times. Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import os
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
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad17wasi')
DISK = 'target/ad17wasi/disk.img'
GUEST = os.path.join(ROOT, 'target', 'x86_64-unknown-none', 'release')
ROWS = ['ad17.hello', 'ad17.files', 'ad17.confine', 'ad17.unrecorded', 'ad17.trace', 'ad17.sdkpath',
        'ad17.builderr', 'ad17.build', 'ad17.buildcancel']
FLAGS = ['--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
         '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
         '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie']


def build():
    """Both images; returns the runtime's bytes."""
    subprocess.run([run_kernel.cargo(), 'build', '-p', 'wasirt', '--release', '--target', 'x86_64-unknown-none'],
                   cwd=ROOT, check=True)
    deps = [os.path.join(GUEST, 'build', pkg, h, 'out') for pkg in os.listdir(os.path.join(GUEST, 'build'))
            for h in os.listdir(os.path.join(GUEST, 'build', pkg))]
    runtime = os.path.join(OUT, 'Wasi.ELF')
    subprocess.run([ad6.RUSTC, *FLAGS, '-C', 'opt-level=3', '-C', 'strip=symbols', '--cfg', 'tos_heap',
                    '--extern', 'wasirt=' + os.path.join(GUEST, 'libwasirt.rlib'),
                    *[a for d in deps for a in ('-L', 'dependency=' + d)],
                    '-o', runtime, os.path.join(ROOT, 'tools', 'apps', 'wasi.rs')], check=True)
    for elf, src in (('Ad17Sup.ELF', 'fixtures/ad17/sup.rs'), ('Build.ELF', 'apps/build.rs')):
        subprocess.run([ad6.RUSTC, *FLAGS, '-C', 'opt-level=1', '-C', 'strip=debuginfo',
                        '-o', os.path.join(OUT, elf), os.path.join(ROOT, 'tools', src)], check=True)
    data = open(runtime, 'rb').read()
    if len(data) > 4 << 20:
        raise SystemExit(f'Wasi.ELF is {len(data)} bytes, over the 4 MiB install bound')
    return data


def image(runtime):
    """The boot image: the tree, the patches and /Modern with the images and Run.TXT."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ('Ad17Sup.ELF', 'Wasi.ELF', 'Build.ELF'):
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        tool = open(os.path.join(OUT, 'Build.ELF'), 'rb').read()
        f.write(f'/Modern/Ad17Sup.ELF {len(runtime)} {zlib.crc32(runtime):08x} {len(tool)} {zlib.crc32(tool):08x}\n'
                '/Modern/Wasi.ELF\n/Modern/Build.ELF\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, runtime, sdk):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5', 'KERNEL_NET'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (
        f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
        f'-drive file={sdk},format=raw,if=none,id=sdk,readonly=on '
        '-device nvme,serial=ad17w0,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    return run_kernel.run(keys=None, timeout=3600, image=image(runtime), boot_profile=b'modern',
                          ready=('modern', 1))


def judge(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('proc 1: ad17 setup ok', 'proc 1: ad17 done',
                                             'modern: every process has ended')
             if not any(need in x for x in lines)]
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test (ad17\.\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{row}: {verdicts.get(row, "missing")}' for row in ROWS if verdicts.get(row) != 'pass']
    notes = [x for x in lines if re.search(r'proc \d+: wasirt: (rustc|wild): exit 0 after \d+ s$', x)]
    if len(notes) < 4:
        fails.append(f'expected exit 0 of rustc and wild for both builds, got {notes}')
    if not any(re.search(r'proc \d+: wasirt: other/x\.rs: E_RIGHTS$', x) for x in lines):
        fails.append('missing: the runtime note of E_RIGHTS outside the workspace')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    if any(x == 'halted' or x.startswith('fault 0x') for x in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def main():
    sdk = sys.argv[1] if len(sys.argv) > 1 else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        print(f'not run: no SDK image {sdk} (docs/AD17-SDK.md, "Commands")')
        return 2
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    runtime = build()
    log = boot(base, runtime, sdk)
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    for x in log.splitlines():
        if re.search(r'proc \d+: (test ad17|ad17 (build|time|setup|done|cancel)|wasirt: )|modern counts|nvme: ns2', x):
            print(' ', x)
    for f in fails:
        print('FAIL', f)
    print('test_ad17_wasi:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
