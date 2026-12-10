"""AD11 windows, focus and input, issue #49 (docs/AD11-Windows.md), in modern-profile boots of the
debug kernel under QEMU at two resolutions.

Usage: py -I tools/scripts/test_ad11_windows.py

1. Builds the fixtures with rustc for x86_64-unknown-none as static PIE ELF images (D15): the
   supervisor tools/fixtures/ad11/win_sup.rs, the application win_app.rs (as "a", "b" and "spin")
   and the culprit win_bad.rs, all on the SDK tools/sdk/tos.rs.
2. Boots the modern profile twice, at the firmware's 1280x800 (scale 1) and with Display.TXT asking
   for 1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host". Once the supervisor
   reports "ready windows", the runner types keys and moves and clicks QEMU's PS/2 mouse through the
   monitor (INPUT below); the screen is saved when the run's time is up.
3. The oracle is the serial log and the screen dump: the test events windows.malformed and
   windows.input pass; the culprit ends with fault 14 and its four windows close; the kernel's
   counts before and after the culprit are equal (frames, files, handles, channels, queued bytes,
   windows and their pixels); the moves and resizes of the input are logged with the expected
   geometry; the screen dump has the size of the frame buffer and the hash the kernel logged for
   its last composition; no "halted" or "panic" line.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from test_display import fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad11win')
SRC = 'tools/fixtures/ad11/'
BUILDS = [('WinSup.ELF', 'win_sup.rs'), ('WinApp.ELF', 'win_app.rs'), ('WinBad.ELF', 'win_bad.rs')]
# Run.TXT: image 0 the supervisor, 1 and 2 the applications a and b, 3 the culprit, 4 the spinner.
RUN = ['/Modern/WinSup.ELF', '/Modern/WinApp.ELF a', '/Modern/WinApp.ELF b', '/Modern/WinBad.ELF',
       '/Modern/WinApp.ELF spin']
TESTS = ['windows.malformed', 'windows.input']


def mon(cmd):
    return '\x02' + cmd + '\n'


def move(dx, dy):
    """Pointer motion in steps of at most 127 a side: QEMU's PS/2 mouse sends no more in one packet and
    keeps the rest of a larger move until the next input event, which then merges with it."""
    out = ''
    while dx or dy:
        sx, sy = max(-127, min(127, dx)), max(-127, min(127, dy))
        out += mon(f'mouse_move {sx} {sy}')
        dx, dy = dx - sx, dy - sy
    return out


# Window 1 is a at 16,16 and window 2 is b at 40,40, both 160x100; the culprit's windows are gone
# and the spinner's window 8 at 184,184 has the focus. Positions are logical pixels at every scale.
INPUT = ''.join([
    'x',                                    # to the spinner, which never reads it
    mon('sendkey alt-tab'),                 # a comes on top with the focus
    'y',
    mon('sendkey alt-right'), mon('sendkey alt-down'),          # a to 24,24
    mon('sendkey alt-shift-right'),                             # a to 168x100
    move(-1016, -1016),                                         # the pointer to 0,0 from the middle
    move(100, 145),                                            # b's content, below a
    mon('mouse_button 1'), mon('mouse_button 0'),               # b on top with the focus; press at 57,93
    move(0, -100),                                              # b's title bar
    mon('mouse_button 1'), move(100, 50), mon('mouse_button 0'),     # b to 140,90
    move(105, 109),                                            # b's bottom right corner, 305,204
    mon('mouse_button 1'), move(40, 20), mon('mouse_button 0'),      # b to 200x120
    'z', 'q', '\x01',                       # b reports and ends; the focus passes to a
    'q',                                    # a reports and ends
])
GEOMETRY = ['win 1 at 24,24 size 160x100', 'win 1 at 24,24 size 168x100', 'win 2 at 140,90 size 160x100',
            'win 2 at 140,90 size 200x120', 'win 2 closed', 'win 1 closed']
CASES = [('1280x800 scale 1', None, (1280, 800)), ('1920x1080 scale 2', b'1920x1080\n', (1920, 1080))]


def build():
    os.makedirs(OUT, exist_ok=True)
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-o', os.path.join(OUT, elf), SRC + src]
        subprocess.run(cmd, check=True, cwd=ROOT)


def image():
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in BUILDS:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(line + '\n' for line in RUN))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def counts(log, name):
    """The kernel's counts `name`, heap left out, with the window service's."""
    m = re.search(rf'modern counts {name}: free frames (\d+) heap \d+ (files [^\r\n]*)', log)
    w = re.search(rf'win counts {name}: ([^\r\n]*)', log)
    return (m[1], m[2], w[1]) if m and w else None


def judge(log, shot, size):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((line for line in lines if line.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'test {t} did not pass' for t in TESTS if f'test\t{t}\tpass' not in log]
    if 'modern input: PS/2 keyboard and mouse polled' not in log:
        fails.append('no PS/2 input')
    culprit = re.search(r'^proc (\d+) start: image 3,', log, re.M)
    if not culprit or not re.search(rf'^proc {culprit[1]} fault 14 ', log, re.M):
        fails.append('the culprit did not end with fault 14')
    for w in (3, 4, 5, 7):
        if f'win {w} closed' not in log:
            fails.append(f'the culprit\'s window {w} was not closed')
    before, after = counts(log, 'before'), counts(log, 'after')
    if before is None or before != after:
        fails.append(f'counts before {before} and after {after} the culprit differ')
    pos = 0
    for g in GEOMETRY:
        at = log.find(g, pos)
        if at < 0:
            fails.append(f'{g!r} missing or out of order')
        else:
            pos = at
    for bad in ('halted', 'panic'):
        if bad in log:
            fails.append(f'the log has {bad!r}')
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m:
        fails.append('no screen hash')
    elif not os.path.exists(shot):
        fails.append('no screen dump')
    else:
        w, h, px = ppm(shot)
        if (w, h) != size or f'{fnv(px):016x}' != m[-1]:
            fails.append(f'screen {w}x{h} hash {fnv(px):016x}, logged {size} {m[-1]}')
    return fails, None


def main():
    build()
    img = image()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['TOS_QEMU_ARGS'] = base
    failed = False
    for name, display, size in CASES:
        shot = os.path.join(OUT, f'{size[0]}x{size[1]}.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        log = run_kernel.run(timeout=90, shot=shot, keys=INPUT, ready=('windows', 1), image=img,
                             boot_profile=b'modern\n', boot_display=display)
        fails, not_run = judge(log, shot, size)
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        if fails:
            failed = True
            sys.stdout.write(log[-4000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
