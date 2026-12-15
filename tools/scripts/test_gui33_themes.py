"""GUI33. Change the theme on installed C: refusals, repaint, events and persistence."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mkimage
import test_ad6_memory as ad6
import test_ad7_services as ad7
from test_display import fnv, ppm
from tos_ref import ROOT

OUT = Path(ROOT, 'target/gui33')
ELF = 'Themes.ELF'
# klib::ui's palettes: the desk's top row and the panel's bottom right pixel.
DESK = {'dark': (0x334766, 0x161A22), 'light': (0x9DB8DE, 0xE9ECF0), 'high-contrast': (0, 0)}
# Each boot reads the previous boot's theme, then each of the writer's lines changes it.
MODES = [('light', ['dark blue', 'dark blue', 'light blue', 'light green'], (1280, 800)),
         ('contrast', ['light green', 'high-contrast green'], (1920, 1080)),
         ('dark', ['high-contrast green', 'dark green', 'dark blue'], (1280, 800))]
STORED = {'light': b'settings=1\ntheme=light\naccent=green\nopen.txt=Edit\nutc_offset_minutes=0\n',
          'contrast': b'settings=1\ntheme=high-contrast\naccent=green\nopen.txt=Edit\nutc_offset_minutes=0\n',
          'dark': b'settings=1\nopen.txt=Edit\nutc_offset_minutes=0\n'}


def image(mode):
    modern = OUT / 'overlay/Modern'
    modern.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(OUT / ELF, modern / ELF)
    (modern / 'Run.TXT').write_text(f'/Modern/{ELF} {mode}\n/Modern/{ELF} writer\n', newline='\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    path = OUT / 'TempleOS.IMG'
    path.write_bytes(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), str(modern.parent)]))
    return str(path)


def pixel(w, pixels, x, y):
    i = 3 * (y * w + x)
    return pixels[i] << 16 | pixels[i + 1] << 8 | pixels[i + 2]


def main():
    ad6.OUT = ad7.OUT = str(OUT)
    ad7.DISK = 'target/gui33/disk.img'
    ad6.build_fixtures({}, [(ELF, str(Path(ROOT, 'tools/fixtures/gui33/themes.rs')))])
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    installed = ad7.install(base)
    for mode, themes, size in MODES:
        shot = str(OUT / f'{mode}.ppm')
        Path(shot).unlink(missing_ok=True)
        log = ad7.boot(base, timeout=150, image=image(mode), shot=shot, boot_profile=b'modern\n',
                       boot_display=b'1920x1080\n' if size[0] == 1920 else None,
                       ready=('modern', 1), finish_after='proc 1: gui33 done')
        w, h, pixels = ppm(shot)
        seen = [f'{t} {a}' for t, a in re.findall(r'^desk theme=(\S+) accent=(\S+)', log, re.M)]
        theme = themes[-1].split()[0]
        if (seen != themes or 'proc 1: gui33 pass' not in log
                or 'writer true changes Some(1)' not in log
                or (w, h) != size or f'win screen hash {fnv(pixels):016x}' not in log
                or re.search(r'^halted|^fault 0x|panic|gui33 fail|^proc \d+ fault', log, re.M)):
            sys.exit(f'GUI33 {mode} failed, themes {seen}\n{log[-2500:]}')
        desk = (pixel(w, pixels, w - 1, 0), pixel(w, pixels, w - 1, h - 1))
        if desk != DESK[theme]:
            sys.exit(f'GUI33 {mode}: desk {desk[0]:06x} panel {desk[1]:06x}, not {theme}')
        with tempfile.TemporaryDirectory(dir=OUT) as extracted:
            subprocess.run(ad7.CHECK + ['check', str(Path(ROOT, ad7.DISK)), *installed, extracted],
                           check=True, stdout=subprocess.DEVNULL)
            if Path(extracted, 'Modern/Settings.TXT').read_bytes() != STORED[mode]:
                sys.exit(f'wrong settings on disk after {mode}')
        print(f'GUI33 {mode} {w}x{h} pass, themes {themes}')


if __name__ == '__main__':
    main()
