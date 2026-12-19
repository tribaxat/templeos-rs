"""The install acceptance runs of #29 (docs/P7-Install.md) on QEMU's NVMe device, image files only.

Usage: py -I tools/scripts/test_install.py

Every kernel is built with KERNEL_NVME=qemu and KERNEL_USB=qemu (the development admission routes),
every boot uses -accel whpx (TOS_QEMU_ARGS_BASE overrides), one QEMU at a time, and every disk is a
file under target/install/:
  1. interrupted: a KERNEL_INSTALL_FAULT=stop kernel installs onto a blank 512 MiB disk and stops
     before the protective MBR; the host sees a disk without the MBR signature (blank to the kernel);
  2. recovered: the normal kernel boots from its ESP with that disk, finds it blank and installs;
     check_install.py verifies the AD19 layout (GPT, FAT32 ESP files: the selector as BOOTX64.EFI and no
     TEMPLEOS.IMG, slot A with the run's kernel, slot B without a header,
     the boot-state record and the RedSea data partition) independently; the image is copied to
     last-good.img;
  3. refused: a second install onto the installed disk (drive C mounted), an install onto a blank
     256 MiB disk (too small), an install onto a 512 MiB disk whose LBA 0 holds other data without
     the MBR signature and an install onto a blank 512 MiB disk whose EFI/TOS/PROFILE.TXT names no
     known profile (#334) all return FALSE and leave the image's SHA-256 unchanged;
  3a. reused disk (#307): a copy of the installed disk gets a slot B that verifies and a record copy 1
     with a higher sequence number (check_install.py's writers), then a zero LBA 0; the install treats
     it as blank, and afterwards B does not verify, copy 1 is zero and copy 0 wins (check passes);
  4. installed boots: twice, a q35 machine without i8042 and without the run's ESP boots from the
     NVMe image alone, through the AD19 selector (#309), which is the ESP's BOOTX64.EFI and starts slot
     A's kernel with the hand-over; keys reach it through the USB keyboard; the first boot writes
     C:/P7Persist.TXT (gen1), the second reads gen1 back and writes gen2; the host then reads gen2 from
     the data partition. Both runs attach no other disk (no fat:rw ESP), neither writes the boot-state
     record, and the kernel and the selector the runner built for them, recorded in run.json, are
     byte-identical to slot A's kernel and the ESP's BOOTX64.EFI: deterministic rebuilds, not hashes
     taken from the booted machine;
  4a. trial: on a copy of the installed disk, check_install.py writes slot B and a record copy naming B
     the trial with two tries; the installed boot runs B as a trial in the compatibility profile, the
     kernel confirms it after StartOS.HC, and check_install.py record reads B active, A and B confirmed;
  5. installed modern desktop (#330): a compatibility boot whose boot volume has the desktop's fonts in
     Fonts/ and EFI/TOS/PROFILE.TXT "modern", with test_ad11_windows' RAM disk image, installs onto a
     blank 512 MiB disk; check_install.py finds \\PROFILE.TXT and both fonts byte-identical to the
     source's; the installed image alone then boots through the selector, which hands the profile over,
     in the modern profile (-cpu host) and logs both fonts loaded; the screen is saved to
     target/install/modern.ppm;
  5a. installed release session (#467): a release kernel (TOS_RELEASE=1) installs, with the profile
     "modern", the RAM disk image that mkimage.py --session builds (the tree, patches/ and
     /Modern/Session.ELF from tools/apps/session.rs) and both fonts; the installed image alone then
     boots the release kernel through the selector (slot A verifies) into the session supervisor
     (GUI24, I106) with both fonts loaded and no "halted" or "panic" line, and Super+Space opens its
     launcher; the screen is saved to target/install/release.ppm;
  6. default build: without KERNEL_NVME the controller is refused and the install returns FALSE with
     the blank disk unchanged.
Exits 1 on the first failed oracle.
Needs QEMU, qemu-img and rustc with the x86_64-unknown-none target (step 5 builds test_ad11_windows'
fixtures, step 5a builds Session.ELF).
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install   # noqa: E402
import run_kernel   # noqa: E402
import test_ad11_windows as ad11   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
DIR = os.path.join(ROOT, 'target/install')
DISK = 'target/install/disk.img'
SMALL = 'target/install/small.img'
MODERN = 'target/install/modern.img'
SHOT = os.path.join(DIR, 'modern.ppm')
RELEASE = 'target/install/release.img'
RELEASE_SHOT = os.path.join(DIR, 'release.ppm')
GOOD = 'target/install/last-good.img'
REUSED = 'target/install/reused.img'
TRIAL = 'target/install/trial.img'
QEMU_IMG = os.path.join(run_kernel.QEMU_DIR, 'qemu-img')
CHECK = [sys.executable, '-I', os.path.join(HERE, 'check_install.py')]
INSTALL = '"r=%d\\n",NVMeInstall();\n'
USB = ('-device qemu-xhci,id=xhci,p2=4,p3=4,msi=off,msix=off,streams=off '
       '-device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off '
       '-device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off')


def sha(path):
    with open(os.path.join(ROOT, path), 'rb') as f:
        return hashlib.sha256(f.read()).hexdigest()


def blank(path, size):
    full = os.path.join(ROOT, path)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([QEMU_IMG, 'create', '-f', 'raw', full, size], check=True, stdout=subprocess.DEVNULL)


def last_run():
    runs = os.path.join(ROOT, run_kernel.RUNS)
    return max((os.path.join(runs, d) for d in os.listdir(runs) if not d.startswith('.')), key=os.path.getmtime)


def env(nvme='qemu', fault=None):
    for k in ('KERNEL_NVME', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB_FAULT'):
        os.environ.pop(k, None)
    os.environ['KERNEL_USB'] = 'qemu'
    if nvme:
        os.environ['KERNEL_NVME'] = nvme
    if fault:
        os.environ['KERNEL_INSTALL_FAULT'] = fault


def source_boot(img, test=INSTALL, **kw):
    """Boots from the run's ESP with `img` as the NVMe disk and runs `test`; `kw` goes to run_kernel.run."""
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={img},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=p7inst0,drive=nv0')
    path = os.path.join(DIR, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(test)
    return run_kernel.run(timeout=180, test=path, keys=None, **kw)


def no_esp():
    with open(os.path.join(last_run(), 'run.json')) as f:
        m = json.load(f)
    if any('fat:rw' in a for a in m['qemu']['args']):
        raise SystemExit('the run attached its own ESP')
    return m


def installed_boot(img, keys):
    """Boots from `img` alone: no ESP of the run, no i8042, USB keyboard and mouse."""
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -machine q35,usb=off,i8042=off -smp 1 -nic none '
                                   f'-drive file={img},format=raw,if=none,id=nv0 '
                                   f'-device nvme,serial=p7inst0,drive=nv0,bootindex=0 {USB}')
    return run_kernel.run(timeout=240, keys=keys, esp=False)


def need(log, *lines):
    for line in lines:
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'missing: {line!r}')
        print(f'ok   {line}')


def unchanged(path, before):
    after = sha(path)
    if after != before:
        raise SystemExit(f'{path} changed: {before} -> {after}')
    print(f'ok   {path} unchanged, sha256 {after}')


def persist(write, read_first=None):
    keys = '\x14'
    if read_first:
        keys += 'RawPrint(500,"persist=%s\\n",FileRead("C:/P7Persist.TXT"));\n'
    keys += (f'FileWrite("C:/P7Persist.TXT","{write}",{len(write)});\n'
             'RawPrint(500,"persist=%s\\n",FileRead("C:/P7Persist.TXT"));\n\x01Reboot;\n')
    log = installed_boot(DISK, keys)
    need(log, *SELECTED, 'keyboard: no PS/2 controller', 'usb: hid Keyboard',
         'nvme: admitted by the QEMU development route', 'nvme: 1 of 6 partitions mounted', 'RAM disk mounted',
         f'persist={write}')
    if 'update: slot' in log:
        raise SystemExit('a boot that is not a trial wrote the record')
    if read_first:
        need(log, f'persist={read_first}')
        if log.index(f'persist={read_first}') > log.index(f'persist={write}'):
            raise SystemExit('the earlier generation was not read first')
    m = no_esp()
    return m['build']['kernel_sha256'], m['install_selector']['sha256']


# An installed boot through the selector: it finds its own disk, starts slot A and hands it over.
SELECTED = ('select: started, a KERNEL_NVME=qemu build', "select: the selector's own disk has the layout",
            'select: slot A verifies', 'select: starting slot A', 'hand-over: slot A, stamp')


def slot_sha(img, letter):
    """SHA-256 of the kernel in slot `letter` of `img`, read on the host."""
    with open(os.path.join(ROOT, img), 'rb') as f:
        h, why = check_install.verify_slot(f, {'A': check_install.SLOT_A, 'B': check_install.SLOT_B}[letter])
        if not h:
            raise SystemExit(f'slot {letter}: {why}')
        return h['kernel_sha']


def trial(efi, img):
    """A compatibility-profile trial set up on the host: slot B gets the same kernel and image, record copy 1
    names it the trial with two tries. The selector spends a try and boots B as a trial; the kernel confirms
    it once StartOS.HC has run; check_install.py then reads B active and confirmed, A still confirmed."""
    shutil.copyfile(os.path.join(ROOT, GOOD), os.path.join(ROOT, TRIAL))
    subprocess.run(CHECK + ['write-slot', TRIAL, 'b', efi, img], check=True)
    subprocess.run(CHECK + ['write-record', TRIAL, '1', 'trial=1', 'tries=2', 'stamp_b=slot'], check=True)
    log = installed_boot(TRIAL, run_kernel.REBOOT)
    need(log, 'select: slot B verifies', 'select: starting slot B as a trial', 'hand-over: slot B as a trial',
         'boot profile: compatibility (default)', 'update: slot B confirmed, record sequence 4', 'Adam serves')
    out = subprocess.run(CHECK + ['record', TRIAL], check=True, capture_output=True, text=True).stdout
    print(out.strip())
    if "copy 1: {'seq': 4, 'active': 1, 'trial': 255, 'tries': 0, 'confirmed': 3" not in out \
            or 'winner: copy 1' not in out:
        raise SystemExit('the kernel did not confirm the trial of slot B')
    print('ok   trial of slot B confirmed by the kernel: B active, A and B confirmed')


def reused(efi, img):
    """A disk with an old slot B that verifies and a newer record copy 1, but a zero LBA 0 (#307)."""
    shutil.copyfile(os.path.join(ROOT, GOOD), os.path.join(ROOT, REUSED))
    subprocess.run(CHECK + ['write-slot', REUSED, 'b', efi, img], check=True)
    subprocess.run(CHECK + ['write-record', REUSED, '1', 'seq=5', 'active=1', 'confirmed=3', 'stamp_b=slot'],
                   check=True)
    out = subprocess.run(CHECK + ['slots', REUSED], check=True, capture_output=True, text=True).stdout
    out += subprocess.run(CHECK + ['record', REUSED], check=True, capture_output=True, text=True).stdout
    for line in ('slot B: verifies', 'winner: copy 1'):
        if line not in out:
            raise SystemExit(f'the reused disk was not set up: {out}')
    with open(os.path.join(ROOT, REUSED), 'r+b') as f:
        f.write(bytes(512))
    log = source_boot(REUSED)
    need(log, 'nvme: blank disk kept for the installer', 'install: done', 'r=1')
    subprocess.run(CHECK + ['check', REUSED, efi, img], check=True)
    out = subprocess.run(CHECK + ['slots', REUSED], check=True, capture_output=True, text=True).stdout
    out += subprocess.run(CHECK + ['record', REUSED], check=True, capture_output=True, text=True).stdout
    for line in ('slot A: verifies', 'slot B: no valid header', 'copy 1: zero', 'winner: copy 0'):
        if line not in out:
            raise SystemExit(f'missing after the reinstall: {line!r} in {out}')
    print('ok   reused disk: the old slot B and record copy 1 are gone, copy 0 wins')


def modern_desktop():
    """Installs with the fonts and the profile "modern", then boots the installed image alone."""
    ad11.build()
    image = ad11.image()
    blank(MODERN, '512M')
    sizes = [os.path.getsize(os.path.join(ROOT, 'tools/fonts', n)) for n in ('Sans.TTF', 'Mono.TTF')]
    log = source_boot(MODERN, image=image, boot_profile=b'compatibility\n', install_profile=b'modern\n')
    need(log, 'boot profile: compatibility (Profile.TXT)',
         f'install: profile 7 bytes, fonts Sans.TTF {sizes[0]} Mono.TTF {sizes[1]} bytes', 'install: done', 'r=1')
    src = last_run()
    subprocess.run(CHECK + ['check', MODERN, os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'),
                            os.path.join(src, 'esp/TempleOS.IMG')], check=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -cpu host -machine q35 -smp 1 -nic none '
                                   f'-drive file={MODERN},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=p7inst0,drive=nv0,bootindex=0')
    if os.path.exists(SHOT):
        os.remove(SHOT)
    log = run_kernel.run(timeout=120, shot=SHOT, keys=None, esp=False)
    no_esp()
    if 'refused: CPU lacks' in log:
        raise SystemExit('not run: the CPU lacks what the modern profile needs')
    need(log, *SELECTED, 'select: hand-over: image', 'profile 7 bytes', 'boot profile: modern',
         f'modern font: Sans.TTF loaded, {sizes[0]} bytes',
         f'modern font: Mono.TTF loaded, {sizes[1]} bytes', 'ready\twindows')
    if not os.path.exists(SHOT):
        raise SystemExit('no screen dump of the installed modern desktop')
    print(f'ok   installed modern desktop with both fonts; screen {SHOT}')


def release_session():
    """A release kernel installs the image mkimage.py --session builds; the installed disk alone boots the
    modern profile into the session supervisor, whose launcher Super+Space opens (#467)."""
    os.environ['TOS_RELEASE'] = '1'
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    image = os.path.join(DIR, 'SessionBoot.IMG')   # not Release.IMG: Windows names ignore case
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mkimage.py'), '--session', image, tree,
                    os.path.join(ROOT, 'patches')], check=True)
    blank(RELEASE, '512M')
    sizes = [os.path.getsize(os.path.join(ROOT, 'tools/fonts', n)) for n in ('Sans.TTF', 'Mono.TTF')]
    log = source_boot(RELEASE, image=image, boot_profile=b'compatibility\n', install_profile=b'modern\n')
    need(log, 'boot profile: compatibility (Profile.TXT)',
         f'install: profile 7 bytes, fonts Sans.TTF {sizes[0]} Mono.TTF {sizes[1]} bytes', 'install: done', 'r=1')
    src = last_run()
    subprocess.run(CHECK + ['check', RELEASE, os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'),
                            os.path.join(src, 'esp/TempleOS.IMG')], check=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -cpu host -machine q35 -smp 1 -nic none '
                                   f'-drive file={RELEASE},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=p7inst0,drive=nv0,bootindex=0')
    if os.path.exists(RELEASE_SHOT):
        os.remove(RELEASE_SHOT)
    # A release kernel emits no guest events: readiness is the session's own log line.
    log = run_kernel.run(timeout=120, shot=RELEASE_SHOT, keys='\x02sendkey meta_l-spc\n\x01\x01',
                         ready=('proc 1: ready session', 1), esp=False)
    del os.environ['TOS_RELEASE']
    no_esp()
    if 'refused: CPU lacks' in log:
        raise SystemExit('not run: the CPU lacks what the modern profile needs')
    need(log, 'select: slot A verifies', 'hand-over: slot A', 'boot profile: modern',
         f'modern font: Sans.TTF loaded, {sizes[0]} bytes', f'modern font: Mono.TTF loaded, {sizes[1]} bytes',
         'modern: session supervisor /Modern/Session.ELF', 'proc 1: ready session', 'shell focus launcher')
    for bad in ('halted', 'panic'):
        if bad in log:
            raise SystemExit(f'the installed release session logged {bad!r}')
    if not os.path.exists(RELEASE_SHOT):
        raise SystemExit('no screen dump of the installed release session')
    print(f'ok   installed release image: the session serves the launcher; screen {RELEASE_SHOT}')


if __name__ == '__main__':
    os.makedirs(DIR, exist_ok=True)
    blank(DISK, '512M')

    env(fault='stop')
    log = source_boot(DISK)
    need(log, 'nvme: blank disk kept for the installer', 'install: partitions written and flushed',
         'install: GPT written and flushed', 'install: fault stop before the protective MBR',
         'install: refused or failed: stopped by KERNEL_INSTALL_FAULT', 'r=0')
    state = subprocess.run(CHECK + ['state', DISK], check=True, capture_output=True, text=True).stdout
    print(state.strip())
    if not state.startswith('blank'):
        raise SystemExit('the interrupted install left an MBR signature')
    interrupted = sha(DISK)

    env()
    log = source_boot(DISK)
    need(log, 'nvme: no drives: Gpt(NoMbr)', 'nvme: blank disk kept for the installer', 'install: done', 'r=1')
    src = last_run()
    efi, img = os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')
    data = os.path.join(DIR, 'data')
    shutil.rmtree(data, ignore_errors=True)
    subprocess.run(CHECK + ['check', DISK, efi, img, data], check=True)
    print(f'ok   interrupted image {interrupted} recovered to {sha(DISK)}')
    shutil.copyfile(os.path.join(ROOT, DISK), os.path.join(ROOT, GOOD))
    installed = sha(DISK)
    efi_sha = hashlib.sha256(open(efi, 'rb').read()).hexdigest()
    # check verified that the ESP's BOOTX64.EFI is this file byte for byte.
    select_sha = hashlib.sha256(open(os.path.join(src, 'esp/EFI/TOS/SELECT.EFI'), 'rb').read()).hexdigest()

    log = source_boot(DISK)
    need(log, 'nvme: 1 of 6 partitions mounted', 'install: refused or failed: no blank NVMe disk', 'r=0')
    unchanged(DISK, installed)
    blank(SMALL, '256M')
    before = sha(SMALL)
    log = source_boot(SMALL)
    need(log, 'install: refused or failed: the disk is too small', 'r=0')
    unchanged(SMALL, before)
    blank(SMALL, '512M')
    with open(os.path.join(ROOT, SMALL), 'r+b') as f:
        f.write(b'not a disk label: data in LBA 0'.ljust(510, b'Z') + bytes(2))
    before = sha(SMALL)
    log = source_boot(SMALL)
    need(log, 'nvme: blank disk kept for the installer', 'install: refused or failed: LBA 0 is not all zero', 'r=0')
    unchanged(SMALL, before)
    blank(SMALL, '512M')
    before = sha(SMALL)
    log = source_boot(SMALL, install_profile=b'Modern?\n')
    need(log, 'nvme: blank disk kept for the installer',
         'install: refused or failed: the profile is unknown or needs a KERNEL_ADAM=dev kernel', 'r=0')
    unchanged(SMALL, before)
    reused(efi, img)

    installed_kernel = slot_sha(DISK, 'A')
    if installed_kernel != efi_sha:
        raise SystemExit(f'slot A holds kernel {installed_kernel}, the source {efi_sha}')
    for k, s in (persist('gen1'), persist('gen2', read_first='gen1')):
        if k != installed_kernel:
            raise SystemExit(f'kernel built for the run {k} is not slot A\'s {installed_kernel}')
        if s != select_sha:
            raise SystemExit(f'selector built for the run {s} is not the ESP\'s BOOTX64.EFI {select_sha}')
    print(f'ok   both installed-only runs through the selector: rebuilt kernel equals slot A\'s {installed_kernel}, '
          f'rebuilt selector equals the ESP\'s BOOTX64.EFI {select_sha}')
    trial(efi, img)
    shutil.rmtree(data, ignore_errors=True)
    subprocess.run(CHECK + ['check', DISK, efi, img, data], check=True)
    with open(os.path.join(data, 'P7Persist.TXT'), 'rb') as f:
        got = f.read()
    if got != b'gen2':
        raise SystemExit(f'P7Persist.TXT holds {got!r}')
    print('ok   P7Persist.TXT holds gen2 after two installed boots')

    modern_desktop()
    release_session()

    env(nvme=None)
    blank(SMALL, '512M')
    before = sha(SMALL)
    log = source_boot(SMALL)
    need(log, 'nvme: refused, firmware quiescence unproven', 'install: refused or failed: no blank NVMe disk', 'r=0')
    unchanged(SMALL, before)
    print('install runs ok')
