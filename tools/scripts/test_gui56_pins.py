"""GUI56 (#564): pinned applications and recent projects, stored in C:/Modern/Pins.TXT and
C:/Modern/Recent.TXT through the settings store, at both scales.

Usage: py -I tools/scripts/test_gui56_pins.py [--host]

Three boots share one blank journaled NVMe drive C, so each sees what the one before saved. The
supervisor is tools/fixtures/gui56/pins.rs; image 1 is the editor, installed as Edit and Pad.

- scale 1, 1280x800 (`first`): opening w/a.txt starts Edit and records the recent project w. A
  notification from the supervisor while Edit has the focus marks its task for attention. With the
  keyboard only: the panel's menu pins Edit's window (Alt+P, Right, Right, Up), the launcher's row
  menu pins Pad (Alt+Space, Down, Right), the pin menu moves Pad left. The focused task's tip shows
  its full title (screen tip1.ppm); focusing the supervisor clears its attention.
- scale 2, 1920x1080 (`second`): the kernel loads both files at boot (screen pins2.ppm). Pad's pin
  starts nothing; Edit's pin launches Edit, and the supervisor removes Pad, whose pin goes and is
  saved. The launcher's last row clears the recent projects, which is saved.
- scale 1, 640x480 (`third`): only Edit's pin and no recent project come back, so the prune and
  the clear persisted. A right click on the pin opens its menu, and Unpin is saved.

Screens go to target/gui56/. Exit 2 when the CPU check refuses, 1 on failure.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_gui55_keys as gui55  # noqa: E402
from test_ad11_windows import mon, move  # noqa: E402
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui56')
BUILDS = [('Pins.ELF', 'tools/fixtures/gui56/pins.rs'), ('Edit.ELF', 'tools/apps/edit.rs')]
PINS = 'shell store C:/Modern/Pins.TXT saved'
RECENT = 'shell store C:/Modern/Recent.TXT saved'


def key(k):
    return mon(f'sendkey {k}')


def wait(line):
    return f'\x05{line}\n'


def dump(name):
    path = os.path.relpath(os.path.join(OUT, name), ROOT).replace(os.sep, '/')
    return f'\x01\x02stop\n\x02screendump {path}\n\x02cont\n'


def panel(rights):
    """Focuses the panel and moves `rights` entries right of Apps."""
    return key('alt-p') + wait('shell focus panel') + key('right') * rights


def inputs(mode):
    if mode == 'first':
        return ''.join([
            wait('proc 1: gui56 ready'), wait('win attention 1'),
            # Edit's window is the second task: its menu is Open, Pin to panel, Close window.
            panel(2), key('up'), wait('shell focus menu'), key('down'), key('ret'), wait('shell pins Edit'),
            # The launcher's second row is Pad: its menu is Open, Pin to panel.
            key('alt-spc'), wait('shell focus launcher'), key('down'), key('right'), wait('shell focus menu'),
            key('down'), key('ret'), wait('shell pins Edit Pad'),
            # Pad's pin is the second entry: Open, Unpin, Move left, Move right.
            panel(2), key('up'), wait('shell focus menu'), key('down'), key('down'), key('ret'),
            wait('shell pins Pad Edit'),
            # Edit's task now second: its tip shows the full title.
            panel(2), dump('tip1.ppm'),
            key('right'), key('ret'), wait('win attention none'), key('q'),
        ])
    if mode == 'third':
        # Only Edit's pin came back, and no recent project. The right button on it opens its
        # menu (Open, Unpin, Move left, Move right), and Unpin empties the panel's pins.
        return ''.join([
            wait('proc 1: gui56 ready'), dump('third640.ppm'),
            move(-2000, -2000), move(90, 480 - 14), mon('mouse_button 2'), mon('mouse_button 0'),
            wait('shell focus menu'), key('down'), key('ret'), wait('shell pins none'), wait(PINS),
            panel(1), key('ret'), key('q'),
        ])
    return ''.join([
        wait('proc 1: gui56 ready'), dump('pins2.ppm'),
        # Edit's pin is the second entry: Enter launches it, and the supervisor removes Pad.
        panel(2), key('ret'), wait('proc 1: gui56 removed Pad 0\x1fshell pins Edit'),
        # The launcher: Edit, then w/a.txt (Edit), then Clear recent projects.
        key('alt-spc'), wait('shell focus launcher'), key('down'), key('down'), key('ret'),
        wait('shell recent none'), dump('cleared2.ppm'),
        # Edit's window follows its pin, then the supervisor's task.
        panel(2), key('ret'), key('q'),
    ])


# The kernel's lines each boot must show, in order.
ORDER = {
    'first': ['shell recent Edit:w/a.txt', RECENT, 'win attention 1', 'shell pins Edit', PINS,
              'shell pins Edit Pad', PINS, 'shell pins Pad Edit', PINS, 'win attention none', 'proc 1: gui56 pass'],
    'second': ['shell pins Pad Edit', 'shell recent Edit:w/a.txt', 'shell items pin:Pad pin:Edit 1',
               'shell launch Edit', 'shell pins Edit', PINS, 'proc 1: gui56 removed Pad 0',
               'shell recent none', RECENT, 'proc 1: gui56 pass'],
    # What the second boot saved: Pad's pin pruned, the history cleared.
    'third': ['shell pins Edit', 'shell recent none', 'shell items pin:Edit 1', 'shell focus menu',
              'shell pins none', PINS, 'proc 1: gui56 pass'],
}
SHOTS = {'first': ['tip1.ppm'], 'second': ['pins2.ppm', 'cleared2.ppm'], 'third': ['third640.ppm']}


def host_tests():
    subprocess.run(['cargo', 'test', '-q', '--locked', '-p', 'klib', '-p', 'desktop', '--lib', '--', 'gui56', 'pins::',
                    'win::tests::task_'], cwd=ROOT, check=True)


def build():
    look = ad6.look_args()  # Edit includes desktop/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-C', 'opt-level=2', '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)


def image(mode):
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    modern = os.path.join(over, 'Modern')
    os.makedirs(modern)
    for elf, _ in BUILDS:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(modern, elf))
    data = Path(OUT, 'Edit.ELF').read_bytes()
    with open(os.path.join(modern, 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Pins.ELF {mode} {len(data)} {zlib.crc32(data):08x}\n/Modern/Edit.ELF\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    path = os.path.join(OUT, f'{mode}.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, mode, size):
    fails = []
    at = 0
    for line in ORDER[mode]:
        m = re.compile(rf'^{re.escape(line)}\r?$', re.M).search(log, at)
        if not m:
            fails.append(f'missing {line!r} after offset {at}')
            break
        at = m.end()
    if 'nvme: 1 of 2 partitions mounted' not in log:
        fails.append('drive C was not mounted')
    if re.search(r'^halted|^fault 0x|panic|gui56 fail|launched .* failed|^proc \d+ fault|shell store .* failed',
                 log, re.M):
        fails.append('a fault or failure line')
    for name in SHOTS[mode]:
        shot = Path(OUT) / name
        if not shot.is_file() or ppm(shot)[:2] != size:
            fails.append(f'missing screen {name}')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB', 'KERNEL_USB_FAULT', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    gui55.OUT = OUT
    drive = gui55.disk().replace('serial=gui55', 'serial=gui56')
    failed = False
    boots = [('first', 1, None, (1280, 800)), ('second', 2, b'1920x1080\n', (1920, 1080)),
             ('third', 1, b'640x480\n', (640, 480))]
    for mode, scale, display, size in boots:
        os.environ['TOS_QEMU_ARGS'] = f'{base} -smp 1 -nic none' + drive
        for name in SHOTS[mode] + [f'{mode}.ppm']:
            (Path(OUT) / name).unlink(missing_ok=True)
        log = run_kernel.run(timeout=180, shot=os.path.join(OUT, f'{mode}.ppm'), keys=inputs(mode),
                             ready=('modern', 1), image=image(mode), boot_profile=b'modern\n',
                             boot_display=display, finish_after='proc 1: gui56 done')
        with open(os.path.join(OUT, f'{mode}.log'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            sys.exit(2)
        fails = judge(log, mode, size)
        if fails:
            failed = True
            sys.stdout.write(log[-3000:])
            print(f'FAILED [{mode} scale {scale}]: ' + '; '.join(fails))
            break
        print(f'ok   {mode} scale {scale} {size[0]}x{size[1]}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
