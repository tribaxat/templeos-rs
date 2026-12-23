"""The look-only Phase 8 preview (D41): it runs Eve and changes no disk, not even its own stick.

Usage: py -I tools/scripts/test_preview.py

Builds the preview with `mkrelease.py --look-only` and two debug kernels, puts each debug kernel on a
medium of its own with the preview's selector and session, and boots five machines, three at a time:
  untouched: the release preview from a writable USB stick, beside a blank and a filled NVMe disk, a
             filled SATA disk and a second USB disk, all writable. The menu offers no Install and
             ignores its key. Eve starts, saves a file on the RAM drive, and keeps running after the
             stick is pulled out. Then every disk and the stick have the bytes they had before.
             The wallpaper (GUI45) lies behind the windows. The machine has no IOMMU, so the kernel
             refuses the USB controller and the desktop says so.
  usb:       the release preview from the same kind of stick on a machine without a PS/2 controller, behind
             QEMU's amd-iommu, with a USB keyboard, a mouse and a hub on the stick's controller (#808). The
             controller runs in its own IOMMU domain without a fault, the stick and the hub are
             refused, and the keyboard opens Edit and saves a file. The stick stays unchanged.
  hpet:      KERNEL_HPET=32, a 32-bit HPET counter that wraps ten seconds after the start. Time since
             the start agrees with the time stamp counter to 1 % after the wrap, and Eve still
             opens an application. The screen is 1920x1080, with the wallpaper at that size.
  fault:     KERNEL_FAULT=eve-ud, an invalid instruction in the kernel when the second window opens.
             The halt screen replaces the desktop, has the hash the kernel logged and shows the
             fault's line. test_display.py checks the hash in other resolutions.
  release:   the unchanged preview, stopped over the desktop by a double fault: QEMU's gdb port gives
             the kernel a stack pointer that no interrupt can push to. The halt screen shows the
             reason, and a memory dump shows how much of the 16 KiB fault stack was never written.
Boots use `-accel whpx -cpu host`. Needs TOS_TREE or extracted/TempleOS. Screens are kept in
target/preview-*.ppm. Exits 1 on the first failure.
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mkrelease as media
import run_kernel
import test_release as release
import verification
from test_display import fnv, ppm

ARCH = 'x86_64-unknown-uefi'
MACHINE = '-accel whpx -cpu host -nic none'
MENU = '\x05select: waiting for E\n'
IMAGE = 0x10000000  # where the kernel is loaded (kernel/build.rs)
FAULT_STACK, STACK_SPARE = 0x4000, 0x1000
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


def break_stack(port, stop):
    """Over QEMU's gdb port, gives the running kernel a stack pointer that no interrupt can push to."""
    while True:
        try:
            gdb = socket.create_connection(('127.0.0.1', port), timeout=10)
            break
        except OSError:
            if stop.wait(0.2):
                return

    def packet(text=None):
        if text is not None:
            gdb.sendall(b'$%s#%02x' % (text, sum(text) & 255))
        data = b''
        while not re.search(rb'\$([^#]*)#..', data):
            part = gdb.recv(4096)
            require(part, 'QEMU closed the gdb port')
            data += part
        gdb.sendall(b'+')
        return re.search(rb'\$([^#]*)#..', data)[1]
    with gdb:
        packet(b'?')
        # Registers 0 to 16 have 8 bytes, EFLAGS and then CS have 4. An interrupt in ring 3 takes its
        # stack from the TSS, so stop again until the kernel runs.
        while int.from_bytes(bytes.fromhex(packet(b'g').decode())[140:144], 'little') & 3:
            gdb.sendall(b'$c#63')
            if stop.wait(0.05):
                return
            gdb.sendall(b'\x03')
            packet()
        require(packet(b'P7=0000000000000080') == b'OK', 'QEMU refused the new stack pointer')
        packet(b'D')


def unused_stack(memory, log):
    """How many bytes at the low end of the fault stack are still zero, in a dump of the kernel's image."""
    regs = dict(re.findall('(rip|rsp|rflags|cs|ss)=0x([0-9a-f]+)', next(
        line for line in log.splitlines() if line.startswith('fault 0x'))))
    # What the CPU pushed first names the top of the stack.
    frame = struct.pack('<5Q', *(int(regs[r], 16) for r in ('rip', 'cs', 'rflags', 'rsp', 'ss')))
    require(memory.count(frame) == 1, f'{memory.count(frame)} interrupt frames in the kernel image')
    top = memory.index(frame) + len(frame)
    stack = memory[top - FAULT_STACK:top]
    require(len(stack) == FAULT_STACK and top % 16 == 0, f'the fault stack ends at {IMAGE + top:#x}')
    return len(stack) - len(stack.lstrip(bytes(1)))


def wallpaper(log, shot, size):
    """The picture reaches the free corners of the desk and the gold word its middle, at the screen's size."""
    w, h, pixels = ppm(shot)
    m = re.search('modern wallpaper: ([0-9]+)x([0-9]+) in ([0-9]+) ms', log)
    require(m and (w, h) == size == (int(m[1]), int(m[2])), f'{w}x{h}, {m and m[0]}')
    print(m[0])
    # The sky's two ends (0x1596C8 and 0x7FE6F3), the lower one just above the panel.
    for x, y, want in ((2, 2, (0x15, 0x96, 0xC8)), (w - 3, 2, (0x15, 0x96, 0xC8)), (2, h * 9 // 10, (0x74, 0xDE, 0xEF))):
        got = pixels[(y * w + x) * 3:][:3]
        require(all(abs(a - b) <= 6 for a, b in zip(got, want)), f'({x}, {y}) is {got.hex()}')


def usb_input(log):
    """What the kernel did with the one USB controller, its keyboard, mouse, hub and stick."""
    lines = [line for line in log.splitlines() if re.match('(usb|iommu)( input)?: ', line)]

    def one(start):
        found = [line for line in lines if line.startswith(start)]
        require(len(found) == 1, f'{len(found)} lines {start!r}:\n' + '\n'.join(lines))
        return found[0]
    one('usb: approved controllers 1022:43ee:00,1b36:000d:01')
    sid = one('usb: admitted 1b36:000d:01 sid=')[-4:]
    require(f' sid={sid} ' in one('iommu: domain=1 '), 'the domain is not the controller\'s')
    for start in ('usb: controller running', 'usb: hid Keyboard', 'usb: mouse port=7 own format=true', 'usb: hid Mouse', 'usb input: proc '):
        one(start)
    refused = sorted(line.partition(' reason=')[2] for line in lines if line.startswith('usb: rejected port='))
    # The hub, and the stick, which is a SuperSpeed device.
    require(refused == ['no boot keyboard or mouse', 'unsupported port protocol'], refused)
    # One card names every port, and the last one says that both devices sent a report.
    shown = [line.partition(': on screen: ')[2] for line in lines if line.startswith('usb: on screen: ')]
    require(shown and re.fullmatch(r'\d+ Keyboard ready; \d+ Mouse ready; \d+ other', shown[0]), shown)
    require('Keyboard in use' in shown[-1], shown)
    wrong = [line for line in lines if re.search('fault|offline|overflow|unconfined', line)]
    require(not wrong, wrong)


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

        def boot(devices, keys, shot=None, machine=MACHINE):
            # `shot` only leaves QEMU's exit device out, so the machine stays on after a halt.
            log = run_kernel.run(timeout=90, esp=False, image=str(ram), keys=keys + '\x02quit\n', shot=shot,
                                 ready=('select', 0), qemu_args=machine + devices,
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
            claimed = [line for line in log.splitlines()
                       if re.match('(nvme|ahci): .*(admitted|mounted)|usb: controller running', line)]
            require(not claimed, f'a driver runs a controller: {claimed}')
            require('usb: refused without its IOMMU domain: absent IVRS' in log, 'USB was not refused without an IOMMU')
            require(shot.is_file() and menu.is_file(), 'missing screen')
            wallpaper(log, shot, (1280, 800))
            after = {name: run_kernel.sha256(path) for name, path in disks.items()}
            require(after == before, f'changed disks: {[n for n in disks if after[n] != before[n]]}')
            for name, digest in after.items():
                print(f'{name} unchanged, SHA-256 {digest}')

        def usb():
            path = tmp / 'usb-stick.img'
            path.write_bytes(image)
            before = run_kernel.sha256(path)
            shot, save_screen = dump('usb')
            devices = (' -device amd-iommu,dma-remap=on -device qemu-xhci,id=xhci,p2=5,p3=5'
                       + drive(path, 'stick', 'usb-storage,bus=xhci.0,port=5,bootindex=0')
                       + ' -device usb-kbd,bus=xhci.0,port=1 -device usb-mouse,bus=xhci.0,port=2'
                       + ' -device usb-hub,bus=xhci.0,port=3')
            log = boot(devices, MENU + 'e' + release.EVE + SAVE + '\x01' + save_screen,
                       machine='-machine q35,i8042=off ' + MACHINE)
            usb_input(log)
            require(run_kernel.sha256(path) == before, 'the stick changed')

        def debug(name, kernel, extra={}):
            path = tmp / f'{name}-medium.img'
            with path.open('xb') as f:
                media.write_disk(f, {
                    b'EFI        ': {b'BOOT       ': {b'BOOTX64 EFI': files['EFI/BOOT/BOOTX64.EFI']},
                                     b'TOS        ': {b'KERNEL  EFI': kernel, b'PROFILE TXT': b'modern\n'}},
                    b'TEMPLEOSIMG': files['TempleOS.IMG'], **extra})
            return drive(path, 'src', 'ide-hd,bootindex=0', writable=False)

        def wrap():
            shot, save_screen = dump('wallpaper')
            medium = debug('hpet', hpet, {b'DISPLAY TXT': b'1920x1080\n'})
            log = boot(medium, MENU + 'e' + release.EVE + '\x05modern idle\n\x01' + save_screen
                       + '\x05HPET: past the wrap\n' + EDIT)
            wallpaper(log, shot, (1920, 1080))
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

        def release_halt():
            shot, save_screen = dump('halt-release')
            memory = tmp / 'kernel.bin'
            devices = ' -device qemu-xhci,id=xhci' + drive(stick, 'src', 'usb-storage,bus=xhci.0,bootindex=0', False)
            with socket.socket() as s:
                s.bind(('127.0.0.1', 0))
                port = s.getsockname()[1]
            ended = threading.Event()
            with ThreadPoolExecutor(1) as pool:
                broken = pool.submit(break_stack, port, ended)
                try:
                    log = boot(devices, MENU + 'e' + release.EVE + EDIT
                               + f'\x02gdbserver tcp:127.0.0.1:{port}\n\x05halted\n\x01' + save_screen
                               + f'\x02pmemsave {IMAGE:#x} 0x1000000 {memory.relative_to(media.ROOT).as_posix()}\n'
                               + '\x01', shot=str(shot))
                finally:
                    ended.set()
                broken.result()
            w, _, pixels = ppm(shot)
            reason = next(line for line in log.splitlines() if line.startswith('fault 0x08'))
            require(f'kernel image {IMAGE:#x}..' in log and shows(pixels, w, reason) and shows(pixels, w, 'halted'),
                    f'the release halt screen lacks {reason!r}')
            left = unused_stack(memory.read_bytes(), log)
            print(f'fault stack: {left} of {FAULT_STACK} bytes never written')
            require(left >= STACK_SPARE, 'the halt screen nearly fills the fault stack')

        verification.boots([('untouched', untouched), ('usb', usb), ('hpet', wrap), ('fault', halted),
                            ('release', release_halt)], jobs=3,
                           stop=run_kernel.STOP.set)
    print('test_preview: ok')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit(__doc__)
    main()
