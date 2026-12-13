"""The AD19 selector's recovery menu (U7, #312; docs/AD19-Update.md "The menu"), by injected keys, image files only.

Usage: py -I tools/scripts/test_ad19_menu.py

Every boot uses -accel whpx -cpu host (TOS_QEMU_ARGS_BASE overrides) and every disk is a copy under target/ad19menu/.
The profile cases boot the installed NVMe alone. Other cases use the run's ESP (as test_ad19_select.py).
Keys go in with QEMU's sendkey once the log holds `select: any key opens the menu`, and again once the menu has
printed its key line. Compatibility boots from the run's ESP run Test.HC and halt.
Set-up: a KERNEL_NVME=qemu kernel installs onto a blank 512 MiB disk; on the host, check_install.py writes slot B
with the same kernel and image under a manifest of version u7-menu, and a record with A active and A and B
confirmed (B is the confirmed previous slot). That is base.img.
  b        a key opens the menu, which lists A active and B confirmed with versions; `b` boots B and the record
           makes B active (trial none, A and B confirmed)
  c, e     fresh installations with the opposite default and B pending. Boot Adam or Eve on A without changing
           Profile.TXT or the boot-state partition. The next unattended boot tries B with the saved default.
  none     both slot headers zeroed: without a key the menu says no slot can be booted, `a` is refused, nothing
           is booted and the image keeps its SHA-256
  unvouched the record's stamp of A changed to 1: a key opens the menu, `c` is refused (slot A is not confirmed and
           vouched), nothing is booted and the image keeps its SHA-256 (#340)
  badkernel slot B rewritten with bytes that are not an EFI image under a matching manifest and vouched: `b`
           fails in LoadImage, the selector gives back its three page allocations, writes the record back with A
           active and the menu returns (#408, #416); `r` ends the boot, and the next boot, without a key, runs A
  startfail slot B holds a minimal EFI application that returns EFI_LOAD_ERROR: `b` loads it, StartImage fails,
           the pages and the record go back as above, and `a` then boots A from the same menu (#416)
  norecord both record copies zeroed: without a key the selector boots A and writes copy 0 (A active, sequence 1)
The menu, no-slot screen and one-boot confirmations are saved as menu.ppm, none.ppm, Adam.ppm and Eve.ppm.
Exits 1 on the first failed oracle.
"""
import hashlib
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install as ci   # noqa: E402
import run_kernel   # noqa: E402
import test_ad11_windows as ad11   # noqa: E402
import test_install   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad19menu')
BASE, DISK = 'target/ad19menu/base.img', 'target/ad19menu/disk.img'
CHECK = test_install.CHECK
TEST = 'RawPrint(500,"menu test ran\\n");\n'
OPENS = '\x05select: any key opens the menu\n'
KEYLINE = '\x05select: menu: [r] Restart\n'


def shot(name):
    return f'\x02screendump target/ad19menu/{name}.ppm\n'


def boot(keys=None, installed=False, timeout=120):
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=menu0,drive=nv0')
    path = os.path.join(OUT, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(TEST)
    log = run_kernel.run(timeout=timeout, test=None if installed else path, keys=keys, ready=('select', 0),
                         esp=not installed, selector=not installed)
    if installed:
        test_install.no_esp()
    boot.n += 1
    with open(os.path.join(OUT, f'boot{boot.n:02}.log'), 'w', newline='\n') as f:
        f.write(log)
    for x in log.splitlines():
        if x.startswith(('select: menu', 'select: starting', 'boot profile', 'hand-over')):
            print('    ', x)
    return log


boot.n = 0


def started(log, letter):
    """The selector started slot `letter`, and not as a trial."""
    lines = [x.strip() for x in log.splitlines() if x.startswith('select: starting')]
    if lines != [f'select: starting slot {letter}']:
        raise SystemExit(f'started: want slot {letter}, got {lines}')
    print(f'ok   select: starting slot {letter}')


def tool(*args):
    out = subprocess.run(CHECK + list(args), check=True, capture_output=True, text=True).stdout
    print('    ', out.strip())


def fresh(name):
    print(f'== {name}')
    shutil.copyfile(os.path.join(ROOT, BASE), os.path.join(ROOT, DISK))


def record():
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        copies = [ci.read_blocks(f, ci.STATE_START + c, 1) for c in ci.COPY_AT]
    w, r, nxt, _ = ci.winner(copies)
    return w, r, nxt


def expect(**want):
    w, r, _ = record()
    got = {k: r[k] for k in want} if r else None
    print(f'     record copy {w}: {r}')
    if got != want:
        raise SystemExit(f'record: want {want}, got {got}')


def state_sha():
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        return hashlib.sha256(ci.read_blocks(f, ci.STATE_START, ci.STATE_BLKS)).hexdigest()


def efi_failing():
    """A minimal PE32+ EFI application that returns EFI_LOAD_ERROR at once: LoadImage takes it, StartImage fails."""
    code = b'\x48\xb8' + struct.pack('<Q', 0x8000000000000001) + b'\xc3'   # mov rax, EFI_LOAD_ERROR; ret
    coff = struct.pack('<HHIIIHH', 0x8664, 1, 0, 0, 0, 240, 0x22)
    opt = struct.pack('<HBBIIIIIQIIHHHHHHIIIIHHQQQQII', 0x20B, 0, 0, 0x200, 0, 0, 0x1000, 0x1000, 0x140000000,
                      0x1000, 0x200, 0, 0, 0, 0, 0, 0, 0, 0x2000, 0x200, 0, 10, 0, 0x100000, 0x1000, 0x100000,
                      0x1000, 0, 16) + bytes(128)
    sect = struct.pack('<8sIIIIIIHHI', b'.text', len(code), 0x1000, 0x200, 0x200, 0, 0, 0, 0, 0x60000020)
    head = b'MZ' + bytes(58) + struct.pack('<I', 64) + b'PE\0\0' + coff + opt + sect
    return head.ljust(0x200, b'\0') + code.ljust(0x200, b'\0')


def bad_slot(kernel, img):
    """Slot B holds `kernel` and the installed image under a matching manifest, confirmed and vouched."""
    bad, bad_man = os.path.join(OUT, 'BAD.EFI'), os.path.join(OUT, 'BAD.MAN')
    with open(bad, 'wb') as k, open(img, 'rb') as i, open(bad_man, 'wb') as m:
        k.write(kernel)
        m.write(ci.manifest(kernel, i.read(), b'u7-bad'))
    tool('write-slot', DISK, 'b', bad, img, bad_man, os.path.join(OUT, 'B.SIG'))
    tool('write-record', DISK, str(record()[2]), 'confirmed=3', 'stamp_b=slot')


def check_profile(expected):
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        actual = ci.fat_read(f, ci.ESP_START)([b'PROFILE TXT'])
    if actual != expected:
        raise SystemExit(f'installed PROFILE.TXT: want {expected!r}, got {actual!r}')


def override(image, key, name, default, selected):
    print(f'== {key}: {selected} over {default}')
    saved = (default + '\n').encode()
    test_install.blank(DISK, '512M')
    test_install.need(test_install.source_boot(DISK, image=image, boot_profile=b'compatibility\n',
                                               install_profile=saved), 'install: done', 'r=1')
    kernel = os.path.join(test_install.last_run(), 'esp/EFI/BOOT/BOOTX64.EFI')
    tool('write-slot', DISK, 'b', kernel, image)
    tool('write-record', DISK, str(record()[2]), 'trial=1', 'tries=2', 'confirmed=1', 'stamp_b=slot')
    check_profile(saved)
    before = state_sha()
    ready = {'compatibility': 'Adam serves', 'modern': 'proc 1: ready windows'}
    confirmation = f'select: menu: slot A with {name}, this boot only'
    keys = OPENS + 'm' + KEYLINE + key + f'\x05{confirmation}\n' + shot(name)
    log = boot(keys + f'\x05{ready[selected]}\n\x02quit\n', installed=True)
    test_install.need(log, 'select: menu: slot B trial, 2 tries left', '[c] Adam  [e] Eve',
                      confirmation, 'hand-over: slot A,',
                      f'boot profile: {selected}', ready[selected])
    started(log, 'A')
    check_profile(saved)
    if state_sha() != before:
        raise SystemExit(f'{key}: the boot-state partition changed')
    print('     PROFILE.TXT and boot-state partition unchanged')
    log = boot(f'\x05{ready[default]}\n\x02quit\n', installed=True)
    test_install.need(log, 'select: starting slot B as a trial', 'hand-over: slot B as a trial',
                      f'boot profile: {default}', ready[default])
    if default == 'modern':
        expect(active=0, trial=1, tries=1, confirmed=1)
    else:
        expect(active=1, trial=0xFF, tries=0, confirmed=3)


def main():
    os.makedirs(OUT, exist_ok=True)
    confirmations = ('Adam', 'Eve')
    for name in confirmations:
        Path(OUT, f'{name}.ppm').unlink(missing_ok=True)
    os.makedirs(test_install.DIR, exist_ok=True)   # source_boot writes its Test.HC there
    for k in ('KERNEL_INSTALL_FAULT', 'KERNEL_UPDATE_FAULT', 'KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ.setdefault('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')

    print('== base')
    test_install.blank(BASE, '512M')
    test_install.need(test_install.source_boot(BASE), 'install: done', 'r=1')
    src = test_install.last_run()
    efi, img = os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')
    man, sig = os.path.join(OUT, 'B.MAN'), os.path.join(OUT, 'B.SIG')
    with open(efi, 'rb') as k, open(img, 'rb') as i, open(man, 'wb') as m:
        m.write(ci.manifest(k.read(), i.read(), b'u7-menu'))
    open(sig, 'wb').close()
    shutil.copyfile(os.path.join(ROOT, BASE), os.path.join(ROOT, DISK))
    tool('write-slot', DISK, 'b', efi, img, man, sig)
    tool('write-record', DISK, str(record()[2]), 'confirmed=3', 'stamp_b=slot')
    expect(active=0, trial=0xFF, confirmed=3)
    shutil.copyfile(os.path.join(ROOT, DISK), os.path.join(ROOT, BASE))

    fresh('b')
    log = boot(OPENS + 'm' + KEYLINE + shot('menu') + 'b')
    test_install.need(log, 'select: menu: a key was pressed', 'select: menu: slot A active, version installed, verifies',
                      'select: menu: slot B confirmed, version u7-menu, verifies', 'hand-over: slot B,',
                      'menu test ran')
    started(log, 'B')
    expect(active=1, trial=0xFF, tries=0, confirmed=3)

    ad11.build()
    image = ad11.image()
    override(image, 'c', 'Adam', 'modern', 'compatibility')
    override(image, 'e', 'Eve', 'compatibility', 'modern')

    fresh('none')
    tool('write-slot', DISK, 'a', 'zero')
    tool('write-slot', DISK, 'b', 'zero')
    before = test_install.sha(DISK)
    log = boot(KEYLINE + shot('none') + 'a', timeout=40)
    test_install.need(log, 'select: menu: no slot can be booted', 'select: menu: slot A cannot be booted')
    if 'select: starting' in log or 'hand-over:' in log:
        raise SystemExit('none: a slot was started')
    test_install.unchanged(DISK, before)

    fresh('unvouched')
    tool('write-record', DISK, str(record()[2]), 'stamp_a=1')
    before = test_install.sha(DISK)
    log = boot(OPENS + 'm' + KEYLINE + 'c', timeout=40)
    test_install.need(log, 'select: menu: slot A is not confirmed and vouched')
    if 'select: starting' in log or 'hand-over:' in log:
        raise SystemExit('unvouched: a slot was started')
    test_install.unchanged(DISK, before)

    fresh('badkernel')
    bad_slot(b'not an EFI image\n' * 256, img)
    log = boot(OPENS + 'm' + KEYLINE + 'b' + KEYLINE + 'r')
    test_install.need(log, 'select: menu: slot B confirmed, version u7-bad, verifies',
                      'select: gave back 3 of 3 page allocations',
                      'select: menu: the firmware does not load the kernel', 'select: menu: the record was written back')
    if 'select: starting' in log:
        raise SystemExit('badkernel: a slot was started')
    expect(active=0, trial=0xFF, confirmed=3)
    log = boot()
    test_install.need(log, 'menu test ran')
    started(log, 'A')
    expect(active=0, trial=0xFF, confirmed=3)

    fresh('startfail')
    bad_slot(efi_failing(), img)
    log = boot(OPENS + 'm' + KEYLINE + 'b' + KEYLINE + 'a')
    test_install.need(log, 'select: slot B\'s kernel loaded', 'select: menu: the kernel did not start',
                      'select: gave back 3 of 3 page allocations', 'select: menu: the record was written back',
                      'menu test ran')
    lines = [x.strip() for x in log.splitlines() if x.startswith('select: starting')]
    if lines != ['select: starting slot B', 'select: starting slot A']:
        raise SystemExit(f'startfail: want B then A started, got {lines}')
    expect(active=0, trial=0xFF, confirmed=3)

    fresh('norecord')
    for c in ('0', '1'):
        tool('write-record', DISK, c, 'zero')
    log = boot()
    test_install.need(log, 'menu test ran')
    started(log, 'A')
    if record()[0] != 0:
        raise SystemExit('norecord: copy 0 is not the winner')
    expect(seq=1, active=0, trial=0xFF, tries=0, confirmed=1)
    for name in ('menu', 'none', *confirmations):
        path = Path(OUT, f'{name}.ppm')
        if not path.is_file() or not path.stat().st_size:
            raise SystemExit(f'{name}.ppm is missing or empty')
    print('test_ad19_menu: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
