"""AD12 desktop terminal, issue #51 (docs/AD12-Terminal.md): the terminal application runs the AD9
shell, a pipeline of the AD10 text commands, a runaway command that it cancels while another
application stays usable, a copy and paste through the clipboard, a forced restart of a shell that
does not act on a cancel, line recall, typed input, a resize, maximise and restore (GUI5), and
minimise and restore (GUI6), in modern-profile boots of the debug KERNEL_NVME=qemu kernel.

Usage: py -I tools/scripts/test_ad12_terminal.py

1. Builds tools/fixtures/ad12/term_sup.rs (the session supervisor), tools/apps/shell.rs,
   tools/apps/term.rs, tools/apps/text.rs, tools/fixtures/ad9/tool.rs, tools/fixtures/ad12/notes.rs and tools/apps/edit.rs
   as static PIE ELF images (D15).
2. For each of two scales, at the firmware's 1280x800 (scale 1) and with Display.TXT asking for
   1920x1080 (scale 2): makes target/ad12term/disk-<width>.img afresh and installs onto it with a
   compatibility boot (as test_ad7_services.py does), then boots the modern profile under
   TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"), with no network device. The supervisor
   installs the images and reports "ready ad12term"; the runner then types keys and moves and clicks
   QEMU's PS/2 mouse through the monitor (inputs below).
3. The oracle is the serial log (STEPS, in order, each a whole line or, ending in "*", the start of
   one): the terminal's transcript (`term out|err <line>`) and events, Notes' lines, the focus moves,
   `spin` still spinning while Notes answers, the cancel, the copy and both pastes, the restart,
   recall, typed input, the resize, a wheel step up and back (`term wheel -1`, `term wheel 1`, GUI9), maximise by Super+Up and the title bar's button and restore by
   a double click on the title bar and Super+Up, each logged with the window's geometry and the
   terminal's columns and rows, whose lines reflow (fewer while maximised, the same count after each
   restore), minimise by Super+Down and the title bar's minimise button, each passing the focus to
   Notes, which then takes the typed text, and restore by the terminal's task button and by the
   keyboard's panel (GUI6), and both applications ending, the terminal by a click on its title
   bar's close button (GUI3); no `draw failed`; the kernel's
   files, handles, channels, queued bytes and windows equal before and after, so the shell and every
   stage were reclaimed. Three screen dumps taken during the session must show the terminal's
   rendering (docs/AD12-Look.md): anti-aliased text, white and in its partial shades, and the red
   error line in the scrollback, then, after the resize, the field's focus outline at the new
   bottom, then, after a wheel step up, other scrollback pixels than before it, then, maximised, the field's outline at the bottom left and right of the screen above
   the panel, then, around the first minimise, the terminal's frame and content the same before and
   after, the desk where its title bar was and its task button's text dim while it is hidden, then
   the minimise button lighter and the close button red under the pointer. The final dump has the size and the hash the supervisor
   logged last. The kernel's line that the idle desk halts the processor comes before the first
   launch, while the supervisor blocks in shell_take (#508). No "halted", "panic" or fault dump. The dumps are kept as
   target/ad12term/<size>-session.ppm, <size>-resized.ppm, <size>-wheel.ppm, <size>-max.ppm, <size>-shown.ppm,
   <size>-hidden.ppm, <size>-back.ppm, <size>-minhover.ppm and <size>-close.ppm.
4. Reboot the same drive C and verify bounded recall, catalogue output and confinement,
   command changes during install and removal, nested file completion (<size>-completion.ppm)
   and GUI50 built-ins (<size>-commands.ppm).
5. Boot again for GUI65 on the same installed disk. Compare effective keys before and after a
   remap and reset, check deferred and quoted contexts and verify the scrollback's pixel rows.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU, qemu-img and rustc with the x86_64-unknown-none target.
"""
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import threading
from unittest import mock
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import distribution  # noqa: E402
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import verification  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from test_display import TITLE, BORDER, PANEL, fnv, placed, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad12term')
# ad7.install uses that module's globals and os.environ, so one install at a time.
INSTALL = threading.Lock()
IMAGES = [('TermSup.ELF', 'tools/fixtures/ad12/term_sup.rs'), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Term.ELF', 'tools/apps/term.rs'), ('Text.ELF', 'tools/apps/text.rs'),
          ('Tool.ELF', 'tools/fixtures/ad9/tool.rs'), ('Notes.ELF', 'tools/fixtures/ad12/notes.rs'),
          ('Edit.ELF', 'tools/apps/edit.rs')]
CASES = [('1280x800 scale 1', None, (1280, 800), 1), ('1920x1080 scale 2', b'1920x1080\n', (1920, 1080), 2)]
IDLE = 'modern idle: the processor halts until input'
# The terminal is window 1, centred above the panel (test_display.placed). Its scrollback starts 4
# logical pixels into the content, and its text 3 more, in rows of 16 pixels.
SIZE = (640, 400)
RESIZED = (640 - 3 * 8, 400 - 5 * 8)
ROW = 16
FG, ERR, FOCUS = b'\xe8\xea\xee', b'\xf0\x70\x70', b'\x5b\x9b\xff'   # desktop::ui FG, desktop::term ERR, ui FOCUS
CLOSE_HOT = b'\xc4\x2b\x1c'   # desktop::win CLOSE_HOT
BUTTON_HOT = b'\x55\x63\x80'   # desktop::win BUTTON_HOT
BAR_ON, DIM = b'\x3b\x45\x60', b'\x7c\x84\x94'   # desktop::win BAR_ON, desktop::ui DIM
TASK_X = 76   # desktop::win TASK_X: the first task button's left edge


def content(size, scale):
    """The terminal's content origin in logical pixels."""
    x, y = placed(size, scale, *SIZE)
    return x + BORDER, y + TITLE


def close_box(origin):
    """The resized terminal's close button (desktop::win::Window::close_box): x, y and side."""
    wx, wy = origin[0] - BORDER, origin[1] - TITLE
    return wx + RESIZED[0] + 2 * BORDER - BORDER - 3 - 18, wy + 3, 18


def maxed(size, scale):
    """A maximised window's content size: the screen above the panel less the frame (GUI5)."""
    return size[0] // scale - 2 * BORDER, size[1] // scale - PANEL - TITLE - BORDER


def grid(w, h):
    """The terminal's columns and rows in a content of w by h (tools/apps/term.rs, desktop::term)."""
    return min(256, max(1, (w - 8 - 6) // 8)), max(1, (h - 36 - 6) // ROW)
PIPELINE = 'cat notes.txt | grep error | sort | uniq'
CHARS = {'|': 'shift-backslash', '$': 'shift-4', '?': 'shift-slash'}


def mon(cmd):
    return '\x02' + cmd + '\n'


def key(name):
    return mon(f'sendkey {name}')


def typed(text):
    """Text for the runner, with the characters it has no name for sent as keys."""
    return ''.join(key(CHARS[c]) if c in CHARS else c for c in text)


def move(dx, dy):
    """Pointer motion in steps of at most 127 a side (see test_ad11_windows.py)."""
    out = ''
    while dx or dy:
        sx, sy = max(-127, min(127, dx)), max(-127, min(127, dy))
        out += mon(f'mouse_move {sx} {sy}')
        dx, dy = dx - sx, dy - sy
    return out


def dump(path):
    return mon('screendump ' + path.replace(os.sep, '/'))


WAIT = '\x01\x01'   # four seconds: an application starts, or a command gets going


def click():
    return mon('mouse_button 1') + mon('mouse_button 0')


def task1(size, scale):
    """A point on the first task button (desktop::win TASK_X, TASK_W) right of its text."""
    return TASK_X + 80, size[1] // scale - PANEL // 2


def inputs(session, resized, wheeled, maxshot, mins, closing, origin, size, scale):
    """The launcher lists Notes, Term, args, cat, grep, shell, sort, spin and uniq."""
    text_x, text_y = origin[0] + 4 + 3, origin[1] + 4 + 3
    row2 = text_y + 2 * ROW + ROW // 2   # the scrollback's third line: "error a"
    bx, by, side = close_box(origin)
    shown, hidden, back, hover = mins
    # One full display in each direction reaches the origin from every pointer position.
    home = move(-size[0], -size[1])
    return ''.join([
        key('alt-spc'), key('down'), key('ret'), WAIT,                    # Term: window 1
        typed('cd t/src\n'), typed(PIPELINE + '\n'), '\x01',
        typed('spin\n'), WAIT,                                            # runs for ever
        key('alt-spc'), key('ret'), WAIT,                                 # Notes: window 2
        'hi\n',                                                           # Notes answers
        key('alt-tab'), key('ctrl-c'), '\x01',                            # back to Term: cancel
        typed('args $?\n'), '\x01',                                       # [130]
        home, move(text_x + 1, row2),
        mon('mouse_button 1'), move(7 * 8, 0), mon('mouse_button 0'),     # select "error a"
        key('ctrl-c'),                                                    # copy
        typed('args '), key('ctrl-v'), '\n', '\x01',                      # [error][a]
        dump(session),
        key('alt-tab'), key('ctrl-v'), '\n',                              # Notes: "text hierror a"
        key('alt-tab'),
        typed('spin <notes.txt\n'), WAIT, typed('spin mark\n'),           # queued command
        # Term is the supervisor's first child. Wait until its pump has sent the queued
        # line, so Ctrl+C cannot overtake it in the same batch of keyboard events.
        '\x05proc 2: term out spin mark\n',
        key('ctrl-c'), WAIT, key('ctrl-c'), '\x01',                      # cancel each in turn
        typed('spin <notes.txt\n'), WAIT,                                 # its input is a file
        'x\n' * 16, '\x01',                                               # the shell holds 16 lines
        key('ctrl-c'), '\x01', key('ctrl-c'), WAIT,                       # unread, so a restart
        typed('args ok\n'), '\x01',
        key('up'), '\n', '\x01',                                          # recall: args ok again
        typed('sort\n'), '\x01', 'b\na\n', key('ctrl-d'), '\x01',          # typed input, then its end
        key('ctrl-c'), '\x01',                                            # no pending input remains
        key('alt-shift-left') * 3, key('alt-shift-up') * 5, '\x01',       # smaller: 456x260
        typed('cat colour'), key('up') * 2, key('down') * 2, '\n',
        '\x05proc 2: term out before?[2Jafter\n',
        typed('args small\n'), '\x01', dump(resized),
        mon('mouse_move 0 0 1'), '\x01', dump(wheeled),                  # a wheel step up (GUI9)
        mon('mouse_move 0 0 -1'), '\x01',                                # and back down
        typed('args ' + 'w' * 90 + '\n'), '\x01',                          # two lines that wrap
        key('meta_l-up'), '\x01', dump(maxshot),                          # Super+Up: maximised
        home, move(200, 10), click(), click(), '\x01',                    # a double click restores
        home, move(bx - side // 2, by + side // 2), click(), '\x01',       # the button
        key('meta_l-up'), '\x01',                                          # Super+Up restores
        home, move(*task1(size, scale)), '\x01', dump(shown),               # pointer on Term's task
        key('meta_l-down'), '\x01', dump(hidden),                         # Super+Down: Notes focused
        'yo\n', '\x01',                                                    # Notes takes the text
        click(), '\x01', dump(back),                                       # the task button restores
        home, move(bx - 2 * side + side // 2, by + side // 2), '\x01', dump(hover),  # lighter
        click(), '\x01',                                                    # the button
        key('alt-p'), key('right'), key('ret'), '\x01',                    # the panel restores
        key('alt-tab'), key('esc'), '\x01',                               # Notes ends
        home, move(bx + side // 2, by + side // 2), '\x01',                # over the close button
        dump(closing), mon('mouse_button 1'), mon('mouse_button 0'), WAIT,  # a click: Term ends
    ])


# In order; {t} is the terminal's pid, {n} Notes'. The supervisor's `launched` line is not ordered against
# the application's: starting it uses up the supervisor's slice (#466), so the application runs first.
# A step ending in "*" is the start of a line.
STEPS = [
    'proc 1: session setup ok', 'shell launch Term', 'win 1 open: proc {t}*', 'win 1 title Term',
    'proc {t}: term shell started',
    'proc {t}: term out / $ cd t/src', f'proc {{t}}: term out /t/src $ {PIPELINE}', 'proc {t}: term out error a',
    'proc {t}: term out error b', 'proc {t}: term out /t/src $ spin', 'proc {t}: term err spinning',
    'shell launch Notes', 'win 2 open: proc {n}*', 'win 2 title Notes', 'proc {n}: text hi',
    'win focus 1', 'proc {t}: term cancel', 'proc {t}: term out ^C', 'proc {t}: term out /t/src $ args $?',
    'proc {t}: term out [130]',
    'proc {t}: term copy 7: 0', 'proc {t}: term paste 7', 'proc {t}: term out /t/src $ args error a',
    'proc {t}: term out [error][a]',
    'win focus 2', 'proc {n}: paste 7', 'proc {n}: text hierror a', 'win focus 1',
    'proc {t}: term out /t/src $ spin <notes.txt', 'proc {t}: term err spinning',
    'proc {t}: term out spin mark', 'proc {t}: term cancel',
    'proc {t}: term out /t/src $ $ ?????????', 'proc {t}: term cancel',
    'proc {t}: term out /t/src $ spin <notes.txt', 'proc {t}: term err spinning',
    # The events are logged at once, the scrollback's lines after the keys of that turn.
    'proc {t}: term cancel', 'proc {t}: term out ^C', 'proc {t}: term restart', 'proc {t}: term shell started',
    'proc {t}: term out ^C', 'proc {t}: term err [shell restarted]', 'proc {t}: term out / $ args ok',
    'proc {t}: term out [ok]', 'proc {t}: term out / $ args ok', 'proc {t}: term out [ok]',
    # sort reads the typed lines, as lines, until Ctrl+D: the echo, then the sorted output.
    'proc {t}: term out / $ sort', 'proc {t}: term out b', 'proc {t}: term out a', 'proc {t}: term out a',
    'proc {t}: term out b', 'proc {t}: term cancel idle', 'proc {t}: term out / $ ^C',
    'win 1 at {wx},{wy} size ' + f'{RESIZED[0]}x{RESIZED[1]}', 'proc {t}: term out cat colour',
    'proc {t}: term out plain   build output   ' + '.' * 47 + 'GREEN',
    'proc {t}: term out READY plain', 'proc {t}: term out before?[2Jafter',
    'proc {t}: term out / $ args small',
    'proc {t}: term out [small]', 'proc {t}: term wheel -1', 'proc {t}: term wheel 1',
    'proc {t}: term out / $ args www*',
    # Maximised, restored by the double click, maximised by the button, restored by Super+Up.
    'win 1 at 0,0 size {mw}x{mh}', 'proc {t}: term size {mc}x{mr} lines *',
    'win 1 at {wx},{wy} size ' + f'{RESIZED[0]}x{RESIZED[1]}', 'proc {t}: term size {rc}x{rr} lines *',
    'win 1 at 0,0 size {mw}x{mh}', 'proc {t}: term size {mc}x{mr} lines *',
    'win 1 at {wx},{wy} size ' + f'{RESIZED[0]}x{RESIZED[1]}', 'proc {t}: term size {rc}x{rr} lines *',
    # Minimised by Super+Down, Notes takes the text, restored by the task button; minimised by the
    # title bar's button, restored by the keyboard's panel.
    'win minimised 1', 'win focus 2', 'proc {n}: text hierror ayo', 'win minimised', 'win focus 1',
    'win minimised 1', 'win focus 2', 'win minimised', 'win focus 1',
    'proc {n}: bye', 'win 2 closed', 'proc {t}: term bye', 'win 1 closed',
    'proc 1: counts after', 'win screen hash *',
]


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # the apps include desktop/src/look.rs
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)


def image(*, remap=False):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    args = []
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
        with open(os.path.join(OUT, elf), 'rb') as f:
            data = f.read()
        args.append(f'{len(data)} {zlib.crc32(data):08x}')
    # AD26 also builds its image here. Only AD12 needs a second supervisor
    # entry for the granted writer and the split-output shell.
    if remap:
        args.append(args[0])
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{IMAGES[0][0]} {" ".join(args[1:])}\n' + ''.join(f'/Modern/{e}\n' for e, _ in IMAGES[1:]))
        if remap:
            f.write(f'/Modern/{IMAGES[0][0]} remap\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def counts(log, name):
    """The kernel's counts that must return: files, handles, channels, queued bytes and windows."""
    m = re.search(rf'^modern counts {name}: .*?(files .*)$', log, re.M)
    w = re.search(rf'^win counts {name}: (.*)$', log, re.M)
    return (m[1].strip() if m else None, w[1].strip() if w else None)


def pixel(shot, x, y, scale):
    """The colour of logical pixel (x, y) of a screen dump, as 3 bytes."""
    w, _, px = shot
    i = (y * scale * w + x * scale) * 3
    return px[i:i + 3]


def colours(shot, rect, scale):
    """The set of colours in the logical rectangle (x, y, w, h) of a screen dump."""
    x0, y0, rw, rh = rect
    return {pixel(shot, x, y, scale) for y in range(y0, y0 + rh) for x in range(x0, x0 + rw)}


def minimised(mins, size, scale, origin):
    """Failures of the dumps around the first minimise (GUI6)."""
    shown, hidden, back, hover = (ppm(p) for p in mins)
    fails = []
    wx, wy = origin[0] - BORDER, origin[1] - TITLE
    frame = (wx, wy, RESIZED[0] + 2 * BORDER, RESIZED[1] + TITLE + BORDER)
    if any(pixel(shown, x, y, scale) != pixel(back, x, y, scale)
           for y in range(frame[1], frame[1] + frame[3]) for x in range(frame[0], frame[0] + frame[2])):
        fails.append('the terminal came back with other pixels or at another place')
    # Hidden: its title bar's left end shows the desk, one colour a line.
    y = wy + 12
    row = {pixel(hidden, x, y, scale) for x in range(wx + 2, wx + 100)}
    if pixel(shown, wx + 4, y, scale) != BAR_ON or len(row) != 1 or BAR_ON in row:
        fails.append(f'minimised, the title bar is still drawn: {sorted(c.hex() for c in row)[:4]}')
    # The task button's text: white while shown, no brighter than DIM while hidden.
    sh = size[1] // scale
    task = (TASK_X + 6, sh - PANEL + 8, 54, 12)
    lit = {name: max(sum(c) for c in colours(d, task, scale)) for name, d in (('shown', shown), ('hidden', hidden))}
    if not lit['hidden'] <= sum(DIM) < lit['shown']:
        fails.append(f'the task button is not dim while minimised: brightest {lit}')
    # The minimise button under the pointer is lighter (desktop::win BUTTON_HOT, #432).
    bx, by, side = close_box(origin)
    c = pixel(hover, bx - 2 * side + 1, by + 1, scale)
    if c != BUTTON_HOT:
        fails.append(f'the minimise button under the pointer is {c.hex()}, not lighter')
    return fails


def rendering(session, resized, wheeled, maxshot, mins, closing, size, scale, origin):
    """Failures of the dumps taken during the session."""
    fails = []
    for path in (session, resized, wheeled, maxshot, *mins, closing):
        if not os.path.exists(path):
            return [f'no screen dump {os.path.basename(path)}']
    s = ppm(session)
    scroll = (origin[0] + 4, origin[1] + 4, SIZE[0] - 8, SIZE[1] - 36)
    seen = colours(s, scroll, scale)
    for name, c in (('white text', FG), ('the red error line', ERR)):
        if c not in seen:
            fails.append(f'the scrollback shows no {name}')
    # Anti-aliased: the glyphs' edges are shades between the background and the text.
    if len(seen) < 8:
        fails.append(f'the scrollback has {len(seen)} colours: no anti-aliased text')
    # Line 5 is "spinning", from standard error: red at its row.
    text_x, text_y = origin[0] + 4 + 3, origin[1] + 4 + 3
    row5 = colours(s, (text_x, text_y + 5 * ROW, 8 * 8, ROW), scale)
    if ERR not in row5:
        fails.append('the "spinning" line is not drawn red')
    r = ppm(resized)
    x, y = origin[0] + 4, origin[1] + RESIZED[1] - 28 + 12   # the field's left outline, at the new bottom
    if pixel(r, x, y, scale) != FOCUS:
        fails.append(f'after the resize no field outline at {x},{y}: {pixel(r, x, y, scale).hex()}')
    # A wheel step up shows older lines: the scrollback's pixels change (GUI9).
    wd = ppm(wheeled)
    back = (origin[0] + 4, origin[1] + 4, RESIZED[0] - 8, RESIZED[1] - 36)
    if all(pixel(r, x, y, scale) == pixel(wd, x, y, scale)
           for y in range(back[1], back[1] + back[3]) for x in range(back[0], back[0] + back[2])):
        fails.append('a wheel step up did not scroll the scrollback')
    # Maximised: the field spans the screen at the bottom of the area above the panel.
    m = ppm(maxshot)
    mw, mh = maxed(size, scale)
    # GREENREADY crosses column 75. Find GREEN, then check READY and the reset
    # on the next row when narrow and the same row after reflow.
    green = b'\x70\xdb\xa0'
    for shot, (ox, oy), dims in ((r, origin, RESIZED), (m, (BORDER, TITLE), (mw, mh)),
                                  (ppm(mins[0]), origin, RESIZED)):
        cols, rows = grid(*dims)

        def span(row, col, count):
            return colours(shot, (ox + 7 + col * 8, oy + 7 + row * ROW, count * 8, ROW), scale)

        matches = [row for row in range(rows) if green in span(row, 70, 5)]
        if len(matches) != 1:
            fails.append(f'{cols} columns: expected one GREEN, got rows {matches}')
            continue
        row, col = matches[0] + 75 // cols, 75 % cols
        plain = span(row, col + 5, 6)
        if green not in span(row, col, 5) or FG not in plain or green in plain:
            fails.append(f'{cols} columns: wrong READY colour or reset')
    for x in (BORDER + 4, BORDER + mw - 5):
        y = TITLE + mh - 28 + 12
        if pixel(m, x, y, scale) != FOCUS:
            fails.append(f'maximised, no field outline at {x},{y}: {pixel(m, x, y, scale).hex()}')
    fails += minimised(mins, size, scale, origin)
    # The close button under the pointer is red (desktop::win CLOSE_HOT).
    bx, by, _ = close_box(origin)
    c = pixel(ppm(closing), bx + 1, by + 1, scale)
    if c != CLOSE_HOT:
        fails.append(f'the close button under the pointer is {c.hex()}, not red')
    return fails


def judge(log, shot, size, scale, session, resized, wheeled, maxshot, mins, closing):
    origin = content(size, scale)
    wx, wy = origin[0] - BORDER, origin[1] - TITLE
    mw, mh = maxed(size, scale)
    (mc, mr), (rc, rr) = grid(mw, mh), grid(*RESIZED)
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((line for line in lines if line.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing {need!r}' for need in ('modern input: PS/2 keyboard and mouse on interrupts',
                                              'nvme: 1 of 6 partitions mounted',
                                              'nvme: sdk: 1 of 1 partitions mounted read-only') if need not in log]
    # Until the first launch only the supervisor runs, blocked in shell_take: the idle desk halts (#508).
    ready = re.search(r'\tready\tad12term\r?$', log, re.M)
    if not ready or IDLE not in log[ready.end():].split('proc 1: launched', 1)[0]:
        fails.append(f'no {IDLE!r} while the supervisor waited in shell_take')
    pids = {}
    # The first process started after the launch, then the supervisor's line, before the next launch.
    for name, tag in (('Term', 't'), ('Notes', 'n')):
        opened = re.search(rf'^shell launch {name}\r?$(?:(?!^shell launch ).)*?^proc (\d+) start: '
                           rf'(?:(?!^shell launch ).)*?^proc 1: launched {name}\r?$', log, re.M | re.S)
        if not opened:
            return fails + [f'{name} was not launched'], None
        pids[tag] = opened[1]
    pos = 0
    for step in STEPS:
        s = step.format(**pids, wx=wx, wy=wy, mw=mw, mh=mh, mc=mc, mr=mr, rc=rc, rr=rr)
        tail = '' if s.endswith('*') else r'\r?$'
        m = re.compile('^' + re.escape(s.rstrip('*')) + tail, re.M).search(log, pos)
        if not m:
            fails.append(f'{s!r} missing or out of order')
            break
        pos = m.end()
    # spin still ran while Notes took its line: the cancel comes after.
    if not re.search(rf'term err spinning.*proc {pids["n"]}: text hi.*term cancel', log, re.S):
        fails.append('Notes did not answer while spin ran')
    # 16 typed lines echoed while the last spin held the shell.
    restart = log.rsplit(f'proc {pids["t"]}: term out /t/src $ spin <notes.txt', 1)[-1].split('term restart', 1)[0]
    if len(re.findall(rf'^proc {pids["t"]}: term out x\r?$', restart, re.M)) != 16:
        fails.append('the 16 lines typed during the second spin were not all echoed')
    # The lines reflow: fewer while maximised, since the long ones fit; the same at each restore.
    sizes = [int(n) for n in re.findall(rf'^proc {pids["t"]}: term size \d+x\d+ lines (\d+)\r?$', log, re.M)][-4:]
    if len(sizes) < 4 or not (sizes[0] == sizes[2] < sizes[1] == sizes[3]):
        fails.append(f'the line counts at maximise and restore {sizes} do not show a reflow')
    if 'draw failed' in log:
        fails.append('the window service refused a draw')
    before, after = counts(log, 'before'), counts(log, 'after')
    if None in before or before != after:
        fails.append(f'counts before {before} and after {after} differ: the shell or a stage was not reclaimed')
    for bad in ('halted', 'panic'):
        if bad in log:
            fails.append(f'the log has {bad!r}')
    if any(line.startswith('fault 0x') for line in lines):
        fails.append('the kernel dumped a fault')
    fails += rendering(session, resized, wheeled, maxshot, mins, closing, size, scale, origin)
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


def check_help(source):
    """Check actual package aliases, including optional AD10 tools and GUI55 keys."""
    examples = source.split('const EXAMPLES:', 1)[1].split('];', 1)[0]
    names = {line.split()[0] for line in re.findall(r'\(\s*"([^"]+)"\s*,', examples) if line.strip()}
    required = {name for profile in [*distribution.PROFILES.values(), distribution.OPTIONAL]
                for aliases in profile.values() for name in aliases.split()}
    missing = required - names
    if missing:
        raise ValueError(f'missing help examples: {sorted(missing)}')
    settings = (Path(ROOT) / 'tools/apps/settings.rs').read_text(encoding='utf-8')
    keys = re.findall(r'\("([^"]+)",', settings.split('const APP_KEYS:', 1)[1].split('];', 1)[0])
    shortcuts = source.split('const SHORTCUTS:', 1)[1].split('];', 1)[0]
    if not keys or any(key not in shortcuts for key in keys):
        raise ValueError('help does not cover the Settings terminal keys')


def help_status(log):
    """Only the result between this command and its contextual lookup counts."""
    _, start, tail = log.partition('proc 2: term out /t/src $ nosuch\n')
    result, end, _ = tail.partition('proc 2: term out [Help]\n')
    return bool(start and end and re.findall(r'^proc 2: term status (\d+) duration Some\(\d+\)$',
                                             result, re.M) == ['127']
                and 'term err shell: nosuch: command not found. Try help or Tab for installed names.' in result)


def help_rows(path, size, scale):
    """Compare the left 256 logical pixels of each text row, excluding the pointer and scrollbar."""
    w, h, px = ppm(path)
    if (w, h) != size:
        return []
    x, y = content(size, scale)
    rows = []
    for row in range(grid(*SIZE)[1]):
        start = ((y + 7 + row * ROW) * w + x + 7) * scale * 3
        rows.append(b''.join(px[i:i + 256 * scale * 3] for i in
                             range(start, start + w * ROW * scale * 3, w * 3)))
    return rows


def help_scrolled(initial, up, restored):
    return (len(initial) > 1 and len(set(initial)) > 4 and initial == restored
            and initial != up and initial[:-1] == up[1:])


def offline_help(img, display, tag, size, scale, qemu):
    paths = [Path(OUT) / f'{tag}-help{suffix}.ppm' for suffix in ('', '-up', '-back')]
    bindings = Path(OUT) / f'{tag}-bindings.ppm'
    full = Path(OUT) / f'{tag}-input-full.ppm'
    for path in [*paths, bindings, full]:
        path.unlink(missing_ok=True)

    def seen(event):
        return f'\x05proc 2: term {event}\n'

    keys = ''.join([
        seen('shell started'), 'cd t/src\n', seen('status 0 duration'),
        'help terminal\n', seen('out Super+Enter  Desktop: terminal'),
        key('alt-spc'), key('ret'), '\x05proc 1: key.terminal=Super+J\n',
        'help terminal\n', seen('out Super+J  Desktop: terminal'),
        key('alt-spc'), key('ret'), '\x05proc 1: key.terminal=\n',
        'help terminal\n', seen('out Super+Enter  Desktop: terminal'),
        '\x01', dump(str(bindings)),
        'spin\n', seen('err spinning'), 'ps', key('ctrl-k'), seen('help queued'),
        key('ctrl-c'), seen('status 130 duration'), seen('out   Example: ps'),
        'cat', key('ctrl-k'), key('ret'), seen('out   Example: cat hello.txt'),
        seen('out /t/src $ cat'), 'X=1 cat msg', key('ctrl-k'), seen('help queued'),
        key('ctrl-d'), seen('status 0 duration'), seen('out   Example: cat hello.txt'),
        '\n', seen('out /t/src $ X=1 cat msg'), seen('out saved'),
        'help keys\n', seen('out Shift+Up / Shift+Down'),
        'help line numbers\n', seen('out   Example: grep -in hello hello.txt'),
        'help split pane\n', seen('out Ctrl+H, Ctrl+J  Split pane'),
        'help stale\n', seen('out No matches. Try help'),
        'nosuch\n', seen('err shell: nosuch: command not found. Try help'),
        key('apostrophe'), 'echo', key('apostrophe'), ' changed >msg', key('ctrl-k'),
        seen('out   Example: echo hello'), '\x01', dump(str(paths[0])),
        key('shift-up'), '\x01', dump(str(paths[1])), key('shift-down'), '\x01', dump(str(paths[2])),
        key('ctrl-q'), '\x05proc 1: help draft and history intact\n',
        '\x05proc 9: term shell started\n', 'probe\n', '\x05proc 9: term out / $ probe\n',
        '\x05proc 9: term prompt held\n',
        'c', key('tab'), 'at msg', key('ctrl-k'), key('ret'),
        # Neither a second list nor insertion into a later draft may use the old cwd.
        # Up saves "ec" while "cat msg" is still held. Its later delivery
        # must not insert a recall step between the recalled line and "ec".
        'c', key('tab'), key('ctrl-a'), 'ec', key('tab'), key('up'),
        key('alt-spc'), key('ret'), '\x05proc 9: term out accepted\n',
        key('down'), 'ho check\n', '\x05proc 9: term out accepted\n',
        'done\n', '\x05proc 10: held input once\n',
        'lost\n', '\x05proc 9: term prompt held\n',
        'x\n' * 16, 'kept\n', '\x05proc 9: term input full\n', '\x01', dump(str(full)),
        key('alt-spc'), key('ret'), '\x05proc 9: term shell ended with 0\n', key('ctrl-q'),
    ])
    log = run_kernel.run(timeout=100, keys=keys, ready=('termhelp', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    log = log.replace('\r\n', '\n')
    (Path(OUT) / f'{tag}-help.log').write_text(log, encoding='utf-8', newline='\n')
    if 'help draft and history intact' not in log or re.search(r'^fault 0x|panic|halted|draw failed', log, re.M):
        return ['offline help did not preserve draft and history or guest failed']
    held = log.partition('proc 1: help draft and history intact\n')[2]
    rows = re.findall(r'^proc 9: term (?:out|err) (.*)$', held, re.M)
    if ('held input history intact' not in held or rows[:10] != [
            '/ $ probe', 'partial error', '[Help]', 'Print a file or read standard input.',
            '  Example: cat hello.txt', '/ $ c', 'cat', 'cd', 'clear', '/ $ cat msg']
            or rows.count('/ $ cat msg') != 1 or rows.count('/ $ c') != 1
            or 'exit during held prompt' not in held or 'term input full' not in held
            or any(row in ('x', '/ $ x', 'kept', '/ $ kept') for row in rows)):
        return [f'held prompt reordered or lost input: {rows}']
    if re.findall(r'^proc 2: term out (\S+)  Desktop: terminal$', log, re.M) != [
            'Super+Enter', 'Super+J', 'Super+Enter', 'Super+Enter']:
        return ['effective terminal shortcut did not follow remap and reset']
    wrong = 'proc 2: term status 127 duration Some(0)\n' + log.replace('term status 127 ', 'term status 0 ')
    if not help_status(log) or help_status(wrong):
        return ['nosuch did not report 127 and guidance']
    if not all(path.exists() for path in [*paths, bindings, full]):
        return ['missing help view capture']
    initial, up, restored = (help_rows(path, size, scale) for path in paths)
    if not help_scrolled(initial, up, restored) or help_scrolled(initial, initial, restored):
        return ['help did not scroll by one row and return']
    print(f'ok   {tag} offline help, remap, reset, deferred context and scroll')
    return []


def reboot(img, display, tag, size, scale, qemu):
    """Same drive C. Change the installed set while the first terminal stays open."""
    capture = os.path.join(OUT, tag + '-completion.ppm')
    commands = os.path.join(OUT, tag + '-commands.ppm')
    panes = os.path.join(OUT, tag + '-panes.ppm')
    for path in (capture, commands, panes):
        if os.path.exists(path):
            os.remove(path)
    # Term is the supervisor's first child on reboot. Synchronize with
    # its transcript so the extra commands fit the same deadline.
    def seen(event):
        return f'\x05proc 2: term {event}\n'

    keys = ''.join([
        seen('shell started'), key('up') * 3, key('down'), '\n', seen('out [small]'),
        'args draft', key('up'), key('down'), '\n', seen('out [draft]'),
        key('up'), 'ed', key('down'), '\n', seen('out [drafted]'),
        'unse', key('tab'), ' v\n', seen('out / $ unset v'),
        key('alt-spc'), key('ret'), '\x05proc 1: installed env\n',
        'en', key('tab'), '\n', seen('out cwd=/'),
        key('alt-spc'), key('ret'), '\x05proc 1: removed env\n',
        'en', key('tab'), '\n', seen('out / $ en'),
        'c', key('tab'), 'd t/src\n', seen('out / $ cd t/src'),
        'X=1 ar', key('tab'), ' assigned\n', seen('out [assigned]'),
        '>out ar', key('tab'), ' redirected\n', seen('out /t/src $ >out args redirected'),
        # Tab between the two '>' bytes must neither list names nor move the caret.
        # One Right then inserts the missing 'o' at the start of the append target.
        'args more >>ut', key('left') * 3, key('tab'), key('right'), 'o\n', seen('out /t/src $ args more >>out'),
        'cat out\n', seen('out [more]'),
        'ec', key('tab'), ' saved >msg\n', 'cat msg\n', seen('out saved'),
        'kill 0\n', 'cl', key('tab'), '\n', seen('cleared'),
        'echo fresh\n', seen('out fresh'),
        'ps\n', seen('out PID NAME'),
        'kill 1\n', seen('err shell: kill: permission denied'),
        typed('echo status $?\n'), seen('out status 1'), dump(commands),
        'args n', key('tab'), 'e', key('tab'), '\n', seen('out [new file.txt]'),
        'cat ne', key('tab'), '\n', seen('out spaced name'),
        'absent.txt', key('ctrl-g'), seen('open refused'), key('ctrl-a'),
        'notes.txt', key('shift-semicolon'), '2', key('ctrl-g'), seen('opened notes.txt:2'),
        '\x05win 2 title /t/src/notes.txt - Edit\n', key('esc'), '\x05win focus 1\n',
        key('ctrl-a'), 'echo control\n', seen('out control'),
        'args dra', key('ctrl-f'), 'control', key('ret'), key('ctrl-t'), seen('focus tab 2 pane 1'),
        'cd t\n', seen('status 0 duration'), 'cat\n', seen('out /t $ cat'),
        key('ctrl-tab'), seen('focus tab 1 pane 1'), key('ctrl-c'), seen('copy 7: 0'),
        'ft\n', seen('out [draft]'), key('ctrl-r'), 'control', key('up'), key('down'),
        key('ret'), key('ret'), seen('out control'),
        key('ctrl-j'), seen('focus tab 1 pane 2'), 'spin\n', seen('err spinning'),
        # Two seconds of spinning give the cancelled command a duration of at least 1s.
        key('ctrl-o'), key('ctrl-o'), seen('focus tab 1 pane 2'), dump(panes), '\x01',
        key('ctrl-c'), seen('status 130 duration Some('),
        key('ctrl-w'), key('ctrl-h'), seen('focus tab 1 pane 2'),
        'spin\n', seen('err spinning'), key('ctrl-w'), key('ctrl-tab'),
        'alive\n', seen('out alive'), key('ctrl-d'), seen('status 0 duration'), key('ctrl-w'),
        key('ctrl-equal'), key('ctrl-minus'), 'args missing', key('tab'), dump(capture),
        # Quit with a split whose second pane still runs spin: both shells must end.
        '\n', seen('out [missing]'), key('ctrl-j'), seen('focus tab 1 pane 2'),
        'spin\n', seen('err spinning'), key('ctrl-q'), '\x05proc 1: starting confined terminal\n',
        '\x05win focus 3\n', key('up'), 'ar', key('tab'), 'gs local\n', key('up'), '\n',
        'ps\n', 'kill 1\n', '\x01', key('ctrl-q'),
    ])
    log = run_kernel.run(timeout=100, keys=keys, ready=('termreboot', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    with open(os.path.join(OUT, tag + '-reboot.log'), 'w', newline='\n') as f:
        f.write(log)
    expected = [
        'catalogue and history bounds ok', 'term out / $ args small', 'term out [small]',
        'term out / $ args draft', 'term out [draft]', 'term out / $ args drafted', 'term out [drafted]',
        'term out / $ unset v',
        'installed env', 'term out / $ env', 'term out cwd=/', 'removed env', 'term out / $ en',
        'term out / $ c', 'term out cat', 'term out cd', 'term out clear', 'term out / $ cd t/src',
        'term out /t/src $ X=1 args assigned', 'term out [assigned]',
        'term out /t/src $ >out args redirected', 'term out /t/src $ args more >>out',
        'term out /t/src $ cat out', 'term out [redirected]', 'term out [more]',
        'term out /t/src $ echo saved >msg', 'term out /t/src $ cat msg', 'term out saved',
        'term out /t/src $ kill 0', 'term err shell: usage: kill <id>',
        'term cleared', 'term out /t/src $ echo fresh', 'term out fresh',
        'term out /t/src $ ps', 'term out PID NAME', 'term out /t/src $ kill 1',
        'term err shell: kill: permission denied', 'term out /t/src $ echo status $?', 'term out status 1',
        'term out /t/src $ args n', 'term out new file.txt', 'term out notes.txt',
        r'term out /t/src $ args new\ file.txt', 'term out [new file.txt]',
        r'term out /t/src $ cat new\ file.txt', 'term out spaced name',
        'term open refused', 'term opened notes.txt:2', 'term out control', 'term search accepted',
        'term focus tab 2 pane 1', 'term out /t $ cat', 'term focus tab 1 pane 1', 'term copy 7: 0',
        'term out [draft]', 'term search accepted', 'term out control', 'term focus tab 1 pane 2',
        'term err spinning', 'term focus tab 1 pane 1', 'term focus tab 1 pane 2',
        'term cancel', 'term focus tab 1 pane 1', 'term focus tab 1 pane 2',
        'term err spinning', 'term focus tab 1 pane 1', 'term focus tab 2 pane 1',
        'term out alive', 'term out alive', 'term focus tab 1 pane 1',
        'term out /t/src $ args missing', 'term out [missing]', 'term focus tab 1 pane 2',
        'term err spinning', 'term bye', 'quit ended every pane', 'starting confined terminal',
        'term catalogue denied', 'term history memory only', 'term out / $ args local', 'term out [local]',
        'term out / $ args local', 'term out [local]', 'term out / $ ps', 'term out PID NAME',
        'term out / $ kill 1', 'term err shell: kill: permission denied', 'history intact',
        'legacy stderr unread and closed ok',
        'echo file and closed reader ok', 'kill denied, granted, ended and stale ok',
    ]
    if 'term out /t/src $ args more >>ut' in log:
        return ['Tab listed matches inside the append operator']
    lines = iter(log.splitlines())
    for step in expected:
        if not any(re.fullmatch(r'proc \d+: ' + re.escape(step), line) for line in lines):
            return [f'reboot missing or out of order: {step}']
    normal, _, confined = log.partition('starting confined terminal')
    if not re.search(r'^proc \d+: open /t/src/notes\.txt line 2 col 1\r?$', normal, re.M):
        return ['Edit did not follow the selected diagnostic']
    if 'usage: kill' in normal.partition('term cleared')[2]:
        return ['old stderr survived clear']

    def listing(part):
        rows = part.split('term out PID NAME', 1)[1].split(' $ kill 1', 1)[0]
        return re.findall(r'^proc \d+: term out (\d+) (.*)$', rows, re.M)

    rows = listing(confined)
    if len(rows) != 1 or rows[0][1].strip() != 'shell':
        return [f'confined ps exposed {rows}']
    if not {'Term', 'shell'} <= {name.strip() for _, name in listing(normal)}:
        return ['ps did not show both Term and shell']
    if len(re.findall(r'^proc \d+: term out saved\r?$', normal, re.M)) != 1:
        return ['redirected echo leaked output']
    for code in (0, 1, 127, 130):
        if not re.search(rf'term status {code} duration Some\(\d+\)', normal):
            return [f'missing command result {code} with duration']
    if not re.search(r'term status 130 duration Some\([1-9]\d*\)', normal):
        return ['the cancelled spin did not report its elapsed seconds']
    if not all(map(os.path.exists, (capture, commands, panes))) or re.search(r'^fault 0x|panic|halted|draw failed', log, re.M):
        return ['reboot failed or missing completion capture']
    # The three visible processes, prompts and replies fit in the first
    # thirteen rows after clear. Previously the window was full.
    screen = ppm(commands)
    x, y = content(size, scale)
    if ERR not in colours(ppm(panes), (x + 327, y + 47, 70, ROW), scale):
        return ['the second pane did not display the running command']
    if FG not in colours(screen, (x + 7, y + 7, 160, ROW), scale) or len(
            colours(screen, (x + 7, y + 7 + 14 * ROW, 400, 5 * ROW), scale)) != 1:
        return ['clear did not leave fresh output at the top and empty rows below']
    print(f'ok   {tag} installed history, completion and confinement')
    return []


def latest_run():
    """ad7.latest_run, skipping a run directory that the other size's boot pruned meanwhile. The result is
    unused here; the other size's run can be the latest."""
    runs = os.path.join(ROOT, run_kernel.RUNS)
    found = []
    for name in os.listdir(runs):
        try:
            if os.path.exists(os.path.join(runs, name, 'run.json')):
                found.append((os.path.getmtime(os.path.join(runs, name)), name))
        except OSError:
            continue
    return os.path.join(runs, max(found)[1])


def display_boots(base, img, name, display, size, scale):
    """One display size's boots in order on its own installed drive C; each reads what the earlier wrote.
    Returns True when a check failed."""
    disk = f'target/ad12term/disk-{size[0]}.img'
    # ad7.install sets os.environ for its own two boots; the other size's boots pass qemu_args and the
    # KERNEL_* variables it removes were removed in main, so they are unaffected.
    with INSTALL, mock.patch.object(ad7, 'latest_run', latest_run):
        ad7.OUT, ad7.DISK = OUT, disk
        ad7.install(base)   # a fresh drive C, so the supervisor's installs start from nothing
    qemu = (f'{base} -nic none -drive file={disk},format=raw,if=none,id=nv0 '
            '-drive file=target/sdk/sdk.img,format=raw,if=none,id=sdk,readonly=on '
            '-device nvme,serial=tosterm0,id=nvme0,drive=nv0 '
            '-device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    tag = f'{size[0]}x{size[1]}'
    shot, session, resized, wheeled, maxshot, closing, *mins = (
        os.path.join(OUT, f'{tag}{s}.ppm')
        for s in ('', '-session', '-resized', '-wheel', '-max', '-close', '-shown', '-hidden', '-back',
                  '-minhover'))
    for p in (shot, session, resized, wheeled, maxshot, closing, *mins):
        if os.path.exists(p):
            os.remove(p)
    keys = inputs(session, resized, wheeled, maxshot, mins, closing, content(size, scale), size, scale)
    log = run_kernel.run(timeout=200, shot=shot, keys=keys,
                         ready=('ad12term', 1),
                         image=img, boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    with open(os.path.join(OUT, f'{tag}.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log, shot, size, scale, session, resized, wheeled, maxshot, mins, closing)
    if not_run:
        print(f'not run: {not_run}')
        sys.exit(2)
    if not fails:
        fails += reboot(img, display, tag, size, scale, qemu)
    if not fails:
        fails += offline_help(img, display, tag, size, scale, qemu)
    for line in log.splitlines():
        if re.match(r'proc \d+: (term |text |paste |bye|launched|ended)', line) or line.startswith('win focus'):
            print(f'  [{name}] {line}')
    if fails:
        print(f'FAILED [{name}]: ' + '; '.join(fails))
        return True
    print(f'ok   {name}')
    return False


def main():
    source = (Path(ROOT) / 'klib/src/shell/mod.rs').read_text(encoding='utf-8')
    check_help(source)
    try:
        check_help(source.replace('"grep -in hello hello.txt"', '""'))
    except ValueError as e:
        if str(e) != "missing help examples: ['grep']":
            raise
    else:
        raise AssertionError('accepted a missing grep example')
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    build()
    with open(os.path.join(OUT, 'help-manifest.txt'), 'w', newline='\n') as f:
        for elf, src in IMAGES:
            data = (Path(OUT) / elf).read_bytes()
            print(elf, src, len(data), f'{zlib.crc32(data):08x}', hashlib.sha256(data).hexdigest(), file=f)
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    img = image(remap=True)
    cases = [(c[0], lambda c=c: display_boots(base, img, *c)) for c in CASES]
    failed = verification.boots(cases, stop=run_kernel.STOP.set)
    if any(failed):
        sys.exit(1)
    print('test_ad12_terminal: ok')


if __name__ == '__main__':
    main()
