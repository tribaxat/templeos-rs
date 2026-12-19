"""GUI20 (#371): the power menu and the supervisor's power call, under QEMU only (D16).

Usage: py -I tools/scripts/test_gui20_power.py [--host | --runner]

Host tests first: `klib::sys`'s power rule, the desk's menu and the C profile file reader. Then two
boots of a development kernel whose Run.TXT supervisor is tools/fixtures/gui20/power.rs:

- scale 1, 1280x800, `unsaved`: the supervisor's bad kinds are refused (E_INVAL) and a culprit it
  starts is refused every kind (E_RIGHTS). Its window declares unsaved work. Super+Esc opens the
  menu; Shut down asks about the window; Cancel leaves the session running; Super+Esc, Shut down
  and `Shut down anyway` then commit drive C and enter ACPI S5: QEMU ends by itself.
- scale 2, 1920x1080, `clean`: the panel's Power button (Alt+P, Left, Left, Space) opens the menu
  and `Restart into the compatibility profile` is refused on this direct boot (E_IO, nothing
  written); Restart then commits drive C and resets through the FADT's reset register.

Then, with KERNEL_NVME=qemu and a release build, an installed disk (--runner skips it): its
session's menu chooses `Restart into the compatibility profile`, which saves C:/Modern/Profile.TXT
and resets; check_install.py reads the file back, and the next boot of the disk alone is the
compatibility profile. Screens go to target/gui20/. Exit 2 when the CPU check refuses, 1 on failure.
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import distribution as dist  # noqa: E402
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_install as install  # noqa: E402
from test_ad11_windows import mon  # noqa: E402
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui20')
ELF = 'Power.ELF'
DISK = 'target/gui20/disk.img'


def key(k):
    return mon(f'sendkey {k}')


def wait(line):
    return f'\x05{line}\n'


def dump(name):
    path = os.path.relpath(os.path.join(OUT, name), ROOT).replace(os.sep, '/')
    return f'\x01\x02stop\n\x02screendump {path}\n\x02cont\n'


def inputs(mode, scale):
    if mode == 'unsaved':
        return ''.join([
            wait('proc 1: gui20 ready'),
            key('meta_l-esc'), wait('shell focus power'), dump(f'menu{scale}.ppm'),
            key('ret'), wait('shell focus power ask'), dump(f'ask{scale}.ppm'),
            key('ret'), wait('shell focus none'), '\x01',          # the question starts on Cancel
            key('meta_l-esc'), wait('shell focus power'), key('ret'), wait('shell focus power ask'),
            key('up'), key('ret'),                                   # Shut down anyway
        ])
    return ''.join([
        wait('proc 1: gui20 ready'),
        key('alt-p'), wait('shell focus panel'), key('left'), key('left'), key('spc'),
        wait('shell focus power'), dump(f'menu{scale}.ppm'),
        key('down'), key('down'), key('ret'), wait('proc 1: gui20 power 2 returned -10'),
        key('meta_l-esc'), wait('shell focus power'), key('down'), key('ret'),
    ])


# Lines in order, lines that must not appear, and the result of the run.
EXPECT = {
    'unsaved': (['proc 1: gui20 culprit refused', 'win 1 unsaved 1', 'proc 1: gui20 ready',
                 'shell focus power', 'shell focus power ask', 'shell focus none', 'shell focus power',
                 'shell focus power ask', 'shell power 0', 'power 0: drive C committed',
                 'power off: S5 through PM1 control'],
                ['gui20 power 0 returned'], 'off'),
    'clean': (['proc 1: gui20 culprit refused', 'win 1 unsaved 0', 'proc 1: gui20 ready', 'shell focus power',
               'shell power 2', 'proc 1: gui20 power 2 returned -10', 'shell power 1',
               'power 1: drive C committed', 'reset: ACPI reset register'],
              ['Profile.TXT compatibility', 'power 2: drive C committed'], 'reset'),
}


def host_tests():
    for args in (['-p', 'klib', '--lib', '--', 'sys::'],
                 ['-p', 'desktop', '--lib', '--', 'gui20', 'installed_display', 'win::tests::key_names']):
        subprocess.run(['cargo', 'test', '-q', '--locked'] + args, cwd=ROOT, check=True)


def result(text):
    """The result of the run whose serial log is `text`, from its run.json (as test_power.py)."""
    digest = hashlib.sha256(text.encode('latin-1')).hexdigest()
    runs = os.path.join(ROOT, 'target/runs')
    for name in sorted(os.listdir(runs), reverse=True):
        try:
            with open(os.path.join(runs, name, 'run.json'), encoding='utf-8') as f:
                res = json.load(f).get('result', {})
        except (OSError, ValueError):
            continue
        if res.get('serial_sha256') == digest:
            return res
    return {}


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


def judge(log, mode, size, scale):
    steps, absent, end = EXPECT[mode]
    fails, pos = [], 0
    for step in steps:
        at = log.find(step, pos)
        if at < 0:
            fails.append(f'{step!r} is missing or out of order')
            break
        pos = at + len(step)
    # Cancel left the session running: one power request only, after the second question.
    if log.count('shell power ') != (1 if mode == 'unsaved' else 2):
        fails.append(f'{log.count("shell power ")} power requests')
    fails += [f'{a!r} appeared' for a in absent if a in log]
    if re.search(r'^halted|^fault 0x|panic|gui20 fail|^proc \d+ fault|reset: keyboard controller', log, re.M):
        fails.append('a fault or failure line')
    res = result(log)
    if res.get('timed_out') or res.get('qemu_exit') != 0:
        fails.append(f'QEMU did not end by itself ({end}): {res}')
    shots = [f'menu{scale}.ppm'] + ([f'ask{scale}.ppm'] if mode == 'unsaved' else [])
    for name in shots:
        shot = Path(OUT) / name
        if not shot.is_file() or ppm(shot)[:2] != size:
            fails.append(f'missing screen {name}')
    return fails


def runner(base):
    ad6.OUT = OUT
    ad6.build_fixtures({}, [(ELF, os.path.join(ROOT, 'tools', 'fixtures', 'gui20', 'power.rs'))])
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB', 'KERNEL_USB_FAULT', 'KERNEL_AD5', 'TOS_RELEASE'):
        os.environ.pop(k, None)
    for mode, scale, display, size in [('unsaved', 1, None, (1280, 800)), ('clean', 2, b'1920x1080\n', (1920, 1080))]:
        os.environ['TOS_QEMU_ARGS'] = f'{base} -machine q35 -smp 1 -nic none'
        for name in (f'menu{scale}.ppm', f'ask{scale}.ppm'):
            (Path(OUT) / name).unlink(missing_ok=True)
        log = run_kernel.run(timeout=150, keys=inputs(mode, scale), ready=('modern', 1), image=image(mode),
                             boot_profile=b'modern\n', boot_display=display)
        with open(os.path.join(OUT, f'{mode}.log'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            sys.exit(2)
        fails = judge(log, mode, size, scale)
        if fails:
            sys.stdout.write(log[-3000:])
            print(f'FAILED [{mode} scale {scale}]: ' + '; '.join(fails))
            return False
        print(f'ok   {mode} scale {scale} {size[0]}x{size[1]}')
    return True


def installed(base):
    """The installed disk: the session's compatibility restart saves the choice the next boot uses."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    img = Path(OUT) / 'TempleOS.IMG'
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        kit = Path(tmp) / 'kit'
        dist.export(kit, dist.DESKTOP)
        over = dist.overlay(kit, dist.DESKTOP, Path(tmp))
        img.write_bytes(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), str(over)]))
    install.env()
    install.DIR = OUT
    os.environ['TOS_RELEASE'] = '1'
    os.environ['TOS_QEMU_ARGS_BASE'] = base
    install.blank(DISK, '512M')
    install.need(install.source_boot(DISK, image=str(img), install_profile=b'modern\n'), 'install: done', 'r=1')
    esp = max((Path(ROOT) / run_kernel.RUNS).glob(f'*-{os.getpid()}-*')) / 'esp'
    args = (f'{base} -machine q35 -smp 1 -drive file={DISK},format=raw,if=none,id=nv0 '
            '-device nvme,serial=gui20,drive=nv0,bootindex=0')
    keys = (key('meta_l-esc') + wait('shell focus power') + key('down') + key('down') + key('ret'))
    log = run_kernel.run(timeout=150, esp=False, qemu_args=args, keys=keys, ready=('proc 1: ready session', 1))
    (Path(OUT) / 'installed.log').write_text(log, encoding='utf-8', newline='\n')
    for line in ('select: starting slot A', 'shell power 2', 'power: C:/Modern/Profile.TXT compatibility',
                 'power 2: drive C committed', 'reset: ACPI reset register'):
        install.need(log, line)
    res = result(log)
    assert not res.get('timed_out') and res.get('qemu_exit') == 0, res
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        subprocess.run(install.CHECK + ['check', DISK, str(esp / 'EFI/BOOT/BOOTX64.EFI'), str(img), tmp],
                       check=True, stdout=subprocess.DEVNULL)
        saved = (Path(tmp) / 'Modern/Profile.TXT').read_bytes()
        assert saved == b'compatibility\n', saved
    print('ok   C:/Modern/Profile.TXT compatibility')
    log = run_kernel.run(timeout=150, esp=False, qemu_args=args, keys='\x01\x02quit\n',
                         ready=('boot profile: compatibility', 1))
    (Path(OUT) / 'compat.log').write_text(log, encoding='utf-8', newline='\n')
    install.need(log, 'boot profile: C:/Modern/Profile.TXT chooses Compatibility',
                 'boot profile: compatibility')
    assert 'boot profile: modern' not in log and 'panic' not in log


def main():
    os.makedirs(OUT, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    if not runner(base):
        sys.exit(1)
    if sys.argv[1:] != ['--runner']:
        installed(base + ' -nic none')


if __name__ == '__main__':
    main()
