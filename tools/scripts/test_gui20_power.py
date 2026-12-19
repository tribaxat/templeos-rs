"""GUI20 (#371): the power menu and the supervisor's power call, under QEMU only (D16).

Usage: py -I tools/scripts/test_gui20_power.py [--host | --runner]

Host tests first: `klib::sys`'s power rule, the desk's menu and the C profile file reader. Then two
boots of a development kernel whose Run.TXT supervisor is tools/fixtures/gui20/power.rs:

- scale 1, 1280x800, `unsaved`: the supervisor's bad kinds are refused (E_INVAL) and a culprit it
  starts is refused every kind (E_RIGHTS). Its window declares unsaved work. Super+Esc opens the
  menu; Shut down asks about the window; Cancel leaves the session running; Super+Esc, Shut down
  and `Shut down anyway` then commit drive C and enter ACPI S5: QEMU ends by itself.
- scale 2, 1920x1080, `clean`: the panel's Power button (Alt+P, Left, Left, Space) opens the menu;
  Restart commits drive C and resets through the FADT's reset register.

Kind 2, GUI20's `Restart into the compatibility profile`, was removed with Adam (#775): the menu has
no such row and the supervisor's call with it is refused (E_INVAL) like any unknown kind. --runner
is accepted for compatibility and runs the same boots. Screens go to target/gui20/. Exit 2 when the
CPU check refuses, 1 on failure.
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from test_ad11_windows import mon  # noqa: E402
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui20')
ELF = 'Power.ELF'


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
        key('down'), key('ret'),
    ])


# Lines in order, lines that must not appear, and the result of the run.
EXPECT = {
    'unsaved': (['proc 1: gui20 culprit refused', 'win 1 unsaved 1', 'proc 1: gui20 ready',
                 'shell focus power', 'shell focus power ask', 'shell focus none', 'shell focus power',
                 'shell focus power ask', 'shell power 0', 'power 0: drive C committed',
                 'power off: S5 through PM1 control'],
                ['gui20 power 0 returned'], 'off'),
    'clean': (['proc 1: gui20 culprit refused', 'win 1 unsaved 0', 'proc 1: gui20 ready', 'shell focus power',
               'shell power 1', 'power 1: drive C committed', 'reset: ACPI reset register'],
              ['shell power 2', 'Profile.TXT compatibility', 'power 2: drive C committed'], 'reset'),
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
    if log.count('shell power ') != 1:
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


def main():
    os.makedirs(OUT, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    if not runner(base):
        sys.exit(1)


if __name__ == '__main__':
    main()
