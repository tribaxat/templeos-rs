"""The modern profile's display (AD11, issue #48): eight boots of the debug kernel under QEMU.

Usage: py -I tools/scripts/test_display.py

Each case boots with -accel whpx unless TOS_QEMU_ARGS says otherwise. Seven boot the modern profile
and save the screen after the kernel halts, when it shows the halt screen in the mode it chose. The
kernel logs that mode and the hash of the halt screen, and the screen dump must have that size and
that hash (FNV-1a 64 of the PPM's pixel bytes, desktop::display::Surface::hash):
  current:    no Display.TXT; the firmware's mode is kept;
  1024x768:   Display.TXT asks for 1024x768, text scale 1;
  1920x1080:  Display.TXT asks for 1920x1080, text scale 2, with CR LF;
  unoffered:  Display.TXT asks for 4000x3000, which QEMU's standard VGA does not offer; the firmware's
              mode is kept and the request is logged as not offered;
  bad:        Display.TXT holds "big"; it is logged as ignored and the firmware's mode is kept.
  explicit:   the same 1920x1080 mode with scale 1;
  bad-scale:  too little logical space for the requested scale; keep the firmware mode.
The final case boots the compatibility profile with Display.TXT asking for 1920x1080: it
reaches the desktop with the same frame buffer as the current case and logs no modern display line.
Needs TOS_TREE or extracted/TempleOS. Every boot is recorded in target/runs/. Exits 1 if any case fails.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402

GEOMETRY = re.compile(r'modern display: (\d+)x(\d+) stride (\d+) (RGB|BGR) scale (\d+), (\d+) cells, '
                      r'(\d+) pixels presented, hash ([0-9a-f]{16})$')
HALT = re.compile(r'halt screen: ([0-9]+)x([0-9]+) hash ([0-9a-f]{16})$')
# name, Display.TXT, (width, height, scale) or None for the firmware's, the pick, extra lines that must appear
CASES = [
    ('current', None, None, 'current', []),
    ('1024x768', b'1024x768', (1024, 768, 1), 'requested', []),
    ('1920x1080', b'1920x1080\r\n', (1920, 1080, 2), 'requested', []),
    ('explicit', b'1920x1080@1\n', (1920, 1080, 1), 'requested', []),
    ('bad-scale', b'1280x800@2\n', None, 'current', ['modern display: Display.TXT scale does not fit; ignored']),
    ('unoffered', b'4000x3000', None, 'current', ['modern display: Display.TXT 4000x3000 is not offered']),
    ('bad', b'big', None, 'current', ['modern display: Display.TXT is not WIDTHxHEIGHT; ignored']),
]


# The window service's frame and panel in logical pixels (desktop::win), for the AD11 and AD12 tests.
BORDER, TITLE, PANEL = 3, 24, 28


def placed(size, scale, w, h, n=1):
    """The frame's top left of window n (ids from 1) with a content of w by h on a screen of `size`
    pixels at `scale`: centred above the panel, each next one 24 lower right (desktop::win::Desk::create)."""
    sw, sh = size[0] // scale, size[1] // scale
    at = (n - 1) % 8 * 24
    dx, dy = sw - w - 2 * BORDER, sh - PANEL - h - TITLE - BORDER
    # Rust divides signed integers toward zero. Oversized windows keep the old cascade.
    x, y = max(int(dx / 2) + at, 8), max(int(dy / 2) + at, 8)
    return (min(x, dx), min(y, dy)) if min(dx, dy) >= 0 else (x, y)


def fnv(data):
    h = 0xcbf29ce484222325
    for b in data:
        h = ((h ^ b) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return h


def ppm(path):
    """Width, height and pixel bytes of a binary PPM with no comments, as QEMU's screendump writes."""
    with open(path, 'rb') as f:
        data = f.read()
    m = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', data)
    if not m:
        raise ValueError(f'{path}: not an 8-bit binary PPM')
    w, h = int(m[1]), int(m[2])
    return w, h, data[m.end():m.end() + w * h * 3]


def frame_buffer(lines):
    return next((line for line in lines if line.startswith('frame buffer: ')), None)


def main():
    os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
    out = os.path.join(run_kernel.ROOT, 'target', 'display')
    os.makedirs(out, exist_ok=True)
    failed, current_fb, current_geometry = 0, None, None
    for name, request, want, pick, extra in CASES:
        shot = os.path.join(out, name + '.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        lines = run_kernel.run(25, shot, keys=None, boot_profile=b'modern', boot_display=request).splitlines()
        problems = [w for w in ['boot profile: modern', 'halted', *extra] if w not in lines]
        if not any(line.startswith('modern display: mode ') and line.endswith(', ' + pick) for line in lines):
            problems.append('pick ' + pick)
        m = next((GEOMETRY.match(line) for line in lines if GEOMETRY.match(line)), None)
        halt = next((HALT.match(line) for line in lines if HALT.match(line)), None)
        if not m or not halt:
            problems.append('geometry or halt screen line')
        else:
            w, h, scale, digest = int(m[1]), int(m[2]), int(m[5]), int(halt[3], 16)
            if (int(halt[1]), int(halt[2])) != (w, h) or halt[3] == m[8]:
                problems.append(f'halt screen {halt[0]!r} for {w}x{h}')
            if want and (w, h, scale) != want:
                problems.append(f'chose {w}x{h} scale {scale}, wanted {want}')
            if name == 'current':
                current_geometry = (w, h, scale)
            elif not want and (w, h, scale) != current_geometry:   # a refused request keeps the current mode
                problems.append(f'chose {w}x{h} scale {scale}, unlike the current case {current_geometry}')
            if int(m[7]) != w * h:
                problems.append(f'presented {m[7]} pixels of {w * h}')
            try:
                sw, sh, pixels = ppm(shot)
                if (sw, sh) != (w, h) or fnv(pixels) != digest:
                    problems.append(f'screen {sw}x{sh} hash {fnv(pixels):016x}, logged {w}x{h} {digest:016x}')
            except (OSError, ValueError) as e:
                problems.append(f'screen dump: {e}')
        if name == 'current':
            current_fb = frame_buffer(lines)
        failed += bool(problems)
        print(f'case {name}: {"FAIL " + str(problems) if problems else "ok"}')

    lines = run_kernel.run(90, boot_display=b'1920x1080').splitlines()
    problems = [w for w in ['boot profile: compatibility (default)', 'Adam task ready'] if w not in lines]
    if any(line.startswith('modern display') for line in lines):
        problems.append('modern display line')
    if frame_buffer(lines) != current_fb or current_fb is None:
        problems.append(f'{frame_buffer(lines)!r} differs from the current case {current_fb!r}')
    failed += bool(problems)
    print(f'case compatibility: {"FAIL " + str(problems) if problems else "ok"}')
    print('failed cases:', failed)
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
