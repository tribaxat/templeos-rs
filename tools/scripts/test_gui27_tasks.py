"""GUI27 (#378). Exercise the installed task manager in Eve on a disposable QEMU NVMe image.

The culprit Spin passes bad arguments to the process calls, then opens a window and spins.
Super+W asks it to close; once GUI4 marks it not responding, Ctrl+Shift+Esc opens Tasks. Two
End task requests without the confirmation end nothing; the confirmed third ends it. Then Logs
starts from the launcher and Ctrl+Shift+Esc opens the task manager again."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distribution as dist
import mkimage
import run_kernel
import test_install as install
from test_ad11_windows import mon, move
from test_display import BORDER, PANEL, TITLE, placed, ppm

ROOT = dist.ROOT
OUT = ROOT / 'target/gui27'
DISK = 'target/gui27/disk.img'
APPS = dict(dist.DESKTOP, spin='Spin')
# The hung row's name colour in tools/apps/tasks.rs.
HUNG = b'\xff\x99\x88'


def host_tests():
    tests = OUT / 'tasktest.exe'
    subprocess.run(['rustc', '--edition', '2024', '--test', ROOT / 'tools/apps/tasks.rs', '-o', tests],
                   check=True)
    subprocess.run([tests], check=True)


def build():
    tree = os.environ.get('TOS_TREE') or ROOT / 'extracted/TempleOS'
    image = OUT / 'TempleOS.IMG'
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        shutil.copyfile(ROOT / 'tools/fixtures/gui27/spin.rs', kit / 'apps/spin.rs')
        over = dist.overlay(kit, APPS, stage)
        image.write_bytes(mkimage.build_image([str(tree), str(ROOT / 'patches'), str(over)]))
    return str(image)


def key(name):
    return '\x02sendkey ' + name + '\n'


def launch(name):
    # The drawer puts the whole name typed first (GUI19).
    return key('meta_l-spc') + '\x01' + name + key('ret')


def capture(shot):
    return f'\x01\x02screendump {shot.as_posix()}\n'


def scenario(shots, size, scale):
    # Session 1, Term 2 and its shell 3 precede Spin 4 and Tasks 5. Sorted by name the rows
    # read session, shell, spin, tasks, term; Tasks starts on the session's row.
    hung = '\x05proc 5: tasks sort 0+ sel 4 rows 5 end 1 hung 4\n'
    # After the three confirmations and Logs, Tasks reopens as window 8.
    x, y = placed(size, scale, 760, 420, 8)

    def click(dx, dy):
        return (move(-4000, -4000) + move(x + dx, y + dy) + '\x01'
                + mon('mouse_button 1') + mon('mouse_button 0'))

    return ('\x01' + launch('Spin') + '\x05proc 4: spin spinning\n'
            + key('meta_l-w') + '\x05win not responding \n'
            + key('ctrl-shift-esc') + '\x05proc 1: launch Tasks\n'
            + '\x05proc 5: tasks sort \n\x01' + '1' + key('down') * 2 + hung
            + capture(shots['table'])
            + key('ret') + '\x01' + key('ret') + '\x05proc 5: tasks end 4 cancelled\n'
            + key('ret') + capture(shots['confirm']) + key('esc')
            + '\x05proc 5: tasks end 4 cancelled\n'
            + key('ret') + '\x01' + key('shift-tab') + key('ret') + '\x05proc 5: tasks end 4 0\n'
            + '\x05proc 5: tasks sort 0+ sel 5 rows 4 end 0 hung none\n' + capture(shots['ended'])
            + key('esc') + '\x05proc 5 exit 0\n'
            + launch('Logs') + '\x05proc 6: logs page 1 matches \n'
            + key('ctrl-shift-esc') + '\x05proc 7: tasks sort \n'
            + '1' + key('up') + '\x05proc 7: tasks sort 0+ sel 6 rows 5 end 1 hung none\n'
            + capture(shots['again'])
            # Click End task for Logs, cancel it, then click the title bar's close button.
            + click(BORDER + 760 - 74, TITLE + 420 - 26) + '\x05win 9 title End task\n'
            + key('esc') + '\x05proc 7: tasks end 6 cancelled\n'
            + click(BORDER + 760 - 12, TITLE // 2) + '\x05proc 7 exit 0\n\x01\x02quit\n')


def check(log, shots, size, scale):
    assert 'proc 4: spin culprit ok' in log, 'culprit'
    assert not any(s in log for s in ('panic', 'halted', 'proc.deadlock', 'grant Tasks failed',
                                      'spin culprit fail'))
    assert log.count('proc 1: launch Tasks') == 2
    ends = re.findall(r'^proc 5: tasks end 4 (\S+)\r?$', log, re.M)
    assert ends == ['cancelled', 'cancelled', '0'], ends
    ended = re.findall(r'^proc (\d+) ended by proc (\d+)', log, re.M)
    assert ended == [('4', '5')], ended
    assert log.index('proc 4 ended by proc 5') > log.rindex('tasks end 4 cancelled')
    # Only the spinner is ever marked, and never once it has ended.
    marks = re.compile(r'^proc \d+: tasks sort .* hung (.*?)\r?$', re.M)
    assert set(marks.findall(log)) == {'4', 'none'}, marks.findall(log)
    after = marks.findall(log[log.index('proc 4 ended by proc 5'):])
    assert after and set(after) == {'none'}, after
    assert 'proc 7: tasks end 6 cancelled' in log and 'proc 6 exit' not in log
    [(x, y)] = re.findall(r'^win 8 at (\d+),(\d+) size 760x420', log, re.M)
    x, y = int(x), int(y)
    assert (x, y) == placed(size, scale, 760, 420, 8)
    right = x + 760 + 2 * BORDER
    bottom = y + TITLE + 420 + BORDER
    assert x >= 0 and right * scale <= size[0], (x, right)
    assert y >= 0 and (bottom + PANEL) * scale <= size[1], (y, bottom)
    for name, path in shots.items():
        w, h, px = ppm(path)
        assert (w, h) == size, (name, w, h)
        if name in ('table', 'confirm'):
            assert px.count(HUNG) > 10, f'{name}: no (not responding) row'
        else:
            assert px.count(HUNG) == 0, f'{name}: a row is still marked'
        if name == 'again':
            # All three title glyphs must be visible on the focused frame. They are antialiased
            # masks (GUI34), so at scale 1 no pixel needs to have the full ink colour.
            for button in range(3):
                left = (right - BORDER - 3 - 18 * (button + 1)) * scale
                top = (y + 3) * scale
                bright = sum(min(px[i:i + 3]) >= 0xc0 for row in range(top, top + 18 * scale)
                             for i in range(3 * (row * w + left), 3 * (row * w + left + 18 * scale), 3))
                assert bright >= 5 * scale, (button, bright)
    print(f'ok {size[0]}x{size[1]}: culprit, spinner, two refusals, end, Logs, '
          f'reopen frame ({x},{y}) to ({right},{bottom}), End task cancelled and title close')


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    image = build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    install.env()
    install.DIR = str(OUT)
    os.environ['TOS_RELEASE'] = '1'
    os.environ['TOS_QEMU_ARGS_BASE'] = base
    install.blank(DISK, '512M')
    install.need(install.source_boot(DISK, image=image, install_profile=b'modern\n'),
                 'install: done', 'r=1')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=gui27,drive=nv0')
    for scale, display, size in [(1, None, (1280, 800)), (2, b'1920x1080\n', (1920, 1080))]:
        shots = {name: OUT / f'{name}{scale}.ppm' for name in ('table', 'confirm', 'ended', 'again')}
        for path in shots.values():
            path.unlink(missing_ok=True)
        log = run_kernel.run(timeout=120, keys=scenario(shots, size, scale), ready=('session', 1),
                             image=image, boot_profile=b'modern\n', boot_display=display)
        (OUT / f'scale{scale}.log').write_text(log, encoding='utf-8', newline='\n')
        if 'refused: CPU lacks' in log:
            raise SystemExit(2)
        check(log, shots, size, scale)


if __name__ == '__main__':
    main()
