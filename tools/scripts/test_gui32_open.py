"""GUI32 (#383): open files by their ending in the installed application, at both scales.
The fixture tools/fixtures/gui32/open.rs installs Edit (txt, md) and Pad (txt) from one image, passes
app_open and app_spawn bad arguments, opens w/a.txt in Edit, chooses Pad through the settings and
opens it again. See docs/AD12-Shell.md#file-types-gui32 for the cases.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from test_ad12_shell import CASES  # noqa: E402
from test_display import fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui32')
BUILDS = [('Open.ELF', 'tools/fixtures/gui32/open.rs'), ('Edit.ELF', 'tools/apps/edit.rs')]
CHECKS = ('setup', 'culprit', 'confined', 'default', 'full', 'edit', 'chosen', 'pad', 'cleared')
# What the disk keeps after a run: the md choice the fixture leaves, before the offset line.
SETTINGS = b'settings=1\nopen.md=Pad\nutc_offset_minutes=0\n'


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # Edit includes desktop/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-C', 'opt-level=2', '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)


def image():
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    sums = []
    for elf, _ in BUILDS:
        data = Path(OUT, elf).read_bytes()
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
        sums.append(f'{len(data)} {zlib.crc32(data):08x}')
    edit, sup = sums[1], sums[0]
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Open.ELF {edit} {sup}\n/Modern/Edit.ELF\n/Modern/Open.ELF writer\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, shot, size):
    """(failures, not_run)."""
    if 'refused: CPU lacks' in log:
        return [], next((ln for ln in log.splitlines() if ln.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'test gui32.{c} did not pass' for c in CHECKS if f'proc 1: test gui32.{c} pass' not in log]
    for need in ('proc 1: gui32 pass', 'writer refused true written true', 'confined refused true',
                 'nvme: 1 of 6 partitions mounted', 'settings set open.txt=Pad', 'settings set open.md=Pad',
                 'shell open Edit w/a.txt', 'shell open Pad w/a.txt', 'shell launch Pad w/a.txt',
                 'proc 1: launched Edit w/a.txt', 'proc 1: launched Pad w/a.txt'):
        if need not in log:
            fails.append(f'missing {need!r}')
    if not re.search(r'^settings set open\.txt=\r?$', log, re.M):
        fails.append('the txt choice was not cleared')
    # Nothing was queued or launched for a file no application opens.
    for bad in ('c.rs', 'README', '../a.txt', 'A.TXT'):
        if re.search(rf'^shell (open|launch) .*{re.escape(bad)}', log, re.M):
            fails.append(f'queued {bad}')
    # Each editor opened the file it was given as its argument.
    titles = re.findall(r'^win (\d+) title /w/a.txt - Edit\r?$', log, re.M)
    opened = re.findall(r'^proc (\d+): open /w/a.txt line 1 col 1\r?$', log, re.M)
    if len(titles) != 2 or len(set(opened)) != 2:
        fails.append(f'expected two editors of /w/a.txt, titles {titles} opens {opened}')
    if re.search(r'^halted|^fault 0x|panic|gui32 fail|^proc \d+ fault|draw failed', log, re.M):
        fails.append('fault, panic or failure in the log')
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m or not os.path.exists(shot):
        fails.append('no screen hash or dump')
    else:
        w, h, px = ppm(shot)
        if (w, h) != size or f'{fnv(px):016x}' != m[-1]:
            fails.append(f'screen {w}x{h} hash {fnv(px):016x}, logged {size} {m[-1]}')
    return fails, None


def check_storage(installed):
    """The stopped disk keeps the choice in the versioned file, read independently of the kernel."""
    with tempfile.TemporaryDirectory(dir=OUT) as extracted:
        subprocess.run(ad7.CHECK + ['check', os.path.join(ROOT, ad7.DISK), *installed, extracted],
                       check=True, stdout=subprocess.DEVNULL)
        got = Path(extracted, 'Modern/Settings.TXT').read_bytes()
        if got != SETTINGS:
            return [f'Settings.TXT holds {got!r}']
    return []


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    ad6.OUT = ad7.OUT = OUT
    ad7.DISK = 'target/gui32/disk.img'
    installed = ad7.install(base)
    build()
    img = image()
    failed = False
    for name, display, size, _ in CASES:
        shot = os.path.join(OUT, f'{size[0]}x{size[1]}.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        log = ad7.boot(base, timeout=150, image=img, shot=shot, boot_profile=b'modern\n', boot_display=display,
                       ready=('modern', 1), finish_after='proc 1: gui32 done')
        fails, not_run = judge(log, shot, size)
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        fails += check_storage(installed)
        for line in log.splitlines():
            if re.match(r'(proc 1: (test|launched|writer|confined)|shell (open|launch)|settings set)', line):
                print(f'  [{name}] {line}')
        if fails:
            failed = True
            sys.stdout.write(log[-4000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
