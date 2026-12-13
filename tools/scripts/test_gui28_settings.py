"""GUI28. Commit on installed C, fail a commit, reboot and restore UTC at scale 2."""
import os
from pathlib import Path
import re
import shutil
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mkimage
import test_ad6_memory as ad6
import test_ad7_services as ad7
from test_display import fnv, ppm
from tos_ref import ROOT

OUT = Path(ROOT, 'target/gui28')
ELF = 'Settings.ELF'


def image(mode):
    modern = OUT / 'overlay/Modern'
    modern.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(OUT / ELF, modern / ELF)
    data = (modern / ELF).read_bytes()
    (modern / 'Run.TXT').write_text(
        f'/Modern/{ELF} {mode} {len(data)} {zlib.crc32(data):08x}\n/Modern/{ELF} writer\n',
        newline='\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    path = OUT / 'TempleOS.IMG'
    path.write_bytes(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), str(modern.parent)]))
    return str(path)


def check_clock(w, h, pixels, east):
    # Verified GUI28 gallery masks. The two scales rasterize text differently.
    # Scale 1 shows 01 on March 1 at UTC+13. Scale 2 shows 12 on February 29.
    # Skip the minutes, which can advance during boot.
    scale = 2 if w == 1920 else 1
    for left, right, utc, local in [
            (-224, -207, 0x9fb6369cf1e7a31a, 0x93d54468448a40ea),
            (-181, -96, 0x28f8ed393fcc6928, 0x6cd3888dc361050b)]:
        mask = fnv(pixels[3 * ((h + y * scale) * w + w + x * scale)] > 125
                   for y in range(-22, -6) for x in range(left, right))
        if mask != (local if east else utc):
            sys.exit(f'wrong panel clock at {left}: {mask:016x}')


def main():
    ad6.OUT = ad7.OUT = str(OUT)
    ad7.DISK = 'target/gui28/disk.img'
    ad6.build_fixtures({}, [(ELF, str(Path(ROOT, 'tools/fixtures/gui28/settings.rs')))])
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none -rtc base=2024-02-29T12:00:00'
    ad7.install(base)
    for mode, offsets, size in [('initial', ['0', '780'], (1280, 800)),
                                ('fail', ['780'], (1280, 800)),
                                ('reboot', ['780', '0'], (1920, 1080))]:
        shot = str(OUT / f'{mode}.ppm')
        Path(shot).unlink(missing_ok=True)
        log = ad7.boot(base, fault='io' if mode == 'fail' else None, timeout=150, image=image(mode), shot=shot,
                       boot_profile=b'modern\n', boot_display=b'1920x1080\n' if mode == 'reboot' else None,
                       ready=('modern', 1), finish_after='proc 1: gui28 done')
        w, h, pixels = ppm(shot)
        if (re.findall(r'^desk utc_offset_minutes=(-?\d+)', log, re.M) != offsets
                or 'proc 1: gui28 pass' not in log
                or (mode == 'initial' and 'proc 1: confined pass' not in log)
                or (mode == 'fail' and 'journal: fault io fails a write' not in log)
                or 'nvme: 1 of 6 partitions mounted' not in log
                or (w, h) != size or f'win screen hash {fnv(pixels):016x}' not in log
                or re.search(r'^halted|^fault 0x|panic|gui28 fail|^proc \d+ fault', log, re.M)):
            sys.exit(f'GUI28 {mode} failed\n{log[-2500:]}')
        check_clock(w, h, pixels, offsets[-1] == '780')
        print(f'GUI28 {mode} {w}x{h} pass, offsets {offsets}')


if __name__ == '__main__':
    main()
