"""AD11 windows, focus and input, issue #49 (docs/AD11-Windows.md), in modern-profile boots of the
debug kernel under QEMU at two resolutions.

Usage: py -I tools/scripts/test_ad11_windows.py

1. Builds the fixtures with rustc for x86_64-unknown-none as static PIE ELF images (D15): the
   supervisor tools/fixtures/ad11/win_sup.rs, the application win_app.rs (as "a", "b", "spin", "c" and "d")
   and the culprit win_bad.rs, all on the SDK tools/sdk/tos.rs.
2. Runs the wheel scenario at the firmware's 1280x800 (scale 1) and with Display.TXT asking
   for 1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host"; the second boot has
   a damaged Sans.TTF and no Mono.TTF on the boot volume. Once the supervisor reports "ready
   windows", the runner types keys and moves and clicks QEMU's PS/2 mouse through the monitor
   (inputs below). It minimises the spinner, saves the Alt+Tab preview with the spinner selected,
   restores it on Alt release and switches backwards to a (GUI10). Once the supervisor has started c and entered its six-second "busy" call,
   it types 13 keys for c (GUI12); once the supervisor has started d, it hovers over the spinner's
   window and resizes d by its left and top edges and its top left corner, past d's minimum size,
   and saves the screen with the pointer on d's bottom left corner and on its text area (GUI8).
   It checks the held left preview, both tiling keys, corner and top snaps and drag-away (GUI21).
   Once the supervisor logs "close", it widens the spinner, clicks its close button, waits for
   "win not responding 8", saves the screen and clicks the button again (GUI4); the screen is
   saved after the final child-window result and its screen hash.
3. The oracle is the serial log and the screen dumps: the test events windows.malformed,
   windows.input, windows.busy, windows.resize and windows.force pass, and the kernel took more than 16 input bytes (QEMU's
   keyboard queue) on interrupts during the busy call and dropped none; the culprit ends with
   fault 14 and its four windows close; the titles
   logged are exactly TITLES (GUI1); the kernel's
   counts before and after the culprit are equal (frames, files, handles, channels, queued bytes,
   windows and their pixels); the moves and resizes of the input are logged with the expected
   geometry; the pointer's shapes are logged in the order of the input (busy, the four resize
   shapes, text, arrow) and the two dumps of GUI8 show the corner's and the text bar's shapes at
   the pointer; the first boot loads the fonts, the second logs the 8x8 fallback for both faces
   (docs/AD12-Look.md) and passes the rest without a fault; the screen dump has the size of the
   frame buffer and the hash the kernel logged for its last composition; no "halted" or "panic"
   line.
4. Drops the wheel id in a third boot. The keyboard moves b after a three-byte mouse drag.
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
from test_display import fnv, placed, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad11win')
SRC = 'tools/fixtures/ad11/'
BUILDS = [('WinSup.ELF', 'win_sup.rs'), ('WinApp.ELF', 'win_app.rs'), ('WinBad.ELF', 'win_bad.rs')]
# Run.TXT: image 0 the supervisor, 1 and 2 the applications a and b, 3 the culprit, 4 the spinner.
RUN = ['/Modern/WinSup.ELF', '/Modern/WinApp.ELF a', '/Modern/WinApp.ELF b', '/Modern/WinBad.ELF',
       '/Modern/WinApp.ELF spin', '/Modern/WinApp.ELF c', '/Modern/WinApp.ELF d']
TESTS = ['windows.malformed', 'windows.input', 'windows.busy', 'windows.resize', 'windows.force',
         'windows.children']
# Every title the kernel logs (GUI1): each window starts with its image's name, and of the culprit's
# calls only the valid one on its first window takes. The grids and spinner set distinct titles.
TITLES = ['1 title WinApp', '1 title Red grid', '2 title WinApp', '2 title Green grid'] + [
    f'{w} title WinBad' for w in (3, 4, 5, 6, 7)] + [
    '3 title culprit', '8 title WinApp', '8 title Spinner', '9 title WinApp', '10 title WinApp']
TITLES += ['11 title WinSup', '11 title Parent', '12 title WinSup', '12 title Modal dialog',
           '13 title WinSup', '13 title Menu', '14 title WinSup']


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


# Window 1 is a at (ax, ay), centred (test_display.placed), and window 2 is b 24 lower right, both
# 160x100 with a frame of 166x127; the culprit's windows are gone and the spinner's window 8, 168
# lower right of a, has the focus. Positions are logical pixels.
def inputs(size, scale, *, usb=False):
    ax, ay = placed(size, scale, 160, 100)
    # USB repeats a held Tab. Exercise the same focus changes there with a short press.
    switch = mon('sendkey alt-tab') if usb else (
        mon('sendkey alt-tab 2000') + '\x05win preview 8\n' + dump(shot_path(size, 'switcher')))
    return ''.join([
        '\x05proc 1: ready windows\n', 'x',      # to the spinner, which never reads it
        mon('sendkey meta_l-down'), '\x05win focus 2\n',  # b, spinner, a in MRU order
        switch, '\x05win focus 8\n',
        mon('sendkey alt-shift-tab'), '\x05win focus 1\n',  # restored spinner, b, a: backwards to a
        'y',
        mon('sendkey alt-right'), mon('sendkey alt-down'),          # a 8 lower right
        mon('sendkey alt-shift-right'),                             # a to 168x100
        f'\x05win 1 at {ax + 8},{ay + 8} size 168x100\n',          # mouse must not overtake the keys
        move(-4000, -4000),                                         # the pointer to 0,0
        move(ax + 84, ay + 141),                                    # b's content, below a
        # The wheel over b, which has no focus (GUI9): three steps toward the user, one away.
        mon('mouse_move 0 0 -1'), mon('mouse_move 0 0 -1'), mon('mouse_move 0 0 -1'), mon('mouse_move 0 0 1'),
        mon('mouse_button 1'), mon('mouse_button 0'),               # b on top with the focus; press at 57,93
        move(0, -100),                                              # b's title bar
        mon('mouse_button 1'), move(100, 50), mon('mouse_button 0'),     # b 100,50 further
        move(105, 109),                                             # b's bottom right corner
        mon('mouse_button 1'), move(40, 20), mon('mouse_button 0'),      # b to 200x120
        'z', 'q', '\x01',                       # b reports and ends; the focus passes to a
        'q',                                    # a reports and ends
        '\x05proc 1: busy\n',                   # c has the focus; the supervisor's call has begun
        'abcdefghijkl', 'q',                    # typed during the call (GUI12); c reports and ends
    ]) + resize_inputs(size, scale, usb=usb)


def shot_path(size, what):
    return os.path.join(OUT, f'{what}-{size[0]}x{size[1]}.ppm')


def resize_points(size, scale):
    """The spinner's window 8 and d's window 10, and where the pointer is for the two dumps of GUI8:
    d's bottom left corner and a point of its text area, after the resizes of `resize_inputs`."""
    sx, sy = placed(size, scale, 64, 32, 8)
    dx, dy = placed(size, scale, 160, 100, 10)
    return (sx, sy), (dx, dy), (dx + 40, dy + 126), (dx + 73, dy + 64)


# GUI8: d (window 10, 160x100, minimum 120x80, text area 64x16 at 16,16) is at (dx, dy).
def resize_inputs(size, scale, *, usb=False):
    (sx, sy), (dx, dy), _, _ = resize_points(size, scale)
    wait = '\x01'                       # two seconds: the shape is composed before the dump
    return ''.join([
        '\x05proc 1: resize\n',          # d's window is open with the focus
        move(-4000, -4000), move(sx + 23, sy + 34),                 # the spinner's content: busy
        move(dx + 1 - sx - 23, dy + 60 - sy - 34),                  # d's left border
        mon('mouse_button 1'), move(-20, 0), mon('mouse_button 0'),  # d 20 wider to the left
        move(89, -59),                                              # d's top edge
        mon('mouse_button 1'), move(0, -10), mon('mouse_button 0'),  # d 10 higher
        move(-90, -1),                                              # d's top left corner
        mon('mouse_button 1'), move(100, 100), mon('mouse_button 0'),  # d to its minimum, 120x80
        move(-40, 36), wait, dump(shot_path(size, 'corner')),       # d's bottom left corner
        move(33, -62), wait, dump(shot_path(size, 'text')),         # d's text area
        '' if usb else snap_inputs(size, scale, dx + 73, dy + 64),
        move(-4000, -4000),                                         # the desk: the arrow
        'q',                                                        # d reports and ends
    ]) + force_inputs(size, scale)


def snap_inputs(size, scale, x, y):
    """Drag d from its title bar, then grab each tile halfway across the title."""
    width, work = size[0] // scale, size[1] // scale - 28
    mid = width // 2
    down, up = mon('mouse_button 1'), mon('mouse_button 0')
    left = f'win 10 at 0,0 size {mid - 6}x{work - 27}'
    return ''.join([
        move(-13, -34), down, move(13 - x, 134 - y),
        '\x01', dump(shot_path(size, 'snap')), up, f'\x05{left}\n',
        mon('sendkey meta_l-right'), f'\x05win 10 at {mid},0 size {mid - 6}x{work - 27}\n',
        mon('sendkey meta_l-left'), f'\x05{left}\n',
        move(mid // 2, -90), down, move(width - 1 - mid // 2, -10), up,
        f'\x05win 10 at {mid},0 size {mid - 6}x{work // 2 - 27}\n',
        move(1 - mid // 2, 10), down, move(-mid // 2, -10), up,
        f'\x05win 10 at 0,0 size {width - 6}x{work - 27}\n',
        move(0, 10), down, move(0, 100), up, f'\x05win 10 at {mid - 63},100 size 120x80\n',
    ])


def force_inputs(size, scale):
    """GUI4: the spinner (window 8; the pointer is at 0,0) widened by 200 so that its title shows,
    then its close button clicked, which queues a Close it never reads; once it is marked not
    responding the screen is saved and the button clicked again, which ends it."""
    (sx, sy), _, _, _ = resize_points(size, scale)
    x, y = placed(size, scale, 320, 180, 11)
    return ''.join([
        '\x05proc 1: close\n',
        move(sx + 68, sy + 30),                                     # the spinner's right border
        mon('mouse_button 1'), move(200, 0), mon('mouse_button 0'),  # the spinner to 264x32
        move(-13, -18),                                             # its close button, sx+255,sy+12
        mon('mouse_button 1'), mon('mouse_button 0'),               # Close, never read
        '\x05win not responding 8\n', '\x01', dump(shot_path(size, 'hung')),
        mon('mouse_button 1'), mon('mouse_button 0'),               # the second request ends it
        '\x05proc 1: modal\n', move(-4000, -4000), move(x + 1, y + 50),
        '\x01', dump(shot_path(size, 'modal')),                     # no resize cursor on the parent
        move(19, 0),
        mon('mouse_button 1'), mon('mouse_button 0'),               # blocked parent
        mon('sendkey alt-tab'), '\x01', 'm',                       # restores the modal
        '\x05proc 1: menu\n', '\x01', dump(shot_path(size, 'menu')),
        mon('mouse_button 1'), mon('mouse_button 0'),               # dismiss, no click through
    ])


def dump(path):
    return mon('screendump ' + path.replace(os.sep, '/'))


def geometry(size, scale):
    ax, ay = placed(size, scale, 160, 100)
    (sx, sy), (dx, dy), _, _ = resize_points(size, scale)
    a, b = f'{ax + 8},{ay + 8}', f'{ax + 124},{ay + 74}'
    # d's first geometry is logged at a tick, before or after its `window_set` calls.
    return [f'win 1 at {a} size 160x100', f'win 1 at {a} size 168x100', f'win 2 at {b} size 160x100',
            f'win 2 at {b} size 200x120', 'win 2 closed', 'win 1 closed', 'win 10 min 120x80',
            'win 10 text 16,16 64x16', f'win 10 at {dx - 20},{dy} size 180x100', f'win 10 at {dx - 20},{dy - 10} size 180x110',
            f'win 10 at {dx + 40},{dy + 20} size 120x80', 'win 10 closed',
            f'win 8 at {sx},{sy} size 264x32', 'win not responding 8',
            'force close: its window does not respond', 'win 8 closed', 'win not responding none']


# The pointer's shapes the GUI8 input passes through, in order; others may come between.
CURSORS = ['Busy', 'Ew', 'Ns', 'Nwse', 'Nesw', 'Text', 'Arrow']


def shapes(size, scale):
    """Failures of the two GUI8 dumps: at the hot spot the shape's white, at an offset its black edge
    (klib::win's NWSE mirrored, and TEXT), where the arrow would leave the frame or the content."""
    _, _, corner, text = resize_points(size, scale)
    fails = []
    for what, (x, y), (ox, oy) in (('corner', corner, (5, -5)), ('text', text, (-3, -7))):
        path = shot_path(size, what)
        if not os.path.exists(path):
            fails.append(f'no {what} dump')
            continue
        w, h, px = ppm(path)
        at = lambda x, y: px[(y * scale * w + x * scale) * 3:][:3]
        if at(x, y) != b'\xff\xff\xff' or at(x + ox, y + oy) != b'\0\0\0':
            fails.append(f'the {what} dump has {at(x, y).hex()} and {at(x + ox, y + oy).hex()}, not the shape')
    return fails


# The second boot has a damaged Sans.TTF and no Mono.TTF: the desk falls back to the 8x8 font
# (docs/AD12-Look.md) and everything else holds.
BAD_FONTS = {'Sans.TTF': b'\x00\x01\x00\x00 not a font'}
FALLBACK = ['modern font: Sans.TTF not a TrueType font; 8x8 fallback', 'modern font: Mono.TTF missing; 8x8 fallback']
CASES = [('1280x800 scale 1', None, (1280, 800), 1, None),
         ('1920x1080 scale 2, font fallback', b'1920x1080\n', (1920, 1080), 2, BAD_FONTS)]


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


def judge(log, shot, size, scale, fonts, *, usb=False):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((line for line in lines if line.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'test {t} did not pass' for t in TESTS if f'test\t{t}\tpass' not in log]
    if 'modern input: PS/2 keyboard and mouse on interrupts, wheel on' not in log:
        fails.append('no PS/2 input with the wheel')
    busy = re.search(r'^busy: (\d+) input bytes waiting, (\d+) dropped', log, re.M)
    if not busy or int(busy[1]) <= 16 or busy[2] != '0':
        fails.append(f'the busy call took {busy and busy[0]!r}, not more than 16 bytes with none dropped')
    culprit = re.search(r'^proc (\d+) start: image 3,', log, re.M)
    if not culprit or not re.search(rf'^proc {culprit[1]} fault 14 ', log, re.M):
        fails.append('the culprit did not end with fault 14')
    for w in (3, 4, 5, 7):
        if f'win {w} closed' not in log:
            fails.append(f'the culprit\'s window {w} was not closed')
    titles = re.findall(r'^win (\d+ title .*?)\r?$', log, re.M)
    if titles != TITLES:
        fails.append(f'titles {titles}, expected {TITLES}')
    preview = shot_path(size, 'switcher')
    if not usb and not os.path.exists(preview):
        fails.append('missing switcher dump')
    elif not usb:
        w, h, px = ppm(preview)
        # Three rows of 20 below a 22-pixel header. Sample the left inset before the titles.
        x = w // 2 - 172 * scale
        y = (h // scale - 32 - 88) // 2 + 22 + 10
        rows = [3 * ((y + i * 20) * scale * w + x) for i in range(3)]
        if (w, h) != size or [px[p:p+3].hex() == '2c5a9e' for p in rows] != [False, True, False]:
            fails.append('the middle MRU row is not the sole selection')
    changes = [line for line in log.split('ready windows')[-1].splitlines()
               if line.startswith(('win focus ', 'win minimised'))]
    if changes[:5] != ['win minimised 8', 'win focus 2', 'win minimised', 'win focus 8', 'win focus 1']:
        fails.append(f'unexpected switcher focus and restore: {changes[:5]}')
    before, after = counts(log, 'before'), counts(log, 'after')
    start, end = counts(log, 'startchild'), counts(log, 'endchild')
    if start is None or start != end:
        fails.append(f'child cleanup: {start} vs {end}')
    x, y = placed(size, scale, 320, 180, 11)
    for name, wid, dx, dy, colour in [('modal', 12, 67, 56, 'ffdc92'), ('menu', 13, 35, 32, '70c0ac')]:
        path = shot_path(size, name)
        if not os.path.exists(path):
            fails.append(f'missing {name} dump')
            continue
        w, h, px = ppm(path)
        def sample(u, v):
            offset = 3 * scale * ((y + v) * w + x + u)
            return px[offset:offset + 3].hex()
        if name == 'modal' and sample(1, 50) != '000000':
            fails.append('expected the arrow over the blocked parent edge')
        if ((w, h) != size or sample(dx + 10, dy + 32) != colour
                or sample(280, 140) != '355578'
                or f'win {wid} at {x + dx},{y + dy} size' not in log):
            fails.append(f'{name} placement or stacking')
    if before is None or before != after:
        fails.append(f'counts before {before} and after {after} the culprit differ')
    if fonts is None and 'modern font: Sans.TTF loaded' not in log:
        fails.append('the fonts did not load')
    for line in FALLBACK if fonts is not None else []:
        if line not in log:
            fails.append(f'missing {line!r}')
    cursors = re.findall(r'^win cursor (\w+)\r?$', log, re.M)
    it = iter(cursors)
    if not all(c in it for c in CURSORS):
        fails.append(f'pointer shapes {cursors}, expected {CURSORS} in order')
    fails += shapes(size, scale)
    if not usb:
        fails += check_snap(log, size, scale)
    if not os.path.exists(shot_path(size, 'hung')):
        fails.append('no dump of the spinner marked not responding')
    fails += check_geometry(log, geometry(size, scale))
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


def outline_pixels(data, size):
    """QEMU P6 captures must end exactly after the last pixel."""
    header = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', data)
    if not header or (int(header[1]), int(header[2])) != size:
        return None
    px = memoryview(data)[header.end():]
    return px if len(px) == 3 * size[0] * size[1] else None


def check_outline(size, scale, name, held):
    path = shot_path(size, name)
    if not os.path.exists(path):
        return ['missing held snap preview']
    with open(path, 'rb') as f:
        px = outline_pixels(f.read(), size)
    if px is None:
        return [f'{name}: malformed snap preview or wrong pixel count']
    w, h = size
    mid, work = w // scale // 2, h // scale - 28

    def outlined(x, y):
        start = 3 * scale * (y * w + x)
        return px[start:start + 3].hex() == '5b9bff'  # DARK.focus

    if (outlined(mid - 1, 60) != held or outlined(60, work - 1) != held
            or outlined(mid, 60) or outlined(60, work)):
        return [f'{name}: expected left half outline present={held}']
    return []


def check_snap(log, size, scale):
    fails = check_outline(size, scale, 'snap', True)
    mid, work = size[0] // scale // 2, size[1] // scale - 28
    half = f'{mid - 6}x{work - 27}'
    return fails + check_geometry(log, [
        'win 10 at -20,90 size 120x80', f'win 10 at 0,0 size {half}',
        f'win 10 at {mid},0 size {half}', f'win 10 at 0,0 size {half}',
        f'win 10 at {mid},0 size {mid - 6}x{work // 2 - 27}',
        f'win 10 at 0,0 size {2 * mid - 6}x{work - 27}',
        f'win 10 at {mid - 63},100 size 120x80', 'win 10 closed',
    ])


def check_geometry(log, expected):
    pos = 0
    for result in expected:
        at = log.find(result, pos)
        if at < 0:
            return [f'{result!r} missing or out of order']
        pos = at + len(result)
    return []


def check_mouse_reset(trace):
    """Check from mouse defaults through report enable, excluding firmware setup."""
    exchange = []
    mouse = pending = None
    with open(trace, encoding='ascii') as events:
        for line in events:
            fields = line.split()
            if fields[0] == 'ps2_write_mouse':
                command = int(fields[3])
                if command == 0xF6:
                    mouse = fields[1]
                    exchange.clear()
                if mouse == fields[1]:
                    exchange.append(('write', command))
            elif fields[0] == 'ps2_read_data':
                pending = fields[1]
            elif fields[0] == 'pckbd_kbd_read_data':
                if mouse and pending == mouse:
                    exchange.append(('read', int(fields[1], 16)))
                pending = None
    expected = []
    for command in (0xF6, 0xF3, 200, 0xF3, 100, 0xF3, 80, 0xF2):
        expected.extend([('write', command), ('read', 0xFA)])
    expected += [
        ('read', 3),
        ('write', 0xFF), ('read', 0xFA), ('read', 0xAA), ('read', 0),
        ('write', 0xF3), ('read', 0xFA), ('write', 100), ('read', 0xFA),
        ('write', 0xF4), ('read', 0xFA),
    ]
    if exchange[:len(expected)] != expected:
        sys.exit(f'FAILED: missing mouse reset or invalid replies in {trace}: {exchange[:len(expected)]}')


def main():
    pixel = b'P6\n1 1\n255\n\x00\x01\x02'
    if (outline_pixels(pixel, (1, 1)) is None
            or any(outline_pixels(bad, (1, 1)) is not None for bad in (pixel[:-1], pixel + b'\0'))):
        sys.exit('FAILED: snap preview length controls')
    build()
    img = image()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ.pop('KERNEL_FAULT', None)
    os.environ['TOS_QEMU_ARGS'] = base
    failed = False
    for name, display, size, scale, fonts in CASES:
        shot = os.path.join(OUT, f'{size[0]}x{size[1]}.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        for what in ('corner', 'text', 'hung', 'switcher', 'modal', 'menu', 'snap'):
            if os.path.exists(shot_path(size, what)):
                os.remove(shot_path(size, what))
        log = run_kernel.run(timeout=130, shot=shot, keys=inputs(size, scale),
                             ready=('windows', 1), image=img, boot_profile=b'modern\n', boot_display=display,
                             boot_fonts=fonts, finish_after=f'proc 1: test {TESTS[-1]} pass')
        fails, not_run = judge(log, shot, size, scale, fonts)
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        if fails:
            failed = True
            sys.stdout.write(log[-4000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    # A drag alone can pass even when the parser skips the fourth byte as noise.
    trace = 'target/ad11win/fallback.trace'
    if os.path.exists(trace):
        os.remove(trace)
    os.environ['TOS_QEMU_ARGS'] = base + f' -trace enable=ps2_* -trace enable=pckbd_kbd_read_data,file={trace}'
    os.environ['KERNEL_FAULT'] = 'mouse_id'
    ax, ay = placed((1280, 800), 1, 160, 100)
    dragged = f'win 2 at {ax + 124},{ay + 74} size 160x100'
    moved = f'win 2 at {ax + 132},{ay + 74} size 160x100'
    keys = ''.join([
        '\x05proc 1: ready windows\n', mon('sendkey meta_l-down'), '\x05win focus 2\n',
        move(-4000, -4000), move(ax + 84, ay + 41),
        mon('mouse_button 1'), move(100, 50), mon('mouse_button 0'),
        f'\x05{dragged}\n',
        mon('sendkey alt-right'), f'\x05{moved}\n',
        mon('quit'),
    ])
    log = run_kernel.run(timeout=130, keys=keys, ready=('windows', 1), image=img, boot_profile=b'modern\n')
    if ('PS/2 test: dropped wheel id' not in log
            or 'modern input: PS/2 keyboard and mouse on interrupts, no wheel' not in log):
        sys.exit('FAILED: expected reset to three-byte reports after lost wheel id')
    check_mouse_reset(trace)
    failures = check_geometry(log, [dragged, moved])
    if failures:
        sys.exit('FAILED: ' + '; '.join(failures))
    print('ok   reset trace, three-byte mouse drag and keyboard move after lost wheel id')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
