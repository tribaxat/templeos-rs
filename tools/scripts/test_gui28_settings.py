"""GUI28 settings store, issue #379 (docs/AD12-Shell.md#settings-store-gui28, decision I126), in
modern-profile boots of the debug kernel under QEMU on an NVMe disk image, at two scales, each
booted twice on the same drive C.

Usage: py -I tools/scripts/test_gui28_settings.py

1. Makes target/gui28settings/disk.img and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does, and keeps a copy that each scale starts
   from, so drive C has no Settings.TXT.
2. Builds the supervisor tools/fixtures/gui28/sup.rs and the probe tools/fixtures/gui28/probe.rs
   with rustc for x86_64-unknown-none (D15). Modern/Run.TXT lists the supervisor with the
   probe's size and CRC-32, which it installs as `probe`, then the probe plain and as `bad`
   (the culprit).
3. Boots the modern profile at the firmware's 1280x800 (scale 1) and with Display.TXT asking for
   1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host". The first boot runs
   the rows read, event, malformed, rights, confine and kept, which leaves the time offset at
   120; the second boot of the same disk runs reboot.
The first boot needs every row's `test gui28.<row> pass`, the kernel's start-up offset 0 and its
offset 120 after the last write, the culprit's grant and its write logged, and the supervisor's
writes logged; the second needs `test gui28.reboot pass` and the offset 120 read at start-up,
before the supervisor starts. Each boot needs a screen dump of the frame buffer's size with the
hash the kernel logged, taken right after the supervisor's `screen` line (finish_after), so the
taskbar clock cannot change between the two, and no halt, panic or fault dump.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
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
from test_display import fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui28settings')
DISK = 'target/gui28settings/disk.img'
IMAGES = [('G28Sup.ELF', 'tools/fixtures/gui28/sup.rs'), ('G28Probe.ELF', 'tools/fixtures/gui28/probe.rs')]
ROWS = ['read', 'event', 'malformed', 'rights', 'confine', 'kept']
CASES = [('1280x800 scale 1', None, (1280, 800)), ('1920x1080 scale 2', b'1920x1080\n', (1920, 1080))]
OFFSET = 'settings: utc offset {} minutes'


def build():
    """Both images; returns the probe's bytes."""
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src]
        subprocess.run(cmd, check=True, cwd=ROOT)
    return open(os.path.join(OUT, IMAGES[1][0]), 'rb').read()


def image(probe):
    """The boot image: the tree, the patches and /Modern with the images and Run.TXT."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    sup, p = (f'/Modern/{e}' for e, _ in IMAGES)
    run = [f'{sup} {len(probe)} {zlib.crc32(probe):08x}', p, f'{p} bad']
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(line + '\n' for line in run))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def common(log, shot, size):
    """The failures every boot is judged on: halts, faults and the screen dump."""
    lines = log.splitlines()
    fails = []
    if 'proc.deadlock' in log:
        fails.append('every process blocked')
    if any(x == 'halted' or x.startswith('fault 0x') or 'panic' in x for x in lines):
        fails.append('the kernel halted, panicked or dumped a fault')
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m:
        fails.append('no screen hash')
    elif not os.path.exists(shot):
        fails.append('no screen dump')
    else:
        w, h, px = ppm(shot)
        if (w, h) != size or f'{fnv(px):016x}' != m[-1]:
            fails.append(f'screen {w}x{h} hash {fnv(px):016x}, logged {size} {m[-1]}')
    return fails


def offsets(log):
    """The time offsets the kernel logged, in order."""
    return [int(x) for x in re.findall(r'^settings: utc offset (-?\d+) minutes\r?$', log, re.M)]


def judge(log, shot, size):
    """(failures, not_run) of the first boot."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 6 partitions mounted', 'proc 1: gui28 setup ok')
             if not any(need in x for x in lines)]
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test gui28\.(\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{row}: {verdicts.get(row, "missing")}' for row in ROWS if verdicts.get(row) != 'pass']
    # Start-up (0), the supervisor's 60 and 120, the culprit's 90, the supervisor's last 120.
    if offsets(log) != [0, 60, 120, 90, 120]:
        fails.append(f'offsets logged {offsets(log)}, expected [0, 60, 120, 90, 120]')
    culprit = re.search(r'^proc (\d+) start: image 2,', log, re.M)
    if not culprit or not re.search(rf'^proc {culprit[1]} granted settings_write\r?$', log, re.M) or \
            not re.search(rf'^settings: proc {culprit[1]} set utc_offset_minutes\r?$', log, re.M):
        fails.append('the culprit was not granted the right or did not write')
    if len(re.findall(r'^settings: proc 1 set utc_offset_minutes\r?$', log, re.M)) != 3:
        fails.append('the supervisor did not write three times: a repeated value must write nothing')
    return fails + common(log, shot, size), None


def judge_reboot(log, shot, size):
    """The failures of the second boot."""
    fails = []
    if not re.search(r'proc 1: test gui28\.reboot pass\r?$', log, re.M):
        fails.append('reboot: the supervisor did not read 120')
    start = log.find(OFFSET.format(120))
    sup = re.search(r'^proc 1 start:', log, re.M)
    if start < 0 or not sup or start > sup.start():
        fails.append('the kernel did not read the offset 120 at start-up')
    return fails + common(log, shot, size)


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    clean = os.path.join(OUT, 'installed.img')
    shutil.copyfile(os.path.join(ROOT, DISK), clean)
    img = image(build())
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=g28s0,drive=nv0'
    failed = False
    for name, display, size in CASES:
        shutil.copyfile(clean, os.path.join(ROOT, DISK))
        fails = []
        for boot, check in (('first', judge), ('reboot', judge_reboot)):
            tag = f'{size[0]}x{size[1]}-{boot}'
            shot = os.path.join(OUT, f'{tag}.ppm')
            if os.path.exists(shot):
                os.remove(shot)
            log = run_kernel.run(timeout=120, shot=shot, keys=None, ready=('modern', 1), image=img,
                                 boot_profile=b'modern\n', boot_display=display, finish_after='proc 1: screen')
            with open(os.path.join(OUT, f'serial-{tag}.log'), 'w', newline='\n') as f:
                f.write(log)
            if check is judge:
                got, not_run = judge(log, shot, size)
                if not_run:
                    print(f'not run: {not_run}')
                    return 2
            else:
                got = check(log, shot, size)
            for x in log.splitlines():
                if re.search(r'proc 1: (test gui28|gui28 |result)|^settings: |granted settings', x):
                    print(' ', x)
            fails += [f'{boot}: {f}' for f in got]
            if got:
                break   # the second boot depends on the first's value
        if fails:
            failed = True
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    print('test_gui28_settings:', 'FAIL' if failed else 'ok')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
