"""AD5 prototype in the kernel (issue #36): the D15 static PIE ELF run under QEMU.

Usage: py -I tools/scripts/test_ad5.py

1. Runs tools/prototypes/ad5/run.py: the host control's cases and the three image builds, including
   target/ad5/elf/proto.elf for x86_64-unknown-none, and its ELF rule checks.
2. Builds the debug kernel with KERNEL_AD5=qemu, the experimental runner of kernel/src/ad5.rs, and
   boots it once per case, each with -accel whpx unless TOS_QEMU_ARGS says otherwise, on a RAM disk
   image of the original tree, patches/ and an overlay holding Proto.ELF and Proto.TXT:
     normal:       "Hello AD5" in Proto.TXT, key a typed once the runner is ready; the three lines are
                   drawn, the status is 0, and the screen is saved to target/ad5/boot/normal.ppm;
     missing-file: no Proto.TXT; "no file" is drawn and the status is 1;
     bad-image:    Proto.ELF with its magic broken; the runner refuses it and runs nothing.
The serial log lines "ad5 text", "ad5 exit" and "ad5 load" are the oracle. Needs TOS_TREE or
extracted/TempleOS. Every boot is recorded in target/runs/. Exits 1 if any case fails.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage     # noqa: E402
import run_kernel  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad5', 'boot')
ELF = os.path.join(ROOT, 'target', 'ad5', 'elf', 'proto.elf')
TEXT = ['ad5 text 0 0: Hello AD5', 'ad5 text 0 1: press a key', 'ad5 text 0 2: key 0x0061', 'ad5 exit 0']
# name, Proto.TXT (None: none), ELF edit, keys, screenshot, lines that must appear, lines that must not
CASES = [
    ('normal', b'Hello AD5\nsecond line\n', None, 'a', True, TEXT, ['ad5 load:']),
    ('missing-file', None, None, None, False, ['ad5 text 0 0: no file', 'ad5 exit 1'], ['ad5 load:']),
    ('bad-image', b'Hi\n', (0, b'\0'), None, False, ['ad5 load: not an ELF file'], ['ad5 text', 'ad5 exit']),
]


def image(name, txt, edit):
    """A RAM disk image for one case; returns its path."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, name, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(over)
    with open(ELF, 'rb') as f:
        elf = bytearray(f.read())
    if edit:
        elf[edit[0]:edit[0] + len(edit[1])] = edit[1]
    with open(os.path.join(over, 'Proto.ELF'), 'wb') as f:
        f.write(elf)
    if txt is not None:
        with open(os.path.join(over, 'Proto.TXT'), 'wb') as f:
            f.write(txt)
    path = os.path.join(OUT, name, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def white_pixels(ppm):
    """Count of white pixels in a binary PPM screen dump."""
    with open(ppm, 'rb') as f:
        data = f.read()
    parts = data.split(b'\n', 3)   # P6, size, max, pixels
    pixels = parts[3]
    return sum(pixels[i:i + 3] == b'\xff\xff\xff' for i in range(0, len(pixels), 3))


def main():
    if subprocess.run([sys.executable, '-I', os.path.join(ROOT, 'tools/prototypes/ad5/run.py')]).returncode:
        print('run.py: FAIL')
        return 1
    os.environ['KERNEL_AD5'] = 'qemu'
    os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
    failed = 0
    for name, txt, edit, keys, shot, want, never in CASES:
        img = image(name, txt, edit)
        ppm = os.path.join(OUT, name + '.ppm') if shot else None
        if ppm and os.path.exists(ppm):
            os.remove(ppm)
        log = run_kernel.run(40 if shot else 60, ppm, keys=keys, ready=('ad5', 1), image=img)
        lines = log.splitlines()
        missing = [w for w in want if w not in lines]
        found = [n for n in never if any(line.startswith(n) for line in lines)]
        bad = missing or found
        if shot:
            white = white_pixels(ppm) if os.path.exists(ppm) else 0
            print(f'  screen {ppm}: {white} white pixels')
            bad = bad or not white
        failed += bool(bad)
        print(f'case {name}: {"FAIL" if bad else "ok"}')
        if bad:
            print('  missing:', missing, 'unexpected:', found)
            print('  ad5 lines:', [line for line in lines if line.startswith('ad5')])
    print('failed cases:', failed)
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
