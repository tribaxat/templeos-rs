"""GUI55 (#563): configurable desk keys, stored in C:/Modern/Keys.TXT through the settings store.

Usage: py -I tools/scripts/test_gui55_keys.py [--host]

Two boots share one blank journaled NVMe drive C, so the second sees what the first saved.

- scale 1, 1280x800: a granted culprit passes refused lines to call 57 (an application's Ctrl+C,
  Alt+Tab, an unknown name, a key another row has). With the keyboard only, Settings' Shortcuts
  page moves the key list from Super+K to Super+J and Close from Super+W to Super+K, then is
  refused a reset of the key list (its Super+K is taken) and Ctrl+C. The supervisor's window then
  gets the freed Super+W and Ctrl+C, Super+J opens the key list, whose Esc reaches no window, and
  Super+K asks the window to close.
- scale 2, 1920x1080: the kernel loads the changed keys at boot and the window sees them as before.
  Then Settings' Reset all restores the defaults: Super+J reaches the window, Super+W closes.

Screens of the Shortcuts page and of the key list go to target/gui55/. Exit 2 when the CPU check
refuses, 1 on failure.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import distribution as dist  # noqa: E402
import check_install  # noqa: E402
import mksdk  # noqa: E402
import mkimage  # noqa: E402
import mknvme_fixture as nvme  # noqa: E402
import redsea_mkiso  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from test_ad11_windows import mon  # noqa: E402
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui55')
ELF = 'Keys.ELF'


def rows():
    """Each changeable row's place in the Shortcuts list, read from desktop/src/win.rs."""
    with open(os.path.join(ROOT, 'desktop/src/win.rs'), encoding='utf-8') as f:
        src = f.read()
    table = re.search(r'pub const KEY_NAMES: &\[&\[u8\]\] = &\[(.*?)\n\];', src, re.S)
    if not table:
        sys.exit('test_gui55_keys.py: KEY_NAMES not found in desktop/src/win.rs')
    names = [n for n in re.findall(r'b"(\w+)"', table[1]) if n not in ('next', 'previous')]
    return {n: i for i, n in enumerate(names)}


ROWS = rows()


def key(k):
    return mon(f'sendkey {k}')


def dump(name):
    path = os.path.relpath(os.path.join(OUT, name), ROOT).replace(os.sep, '/')
    return f'\x01\x02stop\n\x02screendump {path}\n\x02cont\n'


def shortcuts(pid):
    """Opens Settings' Shortcuts page and gives its list the focus."""
    pages = ''.join(key('down') + f'\x05proc {pid}: settings page {n} focus 0\n' for n in range(1, 7))
    return (f'\x05proc {pid}: settings page 0 focus 0\n' + pages + key('tab')
            + f'\x05proc {pid}: settings page 6 focus 1\n')


def steps(pid, name, n):
    """Moves the list's selection, one redraw at a time, so PS/2 never queues more than a key."""
    return (key(name) + f'\x05proc {pid}: settings page 6 focus 1\n') * n


def saved(pid, line, result):
    return f'\x05proc {pid}: settings key {line} result {result}\n'


def inputs(mode, scale):
    if mode == 'set':
        k, c = ROWS['keys'], ROWS['close']
        return ''.join([
            shortcuts(3),
            steps(3, 'down', k), key('ret'), key('meta_l-j'), saved(3, 'key.keys=Super+J', 0),
            steps(3, 'up', k - c), key('ret'), key('meta_l-k'), saved(3, 'key.close=Super+K', 0),
            steps(3, 'down', k - c), key('backspace'), saved(3, 'key.keys=', -11),
            key('ret'), key('ctrl-c'), saved(3, 'key.keys=Ctrl+C', -8),
            dump(f'shortcuts{scale}.ppm'), key('esc'),
            '\x05proc 1: gui55 ready\n', key('meta_l-w'), key('ctrl-c'),
            key('meta_l-j'), dump(f'keylist{scale}.ppm'), key('esc'),
            key('meta_l-k'), key('q'),
        ])
    return ''.join([
        '\x05proc 1: gui55 ready\n', key('meta_l-j'), key('esc'), key('meta_l-k'), key('meta_l-w'), key('q'),
        shortcuts(2), key('tab'), '\x05proc 2: settings page 6 focus 2\n', key('ret'),
        saved(2, 'keys=default', 0), dump(f'shortcuts{scale}.ppm'), key('esc'),
        '\x05proc 1: gui55 ready\n', key('meta_l-k'), dump(f'keylist{scale}.ppm'), key('esc'),
        key('meta_l-j'), key('meta_l-w'), key('q'),
    ])


# What the supervisor's window logs, in order: Super is 8, Ctrl 2.
WINDOW = {
    'set': ['gui55 ready', 'gui55 key 8 119', 'gui55 key 2 99', 'gui55 close', 'gui55 pass'],
    'reset': ['gui55 ready', 'gui55 close', 'gui55 key 8 119', 'gui55 ready', 'gui55 key 8 106',
              'gui55 close', 'gui55 pass'],
}
DESK = {
    'set': ['desk keys default', 'desk keys key.keys=Super+J', 'desk keys key.close=Super+K key.keys=Super+J'],
    'reset': ['desk keys key.close=Super+K key.keys=Super+J', 'desk keys default'],
}


def host_tests():
    subprocess.run(['cargo', 'test', '-q', '--locked', '-p', 'klib', '-p', 'desktop', '--lib', '--', 'gui55', 'keys::',
                    'settings::', 'win::tests::key_'], cwd=ROOT, check=True)


def disk(journal_blocks=2048):
    """A blank journaled C, kept between the two boots."""
    start = mksdk.START
    volume, _ = redsea_mkiso.build_volume([], start, 8192)
    journal = start + len(volume) // 512
    # GUI56 also uses this disk and installs the editor in one transaction.
    parts = [(start, journal - 1), (journal, journal + journal_blocks - 1)]
    entries = bytearray(mksdk.gpt(nvme.BLOCKS, parts)[2])
    entries[128:144] = uuid.UUID(check_install.JOURNAL_TYPE).bytes_le
    path = os.path.join(OUT, 'c.img')
    with open(nvme.image_path(path), 'wb') as f:
        for block, data in mksdk.gpt_tables(nvme.BLOCKS, mksdk.DISK_GUID, entries).items():
            f.seek(block * 512)
            f.write(data)
        f.seek(start * 512)
        f.write(volume)
    return (f' -drive file={os.path.relpath(path, ROOT).replace(os.sep, "/")},format=raw,if=none,id=nv0'
            ' -device nvme,serial=gui55,drive=nv0')


def image(mode):
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    modern = os.path.join(over, 'Modern')
    os.makedirs(modern)
    for name in (ELF, 'Settings.ELF'):
        shutil.copyfile(os.path.join(OUT, name), os.path.join(modern, name))
    with open(os.path.join(modern, 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{ELF} {mode}\n/Modern/{ELF} culprit\n/Modern/Settings.ELF\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    path = os.path.join(OUT, f'{mode}.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, mode, size, scale):
    fails = []
    window = [m[1] for m in re.finditer(r'^proc 1: (gui55 .*?)\r?$', log, re.M) if m[1] not in ('gui55 done',)]
    if window != WINDOW[mode]:
        fails.append(f'window saw {window}, want {WINDOW[mode]}')
    desk = [m[0].rstrip('\r') for m in re.finditer(r'^desk keys .*$', log, re.M)]
    if desk != DESK[mode]:
        fails.append(f'desk keys {desk}, want {DESK[mode]}')
    if mode == 'set' and not re.search(r'^proc 2: culprit refused\r?$', log, re.M):
        fails.append('the culprit was not refused')
    if 'nvme: 1 of 2 partitions mounted' not in log:
        fails.append('drive C was not mounted')
    if re.search(r'^halted|^fault 0x|panic|gui55 fail|culprit accepted|^proc \d+ fault', log, re.M):
        fails.append('a fault or failure line')
    for name in (f'shortcuts{scale}.ppm', f'keylist{scale}.ppm'):
        shot = Path(OUT) / name
        if not shot.is_file() or ppm(shot)[:2] != size:
            fails.append(f'missing screen {name}')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    host_tests()
    if sys.argv[1:] == ['--host']:
        return
    ad6.OUT = OUT
    ad6.build_fixtures({}, [(ELF, os.path.join(ROOT, 'tools', 'fixtures', 'gui55', 'keys.rs'))])
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        kit = Path(tmp) / 'kit'
        dist.export(kit, dist.DESKTOP)
        dist.guest_sdk.build(kit, kit / 'apps/settings.rs', Path(OUT) / 'Settings.ELF')
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB', 'KERNEL_USB_FAULT', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    drive = disk()
    failed = False
    for mode, scale, display, size in [('set', 1, None, (1280, 800)), ('reset', 2, b'1920x1080\n', (1920, 1080))]:
        os.environ['TOS_QEMU_ARGS'] = f'{base} -smp 1 -nic none' + drive
        for name in (f'shortcuts{scale}.ppm', f'keylist{scale}.ppm', f'scale{scale}.ppm'):
            (Path(OUT) / name).unlink(missing_ok=True)
        log = run_kernel.run(timeout=150, shot=os.path.join(OUT, f'scale{scale}.ppm'), keys=inputs(mode, scale),
                             ready=('modern', 1), image=image(mode), boot_profile=b'modern\n',
                             boot_display=display, finish_after='proc 1: gui55 done')
        with open(os.path.join(OUT, f'scale{scale}.log'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            sys.exit(2)
        fails = judge(log, mode, size, scale)
        if fails:
            failed = True
            sys.stdout.write(log[-3000:])
            print(f'FAILED [{mode} scale {scale}]: ' + '; '.join(fails))
            break
        print(f'ok   {mode} scale {scale} {size[0]}x{size[1]}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
