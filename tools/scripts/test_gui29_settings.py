"""GUI29 (#380). Change the time zone in installed Settings on a QEMU NVMe disk.

Boot 1 (scale 1) launches Settings from the launcher, refuses +15:00 in the
application (E_INVAL, no call made), saves +5:30,
then starts the same package from Term, whose copy lacks the right and is refused.
Boot 2 (scale 2) reboots the disk, reads +5:30 back, saves -3:30 and shows the
other pages. Boot 3 (scale 1) reads -3:30 back. Exit 2 means not run.
"""
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distribution as dist
import mkimage
import run_kernel
import test_install as install
from test_display import ppm

ROOT = dist.ROOT
OUT = ROOT / 'target/gui29'
DISK = 'target/gui29/disk.img'


def build():
    tree = os.environ.get('TOS_TREE') or ROOT / 'extracted/TempleOS'
    image = OUT / 'TempleOS.IMG'
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        over = dist.overlay(kit, dist.DESKTOP, stage)
        assert (over / 'Modern/Settings.ELF').is_file()
        image.write_bytes(mkimage.build_image([str(tree), str(ROOT / 'patches'), str(over)]))
    return str(image)


def key(name):
    return '\x02sendkey ' + name + '\n'


def launch(name):
    # The AD12 launcher lists installed names in byte order. Provisioning
    # finishes before the session reports ready.
    apps = sorted(app for names in dist.DESKTOP.values() for app in names.split())
    return ('\x05proc 1: ready session\n\x01' + key('meta_l-spc') + '\x01'
            + key('down') * apps.index(name) + key('ret'))


def capture(shot):
    return f'\x01\x02screendump {shot.as_posix()}\n'


def offset(text):
    # Tab from the page list selects the whole field, so typing replaces it.
    return key('tab') + '\x01' + text + '\n'


def wait(pid, text):
    # Session 1, Term 2 and its shell 3 start first; Settings is 4, a later copy 5.
    return f'\x05proc {pid}: settings {text}\n'


def scenario(boot, shots):
    # -8 for +15:00 is the application's own refusal before any call;
    # test_gui28_settings.py covers the kernel's validation of call 57.
    if boot == 1:
        return (launch('Settings') + wait(4, 'stored Some(0)') + offset('+15:00')
                + wait(4, 'write -8 stored Some(0)')
                + key('ctrl-a') + '+5:30\n' + wait(4, 'write 0 stored Some(330)')
                + capture(shots['date']) + key('esc') + '\x01'
                + 'Settings\n' + wait(5, 'stored Some(330)') + offset('-3')
                + wait(5, 'write -4 stored Some(330)') + capture(shots['denied'])
                + key('esc') + '\x01\x02quit\n')
    if boot == 2:
        return (launch('Settings') + wait(4, 'stored Some(330)') + offset('-3:30')
                + wait(4, 'write 0 stored Some(-210)') + capture(shots['date'])
                + key('shift-tab') + '\x01' + key('down') + wait(4, 'page 1 focus 0')
                + capture(shots['network']) + key('down') + wait(4, 'page 2 focus 0')
                + capture(shots['about']) + key('esc') + '\x01\x02quit\n')
    return launch('Settings') + wait(4, 'stored Some(-210)') + key('esc') + '\x01\x02quit\n'


def check(log, boot, shots, size):
    assert not any(s in log for s in ('panic', 'halted', 'proc.deadlock')), log[-3000:]
    assert log.count('app install: Settings version 1') == int(boot == 1)
    grants = re.findall(r'^proc 1: launch Settings grant (-?\d+)\r?$', log, re.M)
    assert grants == ['0'], grants
    writes = re.findall(r'^proc \d+: settings write (-?\d+) stored (Some\(-?\d+\)|None)\r?$', log, re.M)
    expected = {1: [('-8', 'Some(0)'), ('0', 'Some(330)'), ('-4', 'Some(330)')],
                2: [('0', 'Some(-210)')], 3: []}[boot]
    assert writes == expected, writes
    themes = re.findall(r'^desk theme=(\S+) accent=(\S+)', log, re.M)
    assert themes and set(themes) == {('light', 'green')}, themes
    if boot == 2:
        assert 'settings page 2 focus 0' in log
    for path in shots.values():
        w, h, pixels = ppm(path)
        assert (w, h) == size, path
        # GUI33 light canvas and green focus outline after writes and reboot.
        assert b'\xf2\xf3\xf5' * 200 in pixels, path
        assert b'\x17\x80\x3f' * 20 in pixels, path


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    image = build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    install.env()
    install.DIR = str(OUT)
    os.environ['TOS_RELEASE'] = '1'
    os.environ['TOS_QEMU_ARGS_BASE'] = base
    install.blank(DISK, '512M')
    install.need(install.source_boot(DISK, image=image, install_profile=b'modern\n'),
                 'install: done', 'r=1')
    # The slot image and writable C are separate. Seed the latter before launch.
    seed = ('DirMk("C:/Modern");\n'
            'U8 *appearance="appearance=1\\ntheme=light\\naccent=green\\n";\n'
            '"seed=%d\\n",FileWrite("C:/Modern/Appearance.TXT",appearance,StrLen(appearance))>0;\n')
    install.need(install.source_boot(DISK, test=seed, image=image), 'seed=1')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=gui29,drive=nv0')
    names = {1: ('date', 'denied'), 2: ('date', 'network', 'about'), 3: ()}
    for boot, scale, display, size in [(1, 1, None, (1280, 800)), (2, 2, b'1920x1080\n', (1920, 1080)),
                                       (3, 1, None, (1280, 800))]:
        shots = {n: OUT / f'{n}{scale}.ppm' for n in names[boot]}
        for path in shots.values():
            path.unlink(missing_ok=True)
        log = run_kernel.run(timeout=120, keys=scenario(boot, shots), ready=('session', 1),
                             image=image, boot_profile=b'modern\n', boot_display=display)
        (OUT / f'boot{boot}.log').write_text(log, encoding='utf-8', newline='\n')
        if 'refused: CPU lacks' in log:
            raise SystemExit(2)
        check(log, boot, shots, size)
        print(f'ok boot {boot} scale {scale}')


if __name__ == '__main__':
    main()
