"""Exercise installed Edit and its modal children on the same NVMe disk at both scales.
See docs/AD12-Editor.md for the input sequence, disk checks and screenshot oracles.
"""
import os
import re
import shutil
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import check_install  # noqa: E402
import run_kernel  # noqa: E402
import verification  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from test_ad12_shell import CASES, WAIT, click, key, mon, move  # noqa: E402
from test_display import BORDER, TITLE, fnv, placed, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad12edit')
DISK = 'target/ad12edit/disk.img'
DRAFTS = ('prepare', 'cut', 'absent', 'replay', 'fragment', 'seed', 'collision', 'orphans')
PAUSE = WAIT[0]    # two seconds
BUILDS = [('EditSup.ELF', 'tools/fixtures/ad12/edit_sup.rs'), ('Edit.ELF', 'tools/apps/edit.rs')]
FG = b'\xe8\xea\xee'   # desktop::ui::FG
RECENT = 4   # logged frames the final dump may match; one followed it in #749's failure


def keys(*names):
    return ''.join(key(n) for n in names)


def inputs(asked, size, k):
    wx, wy = placed(size, k, 640, 400)
    bx, by = wx + 640 + BORDER - 3 - 9, wy + 3 + 9
    save_as = key('ctrl-shift-s') + PAUSE
    return ''.join([
        keys('alt-spc', 'ret'), WAIT,
        # The recovery boot added EditDrafts beside Edit and w.
        keys('down', 'down', 'down', 'ret'), PAUSE, key('ret'),  # Big.TXT
        key('ctrl-o'), PAUSE, keys('down', 'down', 'ret'), PAUSE,  # w/
        mon('screendump ' + asked.replace('-asks', '-open').replace(os.sep, '/')),
        keys('down', 'ret'), PAUSE,                             # a.txt
        keys(*['shift-right'] * 5, 'ctrl-c'),
        keys('down', 'down', 'down', 'ctrl-v'), '!', keys('ctrl-z', 'ctrl-s'), PAUSE,
        key('ctrl-o'), PAUSE, keys('tab'), 'hits.txt\n', PAUSE,
        keys('down', 'ctrl-g'), PAUSE,
        key('ctrl-o'), PAUSE, keys('tab'), 'build.txt\n', PAUSE,
        keys('ctrl-g', 'down', 'ctrl-g'), PAUSE,
        'x', keys('shift-right', 'ctrl-x'),
        key('ctrl-o'), PAUSE, keys('down', 'ret'), PAUSE, key('esc'),  # dirty Open cancelled
        key('meta_l-w'), PAUSE,
        move(-4000, -4000), move(wx + 72, wy + TITLE + 34), click(), 'z',
        mon('screendump ' + asked.replace(os.sep, '/')),
        key('alt-f4'), PAUSE,                                  # closes only the modal
        save_as, 'missing/file\n', PAUSE, key('ret'),           # no parent
        save_as, 'b.txt\n', PAUSE, key('ret'),                  # default Cancel
        save_as, 'copy.txt\n', PAUSE, 'y',                      # focus and cursor restored
        save_as, 'copy.txt\n', PAUSE, keys('tab', 'ret'), PAUSE,
        'q', key('alt-f4'), PAUSE, key('esc'),
        move(-4000, -4000), move(bx, by), click(), PAUSE,
        keys('shift-tab', 'ret'), WAIT,                         # explicit Discard
        key('ctrl-g'), PAUSE,
        keys(*['alt-shift-left'] * 3, *['alt-shift-up'] * 3), PAUSE,
        key('ctrl-g'),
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
    'proc {e}: cut 1: 0', 'proc {e}: unsaved /w/b.txt', 'title Unsaved changes',
    'proc {e}: unsaved /w/b.txt', 'title Unsaved changes',
    'title Save As', 'proc {e}: save failed /w/missing/file: not-found', 'title Edit - Error',
    'title Save As', 'title Replace file', 'title Save As', 'proc {e}: saved /w/copy.txt 63 bytes',
    'title Save As', 'title Replace file', 'proc {e}: saved /w/copy.txt 64 bytes',
    'proc {e}: unsaved /w/copy.txt', 'proc {e}: unsaved /w/copy.txt',
    'proc {e}: bye', 'win 1 closed', 'proc 1: edit exit 0',
    'test\tedit.saved\tpass', 'test\tedit.discarded\tpass', 'test\tedit.copy\tpass',
    'test\tedit.stale\tpass', 'test\tedit.closed\tpass',
    'win {second} title /w/hits.txt - Edit', 'proc {f}: open /w/hits.txt line 2 col 1',
    'proc {f}: open /w/b.txt line 3 col 1', 'size 616x376', 'proc {f}: no location', 'win screen hash',
]


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # the apps include desktop/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-C', 'opt-level=2', '-o', os.path.join(OUT, elf), src] + look
        if elf == 'Edit.ELF':
            cmd += ['--cfg', 'editor_resize_test']
        subprocess.run(cmd, check=True, cwd=ROOT)
    with open(os.path.join(OUT, 'Edit.ELF'), 'rb') as f:
        return f.read()


def image(app, scenario=''):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in BUILDS:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        if scenario == 'exit':
            for mode in ('supervisor', 'stable', 'resize'):
                f.write(f'/Modern/Edit.ELF exit-{mode}\n')
        else:
            f.write(f'/Modern/EditSup.ELF {len(app)} {zlib.crc32(app):08x}{scenario}\n/Modern/Edit.ELF\n')
    path = os.path.join(OUT, f'{scenario.strip().capitalize()}.IMG' if scenario else 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def overwrite(img, display, size, qemu):
    """Trigger supervisor writes through the launcher while Replace owns focus."""
    save_as = key('ctrl-shift-s') + PAUSE
    confirm = keys('tab', 'ret') + PAUSE
    writer = keys('alt-spc', 'ret')
    shrink = PAUSE + key('alt-shift-left') + PAUSE
    draft = os.path.join(OUT, f'{size[0]}x{size[1]}-draft.ppm')
    if os.path.exists(draft):
        os.remove(draft)
    actions = ''.join([
        '\x05proc 2: open /w/a.txt\n',
        key('ctrl-o'), PAUSE, key('tab'), 'a.', shrink, 'txt\n',
        '\x05proc 2: open /w/a.txt\n', key('ctrl-a'), 'one',
        save_as, 'o', shrink, mon('screendump ' + draft.replace(os.sep, '/')), 'k\n',
        PAUSE, key('tab'), shrink, key('ret'), PAUSE, 'x',
        save_as, 'change\n', PAUSE, writer, '\x05proc 1: target replaced\n', confirm, key('ret'),
        save_as, 'gone\n', PAUSE, writer, '\x05proc 1: target deleted\n', confirm, key('ret'),
        key('esc'), PAUSE, keys('tab', 'ret'), '\x05proc 1: overwrite done\n', mon('quit'),
    ])
    log = run_kernel.run(timeout=150, keys=actions, ready=('overwrite', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    for line in log.splitlines():
        if line.startswith(('proc 2:', 'proc 1:', 'win ')):
            print(line)
    for case in ('setup', 'empty', 'exit', 'replaced', 'deleted', 'prompt'):
        if f'test\tedit.{case}\tpass' not in log:
            raise SystemExit(f'FAILED edit.{case}')
    if not os.path.exists(draft) or ppm(draft)[:2] != size:
        raise SystemExit('missing resized Save As capture')
    if any(s in log for s in ('dialog unavailable', 'draw failed', 'panic', 'halted')):
        raise SystemExit('dialog or draw failed during resize')
    events = iter(log.splitlines())
    for child, title, height in [(2, 'Open', 304), (3, 'Save As', 304), (4, 'Replace file', 152)]:
        if (f'win {child} title {title}' not in events or f'win focus {child}' not in events
                or not any(line.startswith(f'win {child} at ') and line.endswith(f' size 440x{height}')
                           for line in events)
                or f'win {child} closed' not in events):
            raise SystemExit(f'missing focused resize and close of {title}')
    for event in ('win focus 1', 'proc 2: bye', 'proc 2 exit 0', 'win 1 closed', 'proc 1: overwrite done'):
        if event not in events:
            raise SystemExit(f'missing or out of order after resize: {event}')
    for name, event in [('change', 'replaced'), ('gone', 'deleted')]:
        pattern = (rf'win (\d+) title Replace file\r?\n(?:(?!win \1 closed).)*?'
                   rf'proc 1: target {event}.*?win \1 closed.*?proc 2: save failed /w/{name}:')
        if not re.search(pattern, log, re.S):
            raise SystemExit(f'missing live Replace refusal for {name}')
    if not re.search(r'proc 2: unsaved /w/ok.*?title Unsaved changes.*?proc 2: saved /w/ok 4 bytes', log, re.S):
        raise SystemExit('unsaved prompt did not save the preserved draft')


# The find boot (GUI35), in order; the Open dialog closes while the bar is open after a resize.
FIND_STEPS = [
    'proc 2: open /w/f.txt line 1 col 1', 'proc 2: find: empty pattern', 'proc 2: find: no match zzz',
    'proc 2: replace: no match zzz', 'size ', 'title Open', 'proc 2: found 1:1', 'proc 2: found 1:9',
    'proc 2: replaced 3', 'proc 2: undo', 'proc 2: redo', 'proc 2: undo', 'proc 2: nothing to redo',
    'proc 2: undo', 'proc 2: redo', 'title Replace file', 'title Replace file', 'proc 2: saved /w/g.txt 22 bytes',
    'proc 2: bye', 'test\tedit.find.exit\tpass', 'test\tedit.find.source\tpass', 'test\tedit.find.saved\tpass',
    'proc 1: find done',
]


def finder(img, display, size, qemu):
    """Find, replace all, undo and redo, a typed tab and Save As over an existing file. Returns failures."""
    save_as = key('ctrl-shift-s') + PAUSE
    shot = os.path.join(OUT, f'{size[0]}x{size[1]}-find.ppm')
    if os.path.exists(shot):
        os.remove(shot)
    actions = ''.join([
        '\x05proc 2: open /w/f.txt\n',
        keys('ctrl-f', 'ret'), 'zzz', key('ret'),            # empty pattern, then no match
        key('tab'), 'x', key('ret'),                         # replace with no match changes nothing
        key('alt-shift-left'), PAUSE,                        # resize while the bar is open
        key('ctrl-o'), PAUSE, key('esc'), PAUSE,             # a modal closes during find
        keys('shift-tab', 'ctrl-a'), 'cat', keys('ret', 'ret'),
        keys('tab', 'ctrl-a'), 'cow', key('ret'), PAUSE,
        mon('screendump ' + shot.replace(os.sep, '/')),
        keys('ctrl-z', 'ctrl-y', 'ctrl-z', 'esc'),           # back to the original, bar closed
        # No stale redo after the tab; Ctrl+Shift+Z redoes; Shift+Tab types nothing in the text.
        keys('ctrl-left', 'tab', 'ctrl-y', 'ctrl-z', 'ctrl-shift-z', 'shift-tab'),
        save_as, 'g.txt\n', PAUSE, key('ret'), PAUSE,        # Replace refused: Cancel has focus
        save_as, 'g.txt\n', PAUSE, keys('tab', 'ret'), PAUSE,
        key('esc'), '\x05proc 1: find done\n', mon('quit'),
    ])
    log = run_kernel.run(timeout=150, keys=actions, ready=('find', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    for line in log.splitlines():
        if re.match(r'proc 2: (open|find|replace|found|undo|redo|nothing|saved|bye)', line):
            print(f'  [find] {line}')
    fails, pos = [], 0
    for step in FIND_STEPS:
        at = log.find(step, pos)
        if at < 0:
            fails.append(f'find: {step!r} missing or out of order')
            break
        pos = at + len(step)
    if log.count(': saved /w/g.txt') != 1:
        fails.append('find: g.txt saved without its Replace')
    if not os.path.exists(shot) or ppm(shot)[:2] != size:
        fails.append('find: missing find bar capture')
    for bad in ('dialog unavailable', 'draw failed', 'panic', 'halted'):
        if bad in log:
            fails.append(f'find: the log has {bad!r}')
    if fails:
        sys.stdout.write(log[-4000:])
    return fails


def screen_mismatch(size, dumped_size, digest, logged):
    """Why the final dump fails against the fixture's logged hashes, or None.

    edit_sup logs the hash until QEMU quits, so frames can follow the dump taken at the
    timeout (#749). The dump must equal one of the last RECENT logged hashes.
    """
    if not logged:
        return 'no screen hash logged'
    recent = logged[-RECENT:]
    if dumped_size != size or digest not in recent:
        return (f'screen {dumped_size[0]}x{dumped_size[1]} hash {digest}, '
                f'logged {size} last {len(recent)}: {" ".join(recent)}')
    return None


def runtime_errors(log):
    return [f'the log has {bad!r}' for bad in ('halted', 'panic', 'draw failed') if bad in log]


def exit_controls(app, base):
    """Two real Escape exits. Only the first should trip the ordinary log judge."""
    actions = ('\x05proc 2: ready exit-stable\n' + key('esc') + '\x05proc 3: ready exit-resize\n' + key('esc') +
               '\x05proc 3: queue shrink\n' + key('alt-shift-left'))
    log = run_kernel.run(timeout=60, keys=actions, ready=('modern', 1), image=image(app, 'exit'),
                         boot_profile=b'modern\n', boot_display=CASES[0][1], qemu_args=base)
    stable, _, remaining = log.partition('proc 3: ready exit-resize')
    # Completion bounds the required events, but errors count through shutdown.
    resized, done, _ = remaining.partition('proc 1: exit controls done')
    if (runtime_errors(stable) != ["the log has 'draw failed'"] or stable.count('draw failed') != 1
            or not re.search(r'^proc 2: draw failed -8\r?$.*^proc 2: bye\r?$', stable, re.M | re.S)):
        raise SystemExit('stable Escape did not report the refused draw before exit')
    if not done or runtime_errors(remaining) or 'proc 3: bye' not in resized or 'size 632x400' not in resized:
        raise SystemExit('Escape with a queued resize failed')
    print('ok   Escape reports only the stable refusal')


def judge(log, shot, size):
    """(failures, not_run)."""
    if 'refused: CPU lacks' in log:
        return [], next((ln for ln in log.splitlines() if ln.startswith('modern CPU:')), 'CPU check refused')
    fails = [] if 'test\tedit.setup\tpass' in log else ['test edit.setup did not pass']
    if 'edit ordered resize retry passed' not in log:
        fails.append('missing editor resize retry check')
    if 'edit close refusal passed' not in log:
        fails.append('missing editor close refusal check')
    # The editor waits on its window and the supervisor on the editor: the idle desk halts (GUI11).
    for need in ('modern input: PS/2 keyboard and mouse on interrupts', 'nvme: 1 of 6 partitions mounted',
                 'modern idle: the processor halts until input'):
        if need not in log:
            fails.append(f'missing {need!r}')
    second = re.search(r'^win (\d+) title /w/hits.txt - Edit', log[log.find('edit.closed'):], re.M)
    if not second:
        return fails + ['second editor missing after stale handle checks'], None
    pids = {'second': int(second[1])}
    for tag, n in (('e', 1), ('f', pids['second'])):
        m = re.search(rf'^win {n} open: proc (\d+)', log, re.M)
        if not m:
            return fails + [f'window {n} did not open'], None
        pids[tag] = m[1]
    # The second dirty prompt receives Alt+F4 while the pointer is over its parent.
    # Require the child to hold focus until close, then return it to the editor.
    prompts = re.findall(r'^win (\d+) title Unsaved changes\r?$', log, re.M)
    if len(prompts) != 4:
        fails.append(f'expected four unsaved prompts, got {len(prompts)}')
    else:
        child = prompts[1]
        modal = log.split(f'win {child} title Unsaved changes', 1)[1].split('title Save As', 1)[0]
        transitions = re.findall(r'^win (focus \d+|\d+ closed)\r?$', modal, re.M)
        if transitions[:3] != [f'focus {child}', f'{child} closed', 'focus 1']:
            fails.append(f'wrong modal focus order {transitions}')
    if ': saved /w/b.txt ' in log or 'dialog unavailable' in log:
        fails.append('cancelled overwrite or dialog failure')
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
    fails.extend(runtime_errors(log))
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m:
        fails.append('no screen hash')
    elif not os.path.exists(shot):
        fails.append('no screen dump')
    else:
        w, h, px = ppm(shot)
        bad = screen_mismatch(size, (w, h), f'{fnv(px):016x}', m)
        if bad:
            fails.append(bad)
        # The second editor shows anti-aliased text in its full-width text area.
        k = 1 if size[0] <= 1280 else 2
        x0, y0 = placed(size, k, 640, 400, pids['second'])
        x0, y0 = x0 + BORDER + 8, y0 + TITLE + 28
        offsets = (((y0 + y) * k * w + (x0 + x) * k) * 3 for y in range(300) for x in range(400))
        seen = {px[i:i + 3] for i in offsets}
        if FG not in seen or len(seen) < 8:
            fails.append(f'the editor shows {len(seen)} colours, white {FG in seen}: not anti-aliased text')
    return fails, None


def project(img, display, size, qemu):
    shots = [os.path.join(OUT, f'{size[0]}x{size[1]}-confined-{part}.ppm') for part in ('results', 'rust')]
    for path in shots:
        if os.path.exists(path):
            os.remove(path)
    search = key('ctrl-shift-f') + 'needle\n' + '\x05proc 2: 2 results\n'
    actions = ''.join([
        '\x05proc 2: open /w/a.txt\n',
        # Each mode replaces a selected row. Return in empty quick-open lists
        # all files, and Return in empty content search must not activate one.
        search, keys('down', 'ctrl-p', 'ret'), '\x05proc 2: Searching...\n',
        PAUSE, keys('ctrl-shift-f', 'ret', 'esc'),
        search, keys('down', 'down'), PAUSE, mon('screendump ' + shots[0].replace(os.sep, '/')),
        key('ret'), '\x05proc 2: open /w/src/main.rs line 3 col 9\n', PAUSE,
        mon('screendump ' + shots[1].replace(os.sep, '/')), key('ctrl-s'),
        search, keys('down', 'up', 'up', 'alt-spc', 'ret'), '\x05proc 1: result shifted\n',
        key('ret'), '\x05proc 2: Result changed\n',
        key('ctrl-p'), 'first\n', '\x05proc 2: 1 result\n', key('ret'),
        '\x05proc 2: open /w/first.rs line 1 col 1\n',
        keys('alt-spc', 'ret'), '\x05proc 1: wide ready\n',
        # Only active scans emit the cancellation and supersession markers.
        # Return after Esc must edit the draft, and after x must search for needlex.
        key('ctrl-shift-f'), 'needle', keys('ret-esc', 'ret', 'ctrl-z'),
        'x', key('ctrl-shift-f'), 'needle', keys('ret-x', 'ret'),
        '\x05proc 2: 0 results (partial)\n', keys('esc', 'ctrl-s'),
        key('ctrl-p'), 'src/main\n', '\x05proc 2: 1 result\n', keys('ret', 'esc'),
        '\x05proc 1: project done\n', mon('quit'),
    ])
    log = run_kernel.run(timeout=150, keys=actions, ready=('project', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    steps = ['2 results   ', 'Searching...', 'results   Up/Down', 'Project search cancelled',
             '2 results   ', 'open /w/src/main.rs line 3 col 9',
             'saved /w/src/main.rs 65536 bytes', '2 results', 'result shifted', 'Result changed, search again: /w/first.rs',
             'open /w/first.rs line 1 col 1', 'wide ready',
             'Searching...', 'Active project search cancelled', 'proc 2: undo',
             'Searching...', 'Active project search superseded', '0 results (partial)',
             'saved /w/first.rs 12 bytes', 'open /w/src/main.rs line 1 col 1',
             *[f'test\tedit.project.{case}\tpass' for case in ('exit', 'bytes', 'draft', 'cleanup')]]
    pos = 0
    for step in steps:
        at = log.find(step, pos)
        if at < 0:
            raise SystemExit(f'{log[-4000:]}\nproject: missing {step!r}')
        pos = at + len(step)
    if log.count('proc 2: open ') != 4 or any(bad in log for bad in ('panic', 'draw failed', 'halted')):
        raise SystemExit(f'project: unexpected open or fault\n{log[-4000:]}')
    if any(not os.path.exists(p) or ppm(p)[:2] != size for p in shots):
        raise SystemExit('missing project capture')
    print(f'ok   {size} project')


def recover(img, display, size, qemu):
    """GUI71: autosave, crash, restore, discard, keep, an external change and a full drive."""
    shots = {part: os.path.join(OUT, f'{size[0]}x{size[1]}-recover-{part}.ppm')
             for part in ('prompt', 'changed', 'held', 'full', 'refused', 'again', 'missing', 'modal',
                          'empty', 'blocked', 'stale', 'conflict', 'competing', 'cleanup', 'close', 'open',
                          'early-close', 'early-open', 'folder', 'unchecked',
                          'direct-close', 'direct-open', 'idle-retry', 'verified', 'published')}
    for path in shots.values():
        if os.path.exists(path):
            os.remove(path)

    def see(*lines):
        return '\x05' + '\x1f'.join(lines) + '\n'

    def dump(part):
        return PAUSE + mon('screendump ' + shots[part].replace(os.sep, '/'))
    go = keys('alt-spc', 'ret')    # a launcher request: the supervisor's next step
    actions = ''.join([
        see('proc 2: open /w/r.txt'), 'X', see('proc 2: draft /w/r.txt'), go,
        see('proc 1: draft removed elsewhere'), see('proc 2: draft /w/r.txt'), go,
        see('proc 3: draft found /w/r.txt at 1:1'), dump('prompt'),
        keys('shift-tab', 'shift-tab', 'ret'), see('proc 3: restored draft of /w/r.txt'),
        key('ctrl-z'), see('proc 3: undo'), key('ctrl-y'), see('proc 3: redo'),
        # The file changed after the draft was taken: the first Save asks even so.
        key('ctrl-s'), see('proc 3: external change /w/r.txt'), PAUSE, keys('tab', 'ret'),
        see('proc 3: saved /w/r.txt 9 bytes'), go,
        'Y', go, see('proc 1: changed'),
        key('ctrl-s'), see('proc 3: external change /w/r.txt'), dump('changed'), key('ret'),
        see('proc 3: save cancelled /w/r.txt'), go, see('proc 1: asked'),
        key('ctrl-s'), see('proc 3: external change /w/r.txt'), PAUSE, go, see('proc 1: changed again'),
        keys('tab', 'ret'), see('proc 3: save failed /w/r.txt: target changed'), dump('conflict'),
        key('ret'), go, see('proc 1: retry save'),
        key('ctrl-s'), see('proc 3: external change /w/r.txt'), PAUSE, keys('tab', 'ret'),
        see('proc 3: saved /w/r.txt 10 bytes'), go,
        'Z', see('proc 3: draft /w/r.txt'), go,
        see('proc 4: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 4: discarded draft of /w/r.txt'),
        'W', see('proc 4: draft /w/r.txt'), go,
        see('proc 5: draft found /w/r.txt'), PAUSE, key('ret'), see('proc 5: kept draft of /w/r.txt'),
        'V', PAUSE, dump('held'), key('esc'), see('proc 5: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 5: bye'),
        # Restore, undo to the file and close: no prompt, and the draft stays.
        see('proc 1: redo step', 'proc 6: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 6: restored draft of /w/r.txt'), key('ctrl-z'), see('proc 6: undo'), key('esc'),
        see('proc 6: bye'),
        see('proc 1: big', 'proc 7: open /w/big.txt'), '!', see('proc 7: draft /w/big.txt'), go,
        see('proc 1: full '), 'q', key('esc'), see('proc 7: unsaved /w/big.txt'),
        see('proc 7: draft not saved: io-error; /w/big.txt unchanged'), dump('blocked'), key('esc'), go,
        see('proc 1: draft intact'), key('ctrl-s'),
        see('proc 7: save failed /w/big.txt: io-error'), dump('refused'), key('ret'), go,
        see('proc 1: freed'), key('ctrl-s'), see('proc 7: saved /w/big.txt 65502 bytes'), go,
        see('proc 1: full again'),
        'z', see('proc 7: draft not saved: low space; /w/big.txt unchanged'), dump('full'), go,
        see('proc 1: space again'), 'y', see('proc 7: draft /w/big.txt'),
        key('ctrl-s'), see('proc 7: saved /w/big.txt 65504 bytes'), key('esc'),
        see('proc 8: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 8: restored draft of /w/r.txt'), key('ctrl-a'), 'Q',
        # Keep input coming for over ten seconds. Interrupt without waiting for quiet.
        key('left') * 90, go,
        see('proc 9: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 9: restored draft of /w/r.txt'), key('ctrl-s'),
        see('proc 9: external change /w/r.txt'), dump('again'), key('ret'),
        see('proc 9: save cancelled /w/r.txt'), go,
        see('proc 10: draft found /w/r.txt'), dump('missing'), keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 10: restored draft of /w/r.txt'), key('ctrl-s'),
        see('proc 10: external change /w/r.txt'), PAUSE, key('ret'),
        see('proc 10: save cancelled /w/r.txt'), go, see('proc 1: still missing'),
        key('ctrl-s'), see('proc 10: external change /w/r.txt'), PAUSE, go, see('proc 1: occupied'),
        keys('tab', 'ret'), see('proc 10: save failed /w/r.txt: target changed'), PAUSE, key('ret'),
        go, see('proc 1: missing again'),
        key('ctrl-a'), 'R', see('proc 10: draft /w/r.txt'), go,
        see('proc 11: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 11: restored draft of /w/r.txt'), key('ctrl-s'),
        see('proc 11: external change /w/r.txt'), PAUSE, keys('tab', 'ret'),
        see('proc 11: saved /w/r.txt 1 byte'), key('esc'),
        # The draft must be committed after the dialog opens, without dismissing it.
        see('proc 12: open /w/r.txt'), keys('ctrl-a', 'backspace', 'esc'),
        see('proc 12: unsaved /w/r.txt'), see('proc 12: draft /w/r.txt'), dump('modal'),
        see('proc 13: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 13: restored draft of /w/r.txt'), 'x', see('proc 13: draft /w/r.txt'),
        key('ctrl-z'), see('proc 13: undo'), see('proc 13: draft /w/r.txt'),
        key('ctrl-shift-s'), PAUSE, 'r.txt\n',
        see('proc 13: external change /w/r.txt'), dump('empty'), key('ret'),
        see('proc 13: save cancelled /w/r.txt'), go,
        see('proc 14: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 14: restored draft of /w/r.txt'), key('ctrl-shift-s'), PAUSE, 'r.txt\n',
        see('proc 14: external change /w/r.txt'), PAUSE, keys('tab', 'ret'),
        see('proc 14: saved /w/r.txt 0 bytes'), key('esc'),
        see('proc 15: draft found /w/r.txt'), PAUSE, go, see('proc 1: draft replaced elsewhere'),
        keys('shift-tab', 'shift-tab', 'ret'), see('proc 15: draft changed or unavailable'),
        dump('stale'), key('esc'),
        see('proc 16: draft found /w/r.txt'), PAUSE, go, see('proc 1: competing discard'),
        keys('shift-tab', 'ret'), see('proc 16: draft of /w/r.txt changed meanwhile'), key('esc'),
        see('proc 16: Competing draft kept.'), PAUSE, key('ret'), see('proc 16: bye'),
        see('proc 17: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 17: restored draft of /w/r.txt'), go, see('proc 1: competing draft'),
        'z', see('proc 17: draft of /w/r.txt changed elsewhere'), dump('competing'),
        key('esc'), see('proc 17: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 17: Competing draft kept.'), dump('early-close'), key('ret'), see('proc 17: bye'),
        see('proc 18: draft found /w/r.txt'), PAUSE, keys('shift-tab', 'shift-tab', 'ret'),
        see('proc 18: restored draft of /w/r.txt'), key('ctrl-s'), see('proc 18: external change /w/r.txt'),
        PAUSE, go, see('proc 1: competing cleanup'), keys('tab', 'ret'),
        see('proc 18: saved /w/r.txt 1 byte; competing draft kept'), dump('cleanup'), key('esc'),
        see('proc 18: Competing draft kept.'), PAUSE, key('ret'), see('proc 18: bye'),
        # The host types immediately after removal, before the ten-second idle check.
        see('proc 19: open /w/r.txt'), 'a', see('proc 19: draft /w/r.txt'), go,
        see('proc 1: removed before typing'), 'b', see('proc 19: draft missing; retry create'),
        see('proc 19: draft /w/r.txt'), go, see('proc 1: removed before save'), key('ctrl-s'),
        see('proc 19: saved /w/r.txt 3 bytes'), 'c', see('proc 19: draft /w/r.txt'),
        key('esc'), see('proc 19: unsaved /w/r.txt'), PAUSE, go, see('proc 1: close conflict'),
        keys('tab', 'ret'), see('proc 19: File saved. Competing draft kept.'), dump('close'),
        key('ret'), see('proc 19: bye'),
        see('proc 20: open /w/r.txt'), 'z', see('proc 20: draft /w/r.txt'),
        key('ctrl-o'), PAUSE, key('tab'), 'a.txt\n', see('proc 20: unsaved /w/r.txt'),
        PAUSE, go, see('proc 1: open conflict'), keys('shift-tab', 'ret'),
        see('proc 20: Competing draft kept.'), dump('open'), key('ret'),
        see('proc 20: open /w/a.txt'), key('esc'),
        see('proc 21: open /w/r.txt'), 'x', see('proc 21: draft /w/r.txt'), go,
        see('proc 1: early open conflict'), 'y', see('proc 21: draft of /w/r.txt changed elsewhere'),
        'z', key('ctrl-o'), PAUSE, key('tab'), 'a.txt\n', see('proc 21: unsaved /w/r.txt'),
        PAUSE, keys('tab', 'ret'), see('proc 21: File saved. Competing draft kept.'), dump('early-open'),
        key('ret'), see('proc 21: open /w/a.txt'), key('esc'),
        see('proc 22: open /w/r.txt'), 'x', see('proc 22: draft /w/r.txt'),
        key('esc'), see('proc 22: unsaved /w/r.txt'), PAUSE, go, see('proc 1: folder on discard'),
        keys('shift-tab', 'ret'), see('proc 22: Folder at draft path left untouched.'), dump('folder'),
        key('ret'), see('proc 22: bye'),
        see('proc 23: open /w/r.txt'), 'x', see('proc 23: draft /w/r.txt'), go,
        see('proc 1: folder on typing'), 'y', see('proc 23: folder at draft path; autosave off'),
        key('esc'), see('proc 23: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 23: Folder at draft path left untouched.'), PAUSE, key('ret'), see('proc 23: bye'),
        see('proc 24: open /w/r.txt'), 'x', see('proc 24: draft /w/r.txt'), go,
        see('proc 1: oversized occupant'), 'y', see('proc 24: cannot check draft; autosave off'),
        key('esc'), see('proc 24: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 24: Could not remove the draft.'), dump('unchecked'), key('ret'), see('proc 24: bye'),
        see('proc 25: open /w/r.txt'), 'a', see('proc 25: draft /w/r.txt'), go,
        see('proc 1: direct close competitor'), key('ctrl-s'),
        see('proc 25: saved /w/r.txt 8 bytes; competing draft kept'), 'z', key('esc'),
        see('proc 25: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 25: Competing draft kept.'), dump('direct-close'), key('ret'), see('proc 25: bye'),
        see('proc 26: open /w/r.txt'), 'b', see('proc 26: draft /w/r.txt'), go,
        see('proc 1: direct open competitor'), key('ctrl-s'),
        see('proc 26: saved /w/r.txt 9 bytes; competing draft kept'), 'c',
        key('ctrl-o'), PAUSE, key('tab'), 'a.txt\n', see('proc 26: unsaved /w/r.txt'),
        PAUSE, keys('tab', 'ret'), see('proc 26: File saved. Competing draft kept.'), dump('direct-open'),
        key('ret'), see('proc 26: open /w/a.txt'), key('esc'),
        see('proc 27: open /w/r.txt'), 'x', see('proc 27: draft /w/r.txt'), go,
        see('proc 1: file slots full'), see('proc 27: draft check unavailable; will retry'),
        dump('idle-retry'), go, see('proc 1: retry verify'),
        see('proc 27: draft retry cleared'), dump('verified'), go,
        see('proc 1: file slots full'), see('proc 27: draft check unavailable; will retry'),
        go, see('proc 1: retry owned'), 'y', see('proc 27: draft retry cleared'),
        see('proc 27: draft /w/r.txt'), dump('published'), go,
        see('proc 1: file slots full'), see('proc 27: draft check unavailable; will retry'),
        go, see('proc 1: retry competing'), 'z', see('proc 27: draft of /w/r.txt changed elsewhere'),
        key('esc'), see('proc 27: unsaved /w/r.txt'), PAUSE, keys('shift-tab', 'ret'),
        see('proc 27: Competing draft kept.'), PAUSE, key('ret'), see('proc 27: bye'),
        see('proc 1: recover done'), mon('quit'),
    ])
    log = run_kernel.run(timeout=600, keys=actions, ready=('recover', 1), image=img,
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    for line in log.splitlines():
        if re.match(r'proc \d+: (open|draft|restored|discarded|kept|external|save|saved|undo|redo|bye|full|'
                    r'freed|autosave)|test\tedit\.recover', line):
            print(f'  [recover] {line}')
    fails = [f'recover: {c} did not pass' for c in
             ('draft', 'recreated', 'restored', 'asked', 'replaced', 'kept', 'redo', 'full',
              'refused', 'retry', 'saved', 'again', 'missing', 'missing_again', 'created',
              'modal', 'empty_cancel', 'empty_saved', 'stale', 'save_race', 'discard_race',
              'draft_race', 'create_race', 'cleanup_race', 'busy_missing', 'missing_cleanup',
              'close_kept', 'open_kept', 'early_open', 'folder_discard', 'folder_typing', 'unchecked',
              'direct_close', 'direct_open', 'idle_retry', 'idle_competing', 'cleanup')
             if f'test\tedit.recover.{c}\tpass' not in log]
    # Only the genuinely absent name gets a retry. Reoccupation before
    # typing keeps the competing bytes and the status must say so.
    if log.count('draft missing; retry create') != 1 or 'proc 19: saved /w/r.txt 3 bytes;' in log:
        fails.append('recover: unexpected create retry or missing draft reported as cleanup failure')
    if log.count('title Draft cleanup') != 12:
        fails.append('recover: expected cleanup notices before close and navigation')
    # Drafts only while the text is unsaved; the kept one and a full drive are never written over.
    if (log.count('proc 5: draft /w/') or log.count('proc 6: draft /w/')
            or log.count('proc 7: draft /w/big.txt ') != 2):
        fails.append('recover: a draft was written while held or on the full drive')
    for bad in ('dialog unavailable', 'draw failed', 'panic', 'halted'):
        if bad in log:
            fails.append(f'recover: the log has {bad!r}')
    if any(not os.path.exists(p) or ppm(p)[:2] != size for p in shots.values()):
        fails.append('recover: missing capture')
    else:
        # The old "unsaved /w/big.txt" ends well before this part of the status
        # line. The longer failure message must be painted before the next key.
        win = re.search(r'^win (\d+) open: proc 7 640x400', log, re.M)
        if not win:
            fails.append('recover: missing big.txt window')
        else:
            k = 1 if size[0] <= 1280 else 2
            x, y = placed(size, k, 640, 400, int(win[1]))
            w, _, px = ppm(shots['blocked'])
            start = ((y + TITLE + 378) * w + x + BORDER + 200) * k * 3
            if not any(FG in px[i:i + 100 * k * 3]
                       for i in range(start, start + 16 * k * w * 3, w * 3)):
                fails.append('recover: modal failed to repaint parent status')
    if fails:
        sys.stdout.write(log[-4000:])
    return fails


def fragment(path):
    """Keep over 1 MiB free, all isolated singles, under a full Files parent."""
    with open(path, 'r+b') as f:
        (_, start, end), (_, journal, _) = check_install.parts_ok(f, os.path.getsize(path) // 512)[-2:]
        offset, blocks, root, bitmap = struct.unpack_from('<qqqq', check_install.read_blocks(f, start, 1), 8)
        if (offset, blocks) != (start, end - start + 1) or check_install.journal_header(f, journal) != bytes(512):
            raise ValueError('unexpected geometry or pending journal')

        def directory(clus, leaf):
            data = check_install.read_blocks(f, clus, 1)
            size, = struct.unpack_from('<q', data, 48)
            data = check_install.read_blocks(f, clus, size // 512)
            for i in range(128, size, 64):
                if data[i+2:i+40].split(bytes(1))[0] == leaf and not data[i+1] & 1:
                    return struct.unpack_from('<q', data, i+40)[0]
            raise ValueError('missing fixture directory')

        files = directory(directory(root, b'Modern'), b'Files')
        data = check_install.read_blocks(f, files, 1)
        if struct.unpack_from('<q', data, 48)[0] != 512 or not data[386] or data[450]:
            raise ValueError('expected a one-block Files with five leaves')
        bits = check_install.read_blocks(f, start + 1, bitmap)
        at = (blocks - bitmap) // 8 - 1025
        if at < 1 or any(bits[at:at + 1024]):
            raise ValueError('expected an unused tail')
        mask = bytearray([255]) * len(bits)
        mask[at:at + 1024] = bytes([0x55]) * 1024
        f.seek((start + 1) * 512)
        f.write(mask)


def nvme(base, disk):
    """QEMU arguments of a boot on the NVMe disk image disk."""
    return f'{base} -nic none -drive file={disk},format=raw,if=none,id=nv0 -device nvme,serial=tosdesk0,drive=nv0'


def draft_cases(base, images, display, size):
    """Nine boots in order on this size's own copies of the installed disk."""
    def see(line):
        return '\x05' + line + '\n'

    def run(mode, disk, actions, fault=None):
        script = None if fault else actions + see('proc 1: draft cases passed') + mon('quit')
        log = run_kernel.run(timeout=180, keys=script, ready=('drafts', 1), image=images[mode],
                             boot_profile=b'modern\n', boot_display=display, qemu_args=nvme(base, disk),
                             build_env={'KERNEL_JOURNAL_FAULT': fault})
        name = f'{mode}-{fault}' if fault else mode
        with open(os.path.join(OUT, f'{size[0]}-{name}.log'), 'w', newline='\n') as f:
            f.write(log)
        expected = f'journal: fault {fault} stops the machine' if fault else 'proc 1: draft cases passed'
        if (expected not in log or 'proc 1: ready drafts' not in log or 'drive read-only' in log
                or 'panic' in log or mode == 'fragment' and 'drive C has no run of' not in log
                or fault and 'proc 1: initializing store' not in log
                or mode == 'replay' and not re.search(r'journal: partition 5 .*replayed [1-9]\d* blocks', log)
                or mode == 'collision' and 'proc 2: draft /w/56.txt' in log):
            raise SystemExit(f'{name} failed at {size}\n{log[-1800:]}')
        print(f'ok {size} {name}')

    disk = f'target/ad12edit/store-{size[0]}.img'
    tight = f'target/ad12edit/tight-{size[0]}.img'
    shutil.copyfile(DISK, disk)
    run('prepare', disk, '')
    scratch = f'target/ad12edit/control-{size[0]}.img'
    for fault, after in [('data', 'absent'), ('commit', 'replay')]:
        shutil.copyfile(disk, scratch)
        run('cut', scratch, '', fault)
        run(after, scratch, '')
    shutil.copyfile(disk, tight)
    fragment(tight)
    go = keys('alt-spc', 'ret')
    start = see('proc 2: open /w/a.txt') + 'X'
    run('fragment', tight, start + see('proc 2: draft not saved: io-error; /w/a.txt unchanged') + go)
    run('seed', disk, start + see('proc 2: draft /w/a.txt') + go)
    shutil.copyfile(disk, scratch)
    run('collision', scratch, ''.join([
        see('proc 2: shared draft unreadable: unknown format; autosave off'),
        'X', PAUSE, PAUSE, key('ctrl-s'), see('proc 2: saved /w/56.txt 5 bytes'), go,
        see('proc 3: draft of /w/a.txt unreadable: unknown format'), PAUSE, keys('tab', 'ret'),
        see('proc 3: discarded draft of /w/a.txt'), go,
    ]))
    def restore(pid):
        return PAUSE + keys('shift-tab', 'shift-tab', 'ret') + see(f'proc {pid}: restored draft of /w/a.txt') + go

    show = key('ctrl-shift-d') + see('proc 4: Orphan drafts: 1   Unverified entries skipped')
    ask = key('ret') + see('proc 4: confirm orphan removal') + PAUSE
    accept = keys('tab', 'ret')
    removed = see('proc 4: Removed orphan draft for /w/a.txt')
    shot = os.path.join(OUT, f'{size[0]}-orphans.ppm').replace(os.sep, '/')
    confirm = shot.replace('orphans.ppm', 'orphan-confirm.ppm')
    run('orphans', disk, ''.join([
        see('proc 2: draft found /w/a.txt'), restore(2),
        see('proc 3: draft found /w/a.txt'), restore(3),
        see('proc 4: open /w/b.txt'), show, PAUSE, mon('screendump ' + shot),
        ask, mon('screendump ' + confirm), key('ret'), see('proc 4: Draft kept'),
        ask, go, see('proc 1: saved returned'), accept, see('proc 4: Saved path present or unverified; draft kept'),
        go, see('proc 1: missing again'), show, ask, go, see('proc 1: orphan replaced'), accept, see('proc 4: Draft changed; nothing removed'),
        go, see('proc 1: orphan reset'), show, ask, accept, removed, go, see('proc 1: new orphan ready'),
        show, ask, go, see('proc 1: marker replaced'), accept, see('proc 4: Draft store unavailable; draft kept'),
        go, see('proc 1: marker restored'),
        show, ask, accept, removed, key('esc'),
    ]))
    if any(ppm(p)[:2] != size for p in (shot, confirm)):
        raise SystemExit('wrong orphan capture size')


def sizes(base, imgs, name, display, size, k):
    """One display size's boots in order on its own copy of the installed disk; they read what the earlier wrote.
    Returns True when a check failed."""
    disk = f'target/ad12edit/nvme-{size[0]}.img'
    shutil.copyfile(DISK, disk)
    qemu = nvme(base, disk)
    if sys.argv[1:] == ['--project']:
        project(imgs['project'], display, size, qemu)
        return False
    failed = False
    found = recover(imgs['recover'], display, size, qemu)
    if found:
        failed = True
        print(f'FAILED [{name} recover]: ' + '; '.join(found))
    else:
        print(f'ok   {name} recover')
    if sys.argv[1:] == ['--recover']:
        overwrite(imgs['overwrite'], display, size, qemu)
        print(f'ok   {name} Save As conflicts')
        return failed
    found = finder(imgs['find'], display, size, qemu)
    if found:
        failed = True
        print(f'FAILED [{name} find]: ' + '; '.join(found))
    else:
        print(f'ok   {name} find')
    overwrite(imgs['overwrite'], display, size, qemu)
    shot, asked = (os.path.join(OUT, f'{size[0]}x{size[1]}{s}.ppm') for s in ('', '-asks'))
    opened = asked.replace('-asks', '-open')
    for p in (shot, asked, opened):
        if os.path.exists(p):
            os.remove(p)
    log = run_kernel.run(timeout=150, shot=shot, keys=inputs(asked, size, k), ready=('editor', 1), image=imgs[''],
                         boot_profile=b'modern\n', boot_display=display, qemu_args=qemu)
    fails, not_run = judge(log, shot, size)
    for capture in (asked, opened):
        if not not_run and (not os.path.exists(capture) or ppm(capture)[:2] != size):
            fails.append(f'missing or wrong-sized dialog capture {capture}')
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
    project(imgs['project'], display, size, qemu)
    return failed


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    app = build()
    imgs = {scenario: image(app, f' {scenario}' if scenario else '')
            for scenario in ('', 'overwrite', 'find', 'project', 'recover')}
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    if not sys.argv[1:]:
        exit_controls(app, base)
    cases = []
    if sys.argv[1:] in ([], ['--drafts']):
        drafts = {mode: image(app, ' ' + mode) for mode in DRAFTS}
        cases += [(f'{name} drafts', lambda display=display, size=size: draft_cases(base, drafts, display, size))
                  for name, display, size, _ in CASES]
    if sys.argv[1:] != ['--drafts']:
        cases += [(c[0], lambda c=c: sizes(base, imgs, *c)) for c in CASES]
    failed = verification.boots(cases, stop=run_kernel.STOP.set)
    sys.exit(1 if any(failed) else 0)

if __name__ == '__main__':
    main()
