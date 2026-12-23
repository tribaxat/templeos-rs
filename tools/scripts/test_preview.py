"""The look-only Phase 8 preview (D41): it runs Eve and changes no disk, not even its own stick.

Usage: py -I tools/scripts/test_preview.py

Builds the preview with `mkrelease.py --look-only` and two debug kernels, puts each debug kernel on a
medium of its own with the preview's selector and session, and boots three machines, two at a time:
  untouched: the release preview from a writable USB stick, beside a blank and a filled NVMe disk, a
             filled SATA disk and a second USB disk, all writable. The menu offers no Install and
             ignores its key. Eve starts, saves a file on the RAM drive, and keeps running after the
             stick is pulled out. Then every disk and the stick have the bytes they had before.
  hpet:      KERNEL_HPET=32, a 32-bit HPET counter that wraps ten seconds after the start. Time since
             the start agrees with the time stamp counter to 1 % after the wrap, and Eve still
             opens an application.
  fault:     KERNEL_FAULT=eve-ud, an invalid instruction in the kernel when the second window opens.
             The halt screen replaces the desktop, has the hash the kernel logged and shows the
             fault's line. test_display.py checks the hash in other resolutions.
Boots use `-accel whpx -cpu host`. Needs TOS_TREE or extracted/TempleOS. Screens are kept in
target/preview-*.ppm. Exits 1 on the first failure.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mkrelease as media
import run_kernel
import test_release as release
import verification
from test_display import fnv, ppm

ARCH = 'x86_64-unknown-uefi'
MACHINE = '-accel whpx -cpu host -nic none'
MENU = '\x05select: waiting for E\n'
LAUNCHER = '\x02sendkey meta_l-spc\n\x01'
EDIT = LAUNCHER + '\n\x05proc 1: launch Edit\n\x01'
SAVE = 'Edit look.txt\n\x01hello\x02sendkey ctrl-s\n\x05proc 4: saved /look.txt 5 bytes\n'
require = release.require


def dump(name):
    path = media.TARGET / f'preview-{name}.ppm'
    path.unlink(missing_ok=True)
    return path, f'\x02screendump target/{path.name}\n'


def build(variant):
    """The preview medium, or the debug kernel of one KERNEL_ switch in a target directory it keeps."""
    if variant is None:
        media.build(look=True)
        return (media.TARGET / 'TempleOS-look.img').read_bytes()
    target = media.TARGET / ('preview-' + variant[0].lower())
    env = {k: v for k, v in os.environ.items() if not k.startswith('KERNEL_')}
    env.update({variant[0]: variant[1], 'CARGO_TARGET_DIR': str(target), 'KERNEL_PRIVATE_MAP': '1'})
    subprocess.run([run_kernel.cargo(), 'build', '--locked', '--offline', '--target', ARCH, '-p', 'kernel',
                    '--features', 'dev-guest-events'], cwd=media.ROOT, env=env, check=True)
    return (target / ARCH / 'debug/kernel.efi').read_bytes()


def shows(pixels, width, text):
    """Whether a log line of the halt screen starts with `text`, by the 8x8 font (scale 1)."""
    source = (media.ROOT / 'klib/src/font.rs').read_text(encoding='utf-8').split('= [', 1)[1]
    font = [int(v, 16) for v in re.findall('0x([0-9A-F]{16})', source)]
    require(len(font) == 256, f'{len(font)} glyphs')
    want = [[font[ord(c)] >> (8 * y + x) & 1 for c in text for x in range(8)] for y in range(8)]

    def row(y):
        at = (y * width + 8) * 3
        line = pixels[at:at + len(text) * 24]
        return [int(line[i:i + 3] == b'\xf0\xf0\xf0') for i in range(0, len(line), 3)]
    height = len(pixels) // (3 * width)
    return any(all(row(top + y) == want[y] for y in range(8)) for top in range(24, height - 8, 12))


def drive(path, name, device, writable=True):
    args = f' -drive file={path.relative_to(media.ROOT).as_posix()},format=raw,if=none,id={name}'
    return args + ('' if writable else ',snapshot=on') + f' -device {device},drive={name}'


def main():
    with ThreadPoolExecutor() as pool:
        image, hpet, fault = pool.map(build, (None, ('KERNEL_HPET', '32'), ('KERNEL_FAULT', 'eve-ud')))
    with tempfile.TemporaryDirectory(dir=media.TARGET) as directory:
        tmp = Path(directory)
        stick = tmp / 'stick.img'
        stick.write_bytes(image)
        with stick.open('rb') as f:
            files = release.read_medium(f)
        ram = tmp / 'TempleOS.IMG'
        ram.write_bytes(files['TempleOS.IMG'])

        def boot(devices, keys, shot=None):
            # `shot` only leaves QEMU's exit device out, so the machine stays on after a halt.
            log = run_kernel.run(timeout=90, esp=False, image=str(ram), keys=keys + '\x02quit\n', shot=shot,
                                 ready=('select', 0), qemu_args=MACHINE + devices,
                                 build_env={'KERNEL_ADAM': None, 'TOS_RELEASE': None})
            require('panic' not in log and 'hand-over: live, installer=false' in log
                    and 'boot profile: modern' in log, log[-3000:])
            return log

        def untouched():
            disks = {'stick': stick}
            for name, size in (('blank', 512), ('nvme', 64), ('sata', 64), ('usb', 64)):
                disks[name] = path = tmp / f'{name}.img'
                with path.open('xb') as f:
                    f.truncate(size << 20)
                    if name != 'blank':
                        f.write(os.urandom(4 << 20))
                        f.seek(-(4 << 20), os.SEEK_END)
                        f.write(os.urandom(4 << 20))
            before = {name: run_kernel.sha256(path) for name, path in disks.items()}
            shot, save_screen = dump('eve')
            menu, save_menu = dump('menu')
            devices = (' -device qemu-xhci,id=xhci -device ich9-ahci,id=ahci'
                       + drive(stick, 'stick', 'usb-storage,bus=xhci.0,bootindex=0,id=stickdev')
                       + drive(disks['usb'], 'usb', 'usb-storage,bus=xhci.0')
                       + drive(disks['blank'], 'blank', 'nvme,serial=blank')
                       + drive(disks['nvme'], 'nvme', 'nvme,serial=filled')
                       + drive(disks['sata'], 'sata', 'ide-hd,bus=ahci.0'))
            log = boot(devices, MENU + 'i\x01' + save_menu + 'e' + release.EVE + SAVE + '\x02device_del stickdev\n\x01'
                       + LAUNCHER + 'Term\n\x05proc 1: launch Term\n\x01' + save_screen)
            require('select: started, a build that never writes' in log and 'Install' not in log
                    and 'Look-only preview' in log and log.count('select: waiting for E') == 2, log[:3000])
            roster = [line for line in log.splitlines() if line.startswith('shell launcher:')]
            require(roster == ['shell launcher: Edit Files Logs Settings Term cat cp grep ls mkdir pwd shell'],
                    f'launcher: {roster}')
            claimed = [line for line in log.splitlines() if re.match('(nvme|ahci|usb|xhci): .*(admitted|mounted)', line)]
            require(not claimed, f'a driver claimed a controller: {claimed}')
            require(shot.is_file() and menu.is_file(), 'missing screen')
            after = {name: run_kernel.sha256(path) for name, path in disks.items()}
            require(after == before, f'changed disks: {[n for n in disks if after[n] != before[n]]}')
            for name, digest in after.items():
                print(f'{name} unchanged, SHA-256 {digest}')

        def debug(name, kernel):
            path = tmp / f'{name}-medium.img'
            with path.open('xb') as f:
                media.write_disk(f, {
                    b'EFI        ': {b'BOOT       ': {b'BOOTX64 EFI': files['EFI/BOOT/BOOTX64.EFI']},
                                     b'TOS        ': {b'KERNEL  EFI': kernel, b'PROFILE TXT': b'modern\n'}},
                    b'TEMPLEOSIMG': files['TempleOS.IMG']})
            return drive(path, 'src', 'ide-hd,bootindex=0', writable=False)

        def wrap():
            log = boot(debug('hpet', hpet), MENU + 'e' + release.EVE + '\x05HPET: past the wrap\n' + EDIT)
            m = re.search('HPET: past the wrap, ([0-9]+) ms since the start, ([0-9]+) ticks', log)
            hz = int(re.search('time stamp counter: ([0-9]+) Hz', log)[1])
            clock, tsc = int(m[1]), int(m[2]) * 1000 // hz
            print(m[0])
            require('HPET: 32-bit counter, extended to 64 bits' in log, log[-3000:])
            require(15_000 <= clock and abs(clock - tsc) * 100 <= tsc, f'HPET {clock} ms, time stamp counter {tsc} ms')

        def halted():
            shot, save_screen = dump('halt')
            desk, save_desk = dump('desk')
            log = boot(debug('fault', fault), MENU + 'e' + release.EVE + '\x05modern idle\n\x01' + save_desk
                       + LAUNCHER + 'Edit\n\x05halt screen: \n\x01' + save_screen, shot=str(shot))
            m = re.search('halt screen: ([0-9]+)x([0-9]+) hash ([0-9a-f]{16})', log)
            w, h, pixels = ppm(shot)
            require('fault 0x06' in log and (w, h) == (int(m[1]), int(m[2])) and fnv(pixels) == int(m[3], 16),
                    f'{m[0]}, dump {w}x{h} {fnv(pixels):016x}')
            reason = next(line for line in log.splitlines() if line.startswith('fault 0x06'))
            before = ppm(desk)[2]
            require(shows(pixels, w, reason) and shows(pixels, w, 'halted'), 'the halt screen lacks the reason')
            require(not shows(before, w, 'halted') and len(set(before)) > 16, 'no desktop before the fault')

        verification.boots([('untouched', untouched), ('hpet', wrap), ('fault', halted)], jobs=2,
                           stop=run_kernel.STOP.set)
    print('test_preview: ok')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit(__doc__)
    main()
