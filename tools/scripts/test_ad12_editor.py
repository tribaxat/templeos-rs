"""AD12 editor and file browser, issue #52 (docs/AD12-Editor.md): browsing, opening, editing and
saving workspace files with selection, the clipboard, undo and save feedback, and search results
and compiler diagnostics that open their source line, by keyboard only, in modern-profile boots
of the debug KERNEL_NVME=qemu kernel under QEMU without a network device.

Usage: py -I tools/scripts/test_ad12_editor.py

1. Makes target/ad12edit/disk.img and installs onto it with a compatibility boot (as
   test_ad7_services.py does): drive C on QEMU's NVMe disk, with Big.TXT (70,000 bytes) in the
   file service's directory.
2. Builds tools/fixtures/ad12/edit_sup.rs (the session supervisor) and tools/apps/edit.rs (the
   editor, which includes klib/src/edit.rs, ui.rs, font.rs and shell/ beside the SDK) as static
   PIE ELF images (D15).
3. Boots the modern profile twice on that disk, at the firmware's 1280x800 (scale 1) and with
   Display.TXT asking for 1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host",
   with "-nic none". The supervisor installs the editor as Edit, writes the project w (a.txt,
   b.txt, hits.txt with two grep -n results, build.txt with a rustc diagnostic) and reports
   "ready editor"; the runner then types keys through the QEMU monitor (INPUT below).
4. The oracle is the serial log and the screen dump (STEPS): the refusal of a file over 64 KiB,
   each file opened at its line and column, copy, paste, undo, the save and its feedback, a line
   without a location, the warning before unsaved changes are dropped (by Esc, Super+W and Alt+F4,
   with a screen dump of it kept as target/ad12edit/<size>-asks.ppm), the editor closed by a click
   on its close button, the supervisor's check of the saved and the discarded file, a second
   editor started with "hits.txt:2" in /w, left open, and the screen dump's size and hash against
   the kernel's last composition; the kernel's line that the idle desk halts the processor
   (GUI11); no "halted" or "panic".
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU, qemu-img and rustc with the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from test_ad12_shell import CASES, WAIT, click, key, mon, move  # noqa: E402
from test_display import BORDER, TITLE, fnv, placed, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad12edit')
DISK = 'target/ad12edit/disk.img'
PAUSE = WAIT[0]    # two seconds
BUILDS = [('EditSup.ELF', 'tools/fixtures/ad12/edit_sup.rs'), ('Edit.ELF', 'tools/apps/edit.rs')]
FG = b'\xe8\xea\xee'   # klib::ui::FG


def keys(*names):
    return ''.join(key(n) for n in names)


# The launcher lists only Edit. The browser starts at / (Edit/, w/, Big.TXT, Zip.TXT) and in /w
# lists .., a.txt, b.txt, build.txt, hits.txt. `asked` is the screen dump taken while the editor
# asks about unsaved text after a close request. The first editor's close button (klib::win
# close_box: 18 square, 3 in from the frame's right border and its top) is clicked at its centre,
# in logical pixels.
def inputs(asked, size, k):
    wx, wy = placed(size, k, 640, 400)
    bx, by = wx + 640 + BORDER - 3 - 9, wy + 3 + 9
    return ''.join([
        keys('alt-spc', 'ret'), WAIT,                         # the editor: window 1, the browser at /
        keys('down', 'down', 'ret'),                          # Big.TXT: over 64 KiB
        keys('up', 'ret'),                                    # w/
        keys('down', 'ret'), PAUSE,                           # a.txt, the focus to the editor
        keys(*['shift-right'] * 5, 'ctrl-c'),                 # copy "alpha"
        keys('down', 'down', 'down', 'ctrl-v'),               # paste it on the empty last line
        '!', keys('ctrl-z'),                                  # undo the "!"
        keys('ctrl-s'), PAUSE,                                # save: 22 bytes; keys during the write can be lost
        keys('tab', 'down', 'down', 'down', 'ret'), PAUSE,    # hits.txt
        keys('down', 'ctrl-g'), PAUSE,                        # its second result: b.txt line 3
        keys('tab', 'up', 'ret'), PAUSE,                      # build.txt
        keys('ctrl-g'),                                       # "error[E0425]: ...": no location
        keys('down', 'ctrl-g'), PAUSE,                        # " --> /w/b.txt:7:5"
        'x', keys('shift-right', 'ctrl-x'),                   # "line x7", then cut the "7"
        keys('tab', 'ret'),                                   # open build.txt: unsaved, a warning
        keys('tab', 'meta_l-w'), PAUSE,                       # Tab withdrew it: Super+W (GUI3) warns again
        mon('screendump ' + asked.replace(os.sep, '/')),
        keys('tab', 'alt-f4'), PAUSE,                         # withdrawn again: Alt+F4 warns again
        move(-4000, -4000), move(bx, by), click(), WAIT,      # its close button, a second request: dropped
        keys('ctrl-g'), PAUSE,                                # the second editor, at hits.txt:2: b.txt line 3
        keys(*['alt-shift-left'] * 3, *['alt-shift-up'] * 3), PAUSE,  # shrink it by 24 by 24
        keys('ctrl-g'),                                       # "line 3": no location; the editor stays
    ])


# In order, per boot; {e} is the first editor's pid and {f} the second's.
# The supervisor's line after it launches the second editor; checked apart from STEPS' order.
LAUNCHED = 'proc 1: launched Edit hits.txt:2'
STEPS = [
    # The first "launched" is checked apart too: app_spawn uses up the supervisor's slice (#466).
    'shell launch Edit', 'win 1 open: proc {e}', 'win 1 title Edit',
    'proc {e}: cannot open /Big.TXT: io-error: over 64 KiB or out of resources',
    'win 1 title /w/a.txt - Edit', 'proc {e}: open /w/a.txt line 1 col 1', 'proc {e}: copy 5: 0', 'proc {e}: paste 5', 'proc {e}: undo',
    'proc {e}: saved /w/a.txt 22 bytes',
    'proc {e}: open /w/hits.txt line 1 col 1', 'proc {e}: open /w/b.txt line 3 col 1',
    'proc {e}: open /w/build.txt line 1 col 1', 'proc {e}: no location', 'proc {e}: open /w/b.txt line 7 col 5',
    'proc {e}: cut 1: 0', 'proc {e}: unsaved /w/b.txt: again to discard',
    'proc {e}: unsaved /w/b.txt: again to discard', 'proc {e}: unsaved /w/b.txt: again to discard',
    'proc {e}: bye', 'win 1 closed', 'proc 1: edit exit 0',
    'test\tedit.saved\tpass', 'test\tedit.discarded\tpass',
    # The supervisor's "launched" and the kernel's "win 2 open" may log in either order, and so
    # may "launched" and the second editor's first lines: LAUNCHED is checked apart (below).
    'win 2 title /w/hits.txt - Edit', 'proc {f}: open /w/hits.txt line 2 col 1',
    'proc {f}: open /w/b.txt line 3 col 1', 'size 616x376', 'proc {f}: no location', 'win screen hash',
]


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # the apps include klib/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-C', 'opt-level=2', '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)
    with open(os.path.join(OUT, 'Edit.ELF'), 'rb') as f:
        return f.read()


def image(app):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in BUILDS:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/EditSup.ELF {len(app)} {zlib.crc32(app):08x}\n/Modern/Edit.ELF\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, shot, size):
    """(failures, not_run)."""
    if 'refused: CPU lacks' in log:
        return [], next((ln for ln in log.splitlines() if ln.startswith('modern CPU:')), 'CPU check refused')
    fails = [] if 'test\tedit.setup\tpass' in log else ['test edit.setup did not pass']
    # The editor waits on its window and the supervisor on the editor: the idle desk halts (GUI11).
    for need in ('modern input: PS/2 keyboard and mouse on interrupts', 'nvme: 1 of 6 partitions mounted',
                 'modern idle: the processor halts until input'):
        if need not in log:
            fails.append(f'missing {need!r}')
    pids = {}
    for tag, n in (('e', 1), ('f', 2)):
        m = re.search(rf'^win {n} open: proc (\d+)', log, re.M)
        if not m:
            return fails + [f'window {n} did not open'], None
        pids[tag] = m[1]
    pos = 0
    for step in STEPS:
        s = step.format(**pids)
        at = log.find(s, pos)
        if at < 0:
            fails.append(f'{s!r} missing or out of order')
            break
        pos = at + len(s)
    # The supervisor logs this after `app_launch` returns, but the launched editor may run first
    # (the scheduler's slice, not the contract, decides), so only "after the first editor" holds.
    if log.find(LAUNCHED, log.find('test\tedit.discarded\tpass')) < 0:
        fails.append(f'{LAUNCHED!r} missing after edit.discarded')
    # edit_sup logs the first one between its "shell launch Edit" and the first editor's "edit exit".
    shell_at = log.find('shell launch Edit')
    first = shell_at >= 0 and re.compile(r'^proc 1: launched Edit\r?$', re.M).search(log, shell_at)
    if not first or log.find('proc 1: edit exit', first.end()) < 0:
        fails.append("'proc 1: launched Edit' missing between 'shell launch Edit' and 'edit exit'")
    for bad in ('halted', 'panic', 'draw failed'):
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
        # The second editor, on top, shows hits.txt in anti-aliased text (docs/AD12-Look.md):
        # white and in shades, in its text area 168 + 4 logical pixels into the content.
        k = 1 if size[0] <= 1280 else 2
        x0, y0 = placed(size, k, 640, 400, 2)
        x0, y0 = x0 + BORDER + 172, y0 + TITLE + 28
        seen = {bytes(px[((y0 + y) * k * w + (x0 + x) * k) * 3:][:3]) for y in range(300) for x in range(400)}
        if FG not in seen or len(seen) < 8:
            fails.append(f'the editor shows {len(seen)} colours, white {FG in seen}: not anti-aliased text')
    return fails, None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    img = image(build())
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=tosdesk0,drive=nv0')
    failed = False
    for name, display, size, k in CASES:
        shot, asked = (os.path.join(OUT, f'{size[0]}x{size[1]}{s}.ppm') for s in ('', '-asks'))
        for p in (shot, asked):
            if os.path.exists(p):
                os.remove(p)
        log = run_kernel.run(timeout=150, shot=shot, keys=inputs(asked, size, k), ready=('editor', 1), image=img,
                             boot_profile=b'modern\n', boot_display=display)
        fails, not_run = judge(log, shot, size)
        if not not_run and not os.path.exists(asked):
            fails.append('no screen dump of the warning after Super+W')
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        for line in log.splitlines():
            if re.match(r'(proc \d+: (open|saved|unsaved|no location|cannot|copy|paste|undo|bye|launched|edit)|'
                        r'test\tedit)', line):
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
