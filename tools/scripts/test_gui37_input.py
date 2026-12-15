"""GUI37 (#388): keyboard layouts with dead keys, key repeat and pointer speed from the settings store.

Usage: py -I tools/scripts/test_gui37_input.py [--host]

Two boots of the modern profile, each with a version 1 C:/Modern/Input.TXT on a journal-free RedSea
partition of a QEMU NVMe disk, as test_gui28_settings.py's plain disk (D16, QEMU only):

- scale 1, 1280x800, PS/2: layout de, repeat 250 ms at 30 a second (typematic byte 0x00), pointer 200 %.
  QEMU's PS/2 keyboard does not repeat by itself, so only the
  logged byte shows the repeat setting here.
- scale 2, 1920x1080, USB keyboard and mouse without an i8042 (KERNEL_USB=qemu, as test_gui41_usb.py):
  layout us-intl, repeat 1000 ms at 2 a second (0x7f), pointer 50 %. The USB keyboard repeats in
  software, so X held for 2.8 s types the press and repeats at 1.0, 1.5, 2.0 and 2.5 s: five X.

In each boot a granted culprit passes bad lines, bad pointers and a short buffer to calls 56 and 57,
which refuse them without changing the session, and a valid change fails with E_IO on journal-free C.
The runner then types physical keys whose characters differ from US, including dead keys, presses
Enter, moves the pointer from the top left corner by the logical distance divided by the speed, and
clicks. The window must log the layout's characters and the content position as if moved at 100 %.
The screen is saved as target/gui37/scale<n>.ppm with the typed line in the window's title.
Exit 2 when the CPU check refuses, 1 on failure.
"""
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import mknvme_fixture as nvme  # noqa: E402
import redsea_mkiso  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from test_ad11_windows import mon, move  # noqa: E402
from test_display import BORDER, TITLE, placed, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui37')
ELF = 'Input.ELF'
USB = ('-device qemu-xhci,id=xhci,p2=4,p3=4,msi=off,msix=off,streams=off '
       '-device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off '
       '-device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off')

# (mode, settings lines, typematic byte, keys, typed line)
CASES = {
    'de': (['utc_offset_minutes=0', 'keyboard_layout=de', 'key_repeat_delay_ms=250', 'key_repeat_rate=30',
            'pointer_speed_percent=200'], '0x00',
           # y and z swap, Shift+2 is ", AltGr+Q is @, dead ^ then Space and then a, dead ` (Shift and the
           # acute key) then e, a umlaut types nothing yet (GUI38), Shift+sharp s is ?, the 102nd key is <.
           ['y', 'z', 'shift-2', 'alt_r-q', 'grave_accent', 'spc', 'grave_accent', 'a', 'shift-equal', 'e',
            'apostrophe', 'shift-minus', 'less'],
           'zy"@^^a`e?<'),
    'intl': (['utc_offset_minutes=0', 'keyboard_layout=us-intl', 'key_repeat_delay_ms=1000', 'key_repeat_rate=2',
              'pointer_speed_percent=50'], '0x7f',
             # Dead ' and " (with Space, then a), dead ^ on Shift+6, two dead `, dead ~, then X held.
             ['y', 'z', 'apostrophe', 'spc', 'shift-apostrophe', 'a', 'shift-6', 'spc', 'grave_accent',
              'grave_accent', 'shift-grave_accent', 'spc', 'x 2800'],
             'yz\'"a^``~xxxxx'),
}


def host_tests():
    subprocess.run(['cargo', 'test', '-q', '--locked', '-p', 'klib', '--lib', '--', 'gui37', 'settings::',
                    'kbd::tests::layouts', 'hid::tests::typematic'], cwd=ROOT, check=True)


def disk(mode):
    """Drive C: a writable RedSea partition holding the settings, without a journal."""
    lines = CASES[mode][0]
    settings = ('input=1\n' + ''.join(line + '\n' for line in lines[1:])).encode()
    data = bytearray(nvme.BLOCKS * 512)
    nvme.gpt(data)
    vol, _ = redsea_mkiso.build_volume([('Modern', [('Input.TXT', settings)])], nvme.P2[0], 8192)
    start = nvme.P2[0] * 512
    data[start:start + len(vol)] = vol
    path = os.path.join(OUT, f'{mode}-c.img')  # never the RAM image's name on a case-blind disk
    with open(nvme.image_path(path), 'wb') as f:
        f.write(data)
    return (f' -drive file={os.path.relpath(path, ROOT).replace(os.sep, "/")},format=raw,if=none,id=nv0,'
            'snapshot=on -device nvme,serial=gui37,drive=nv0')


def image(mode):
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    modern = os.path.join(over, 'Modern')
    os.makedirs(modern)
    shutil.copyfile(os.path.join(OUT, ELF), os.path.join(modern, ELF))
    with open(os.path.join(modern, 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{ELF} {mode}\n/Modern/{ELF} culprit\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    path = os.path.join(OUT, f'{mode}.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def target(size, scale, percent):
    """A content point of window 1 and the motion from (0, 0) that reaches it at `percent`."""
    fx, fy = placed(size, scale, 240, 80)
    x, y = fx + BORDER + 40, fy + TITLE + 30
    # Whole motion at 200 %; at 50 % every distance doubles.
    x, y = x - x % 2, y - y % 2
    return (x - fx - BORDER, y - fy - TITLE), (x * 100 // percent, y * 100 // percent)


def inputs(size, scale, mode):
    _, _, keys, _ = CASES[mode]
    percent = int(CASES[mode][0][4].split('=')[1])
    _, (dx, dy) = target(size, scale, percent)
    return ''.join(['\x05proc 1: gui37 ready\n', *(mon(f'sendkey {k}') for k in keys), mon('sendkey ret'),
                    '\x05proc 1: gui37 typed \n', move(-4000, -4000), move(dx, dy), '\x01',
                    mon('mouse_button 1'), mon('mouse_button 0')])


def judge(log, mode, size, scale, shot):
    lines, typematic, _, typed = CASES[mode]
    fails = []
    want = (f'desk input keyboard_layout={lines[1].split("=")[1]} typematic={typematic} '
            f'pointer_speed_percent={lines[4].split("=")[1]}')
    expect = [want, 'proc 2: culprit refused', f'proc 1: gui37 typed {typed}', 'proc 1: gui37 pass']
    (cx, cy), _ = target(size, scale, int(lines[4].split('=')[1]))
    expect.append(f'proc 1: gui37 click {cx},{cy}')
    fails += [f'missing {line!r}' for line in expect if not re.search(rf'^{re.escape(line)}\r?$', log, re.M)]
    if 'nvme: 1 of 2 partitions mounted' not in log:
        fails.append('drive C was not mounted')
    if re.search(r'^halted|^fault 0x|panic|gui37 fail|culprit accepted|^proc \d+ fault', log, re.M):
        fails.append('a fault or failure line')
    if not os.path.exists(shot) or ppm(shot)[:2] != size:
        fails.append('no screen of the right size')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    ad6.OUT = OUT
    ad6.build_fixtures({}, [(ELF, os.path.join(ROOT, 'tools', 'fixtures', 'gui37', 'input.rs'))])
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB_FAULT', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    # One kernel for both boots; the first machine has no USB controller.
    os.environ['KERNEL_USB'] = os.environ['KERNEL_NVME'] = 'qemu'
    failed = False
    for mode, scale, display, size, machine in [
            ('de', 1, None, (1280, 800), f'{base} -smp 1 -nic none'),
            ('intl', 2, b'1920x1080\n', (1920, 1080), f'-machine q35,usb=off,i8042=off {base} -smp 1 -nic none {USB}')]:
        os.environ['TOS_QEMU_ARGS'] = machine + disk(mode)
        shot = os.path.join(OUT, f'scale{scale}.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        log = run_kernel.run(timeout=120, shot=shot, keys=inputs(size, scale, mode), ready=('modern', 1),
                             image=image(mode), boot_profile=b'modern\n', boot_display=display,
                             finish_after='proc 1: gui37 done')
        with open(os.path.join(OUT, f'scale{scale}.log'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            sys.exit(2)
        fails = judge(log, mode, size, scale, shot)
        if fails:
            failed = True
            sys.stdout.write(log[-3000:])
            print(f'FAILED [{mode} scale {scale}]: ' + '; '.join(fails))
        else:
            print(f'ok   {mode} scale {scale} {size[0]}x{size[1]}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
