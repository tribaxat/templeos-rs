"""The AD16 workspace confinement, issue #58 (docs/AD16-Policy.md, decision I75), in one
modern-profile boot of the debug kernel under QEMU on an NVMe disk image.

Usage: py -I tools/scripts/test_ad16_policy.py

1. Makes target/ad16policy/disk.img (256 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does.
2. Builds the supervisor tools/fixtures/ad16/sup.rs and the probe tools/fixtures/ad16/probe.rs
   with rustc for x86_64-unknown-none (D15). Modern/Run.TXT lists them in that order, the
   supervisor with the probe's size and CRC-32, which it installs as `probe`.
3. Boots the modern profile under TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"). The
   supervisor makes the projects `ws` and `other` and a top-level stand-in key, and runs the rows
   of the contract's scenario with the probe confined to `ws`.
The test needs every row's `test ad16.<row> pass`, the supervisor's set-up and end, at most
65,536 bytes queued while the probe floods its output, the kernel's counts equal at the start and
the end with no file, handle, channel or queued byte left, and no halt or fault dump.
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
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad16policy')
DISK = 'target/ad16policy/disk.img'
IMAGES = [('Ad16Sup.ELF', 'tools/fixtures/ad16/sup.rs'), ('Probe.ELF', 'tools/fixtures/ad16/probe.rs')]
ROWS = ['ad16.files', 'ad16.flags', 'ad16.confine', 'ad16.inherit', 'ad16.readonly', 'ad16.cancel', 'ad16.flood', 'ad16.quota']
# One stream queues at most 16 messages of 4 KiB (klib::chan).
QUEUED_MAX = 16 * 4096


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
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{IMAGES[0][0]} {len(probe)} {zlib.crc32(probe):08x}\n/Modern/{IMAGES[1][0]}\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, probe):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad16p0,drive=nv0'
    return run_kernel.run(keys=None, timeout=300, image=image(probe), boot_profile=b'modern',
                          ready=('modern', 1))


def judge(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 6 partitions mounted', 'proc 1: ad16 setup ok',
                                             'proc 1: ad16 done', 'modern: every process has ended')
             if not any(need in x for x in lines)]
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test (ad16\.\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{row}: {verdicts.get(row, "missing")}' for row in ROWS if verdicts.get(row) != 'pass']
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    queued = re.search(r'queued (\d+)$', counts.get('flood', ''))
    if not queued or int(queued.group(1)) > QUEUED_MAX:
        fails.append(f'counts while flooding: {counts.get("flood")}')
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    if any(x == 'halted' or x.startswith('fault 0x') for x in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    probe = build()
    log = boot(base, probe)
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    for x in log.splitlines():
        if re.search(r'proc \d+: (test ad16|probe |ad16 )|modern counts', x):
            print(' ', x)
    for f in fails:
        print('FAIL', f)
    print('test_ad16_policy:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
