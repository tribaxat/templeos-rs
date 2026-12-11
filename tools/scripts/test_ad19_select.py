"""The AD19 boot selector's QEMU runs (U3, #308; docs/AD19-Update.md "The selector"), image files only.

Usage: py -I tools/scripts/test_ad19_select.py

Every boot uses -accel whpx (TOS_QEMU_ARGS_BASE overrides) and every disk is a file under target/select/:
  1. install: a KERNEL_NVME=qemu kernel installs onto a blank 512 MiB disk (as test_install.py's step 2);
  2. boot: the KERNEL_NVME=qemu selector is BOOTX64.EFI of the run's ESP (bootindex=0), the installed disk
     is QEMU's NVMe without a boot index. The selector finds that disk in test mode, verifies slot A and
     starts slot A's kernel with LoadImage from memory; the child's device handle is the run's ESP, so the
     kernel reads Test.HC from it and runs Test.HC, with slot A's image from the hand-over (U4, #309), not
     the ESP's TEMPLEOS.IMG. The record is valid, so nothing is
     written: the image's SHA-256 is unchanged;
  3. no record: both record copies zeroed; the selector boots A and writes copy 0 (A active and confirmed
     with A's stamp), which check_install.py reads;
  4. another layout: the same zeroed-record disk with slot B's partition given the data type (GPT CRCs
     recomputed); the selector finds no disk with the layout, opens the menu and writes nothing;
  5. read-only build: a selector built without KERNEL_NVME on the zeroed-record disk never searches,
     opens the menu and writes nothing;
  6. full slot: slot A rewritten on the host with the run's kernel padded to 15 MiB and a 112 MiB image,
     and record copy 1 vouching for its stamp; the selector verifies the full slot and logs the time.
Exits 1 on the first failed oracle.
"""
import os
import re
import shutil
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import test_install   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
DIR = os.path.join(ROOT, 'target/select')
DISK = 'target/select/disk.img'
WORK = 'target/select/work.img'
CHECK = test_install.CHECK
BLK = 512
DATA_TYPE = bytes.fromhex('dcae24e15868064196d95db68fafdb4c')
TEST = 'RawPrint(500,"select test ran\\n");\n'


def env(nvme='qemu'):
    os.environ.pop('KERNEL_NVME', None)
    if nvme:
        os.environ['KERNEL_NVME'] = nvme


def select_boot(img, timeout=120):
    """Boots the selector from the run's ESP with `img` as QEMU's NVMe disk, without a boot index."""
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={img},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=sel0,drive=nv0')
    path = os.path.join(DIR, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(TEST)
    return run_kernel.run(timeout=timeout, test=path, keys=None, selector=True)


def check_out(*args):
    return subprocess.run(CHECK + list(args), check=True, capture_output=True, text=True).stdout


def copy(src, dst):
    shutil.copyfile(os.path.join(ROOT, src), os.path.join(ROOT, dst))


def retype_slot_b(img):
    """Gives slot B's entry the data partition's type in both arrays and reseals both headers."""
    with open(os.path.join(ROOT, img), 'r+b') as f:
        last = os.path.getsize(os.path.join(ROOT, img)) // BLK - 1
        for hdr_lba in (1, last):
            f.seek(hdr_lba * BLK)
            h = bytearray(f.read(BLK))
            array_lba, count, size = struct.unpack_from('<QII', h, 72)
            f.seek(array_lba * BLK)
            arr = bytearray(f.read(count * size))
            arr[3 * size:3 * size + 16] = DATA_TYPE
            f.seek(array_lba * BLK)
            f.write(arr)
            struct.pack_into('<I', h, 88, zlib.crc32(arr))
            struct.pack_into('<I', h, 16, 0)
            struct.pack_into('<I', h, 16, zlib.crc32(bytes(h[:92])))
            f.seek(hdr_lba * BLK)
            f.write(h)


def no_write(img, log, before, *lines):
    test_install.need(log, *lines)
    test_install.unchanged(img, before)
    if 'select test ran' in log:
        raise SystemExit('a kernel was started')


if __name__ == '__main__':
    os.makedirs(DIR, exist_ok=True)
    os.makedirs(test_install.DIR, exist_ok=True)   # source_boot writes its Test.HC there
    os.environ.pop('KERNEL_INSTALL_FAULT', None)

    env()
    test_install.blank(DISK, '512M')
    log = test_install.source_boot(DISK)
    test_install.need(log, 'install: done', 'r=1')
    src = test_install.last_run()
    efi, img = os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')
    subprocess.run(CHECK + ['check', DISK, efi, img], check=True)

    copy(DISK, WORK)
    before = test_install.sha(WORK)
    log = select_boot(WORK)
    test_install.need(log, 'select: started, a KERNEL_NVME=qemu build', 'select: any key opens the menu',
                      'select: test mode: a QEMU NVMe disk with the layout', 'select: slot A verifies',
                      "its device is the selector's ESP", 'select: starting slot A', 'hand-over: slot A, stamp',
                      'select test ran')
    test_install.unchanged(WORK, before)
    print('ok   ' + re.search(r'select: decided in .*', log).group(0))

    for c in ('0', '1'):
        subprocess.run(CHECK + ['write-record', WORK, c, 'zero'], check=True)
    zeroed = test_install.sha(WORK)
    copy(WORK, 'target/select/zeroed.img')
    log = select_boot(WORK)
    test_install.need(log, 'select: slot A verifies', 'select: starting slot A', 'select test ran')
    out = check_out('record', WORK)
    print(out.strip())
    if not re.search(r"copy 0: \{'seq': 1, 'active': 0, 'trial': 255, 'tries': 0, 'confirmed': 1", out) \
            or 'winner: copy 0' not in out:
        raise SystemExit('the selector did not write record copy 0 naming A')
    print('ok   no record: the selector booted A and wrote copy 0')

    copy('target/select/zeroed.img', WORK)
    retype_slot_b(WORK)
    before = test_install.sha(WORK)
    log = select_boot(WORK, timeout=40)
    no_write(WORK, log, before, 'select: no disk has the layout', 'select: menu: no disk to boot from')

    env(None)
    copy('target/select/zeroed.img', WORK)
    log = select_boot(WORK, timeout=40)
    no_write(WORK, log, zeroed, 'select: started, a build that never writes',
             "select: the selector's own disk does not have the layout", 'select: menu: no disk to boot from')

    env()
    copy(DISK, WORK)
    kernel15 = os.path.join(DIR, 'kernel15.efi')
    image112 = os.path.join(DIR, 'image112.bin')
    with open(efi, 'rb') as f, open(kernel15, 'wb') as k:
        k.write(f.read().ljust(15 << 20, b'\0'))
    with open(img, 'rb') as f, open(image112, 'wb') as i:
        i.write(f.read().ljust(112 << 20, b'\0')[:112 << 20])
    subprocess.run(CHECK + ['write-slot', WORK, 'a', kernel15, image112], check=True)
    subprocess.run(CHECK + ['write-record', WORK, '1', 'stamp_a=slot'], check=True)
    log = select_boot(WORK)
    full = (15 << 20) + (112 << 20)
    test_install.need(log, 'select: slot A verifies')
    m = re.search(r'select: slot A verifies, (\d+) bytes', log)
    if not m or int(m.group(1)) < full:
        raise SystemExit(f'slot A is not full: {m and m.group(0)}')
    print(f'ok   full slot, {m.group(1)} bytes: ' + re.search(r'select: decided in .*', log).group(0))
    print('ok   ' + ('the padded kernel started' if 'select test ran' in log else
                     'the padded kernel did not run Test.HC: ' +
                     ''.join(re.findall(r'select: menu: .*', log)[:1])))
    print('selector runs ok')
