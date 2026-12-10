"""AD12 desktop terminal, issue #51 (docs/AD12-Terminal.md): the terminal application runs the AD9
shell, a pipeline of the AD10 text commands, a runaway command that it cancels while another
application stays usable, a copy and paste through the clipboard, and a forced restart of a shell
that does not act on a cancel, in one modern-profile boot of the debug KERNEL_NVME=qemu kernel.

Usage: py -I tools/scripts/test_ad12_terminal.py

1. Makes target/ad12term/disk.img and installs onto it with a compatibility boot (as
   test_ad7_services.py does): drive C on QEMU's NVMe disk.
2. Builds tools/fixtures/ad12/term_sup.rs (the session supervisor), tools/apps/shell.rs,
   tools/apps/term.rs, tools/apps/text.rs, tools/fixtures/ad9/tool.rs and tools/fixtures/ad12/notes.rs
   as static PIE ELF images (D15).
3. Boots the modern profile at 1280x800 under TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"),
   with no network device. The supervisor installs the images and reports "ready ad12term"; the
   runner then types keys and moves and clicks QEMU's PS/2 mouse through the monitor (inputs below).
4. The oracle is the serial log (STEPS, in order): the terminal's transcript (`term out|err <line>`)
   and events, Notes' lines, the focus moves, `spin` still spinning while Notes answers, the
   cancel, the copy and both pastes, the restart, and both applications ending; the kernel's files,
   handles, channels, queued bytes and windows equal before and after, so the shell and every stage
   were reclaimed; the screen dump has the size and the hash the supervisor logged last; no "halted",
   "panic" or fault dump.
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
from test_display import fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad12term')
DISK = 'target/ad12term/disk.img'
IMAGES = [('TermSup.ELF', 'tools/fixtures/ad12/term_sup.rs'), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Term.ELF', 'tools/apps/term.rs'), ('Text.ELF', 'tools/apps/text.rs'),
          ('Tool.ELF', 'tools/fixtures/ad9/tool.rs'), ('Notes.ELF', 'tools/fixtures/ad12/notes.rs')]
SIZE = (1280, 800)
# The terminal is window 1, at 16,16 with a border of 3 and a title bar of 12: its content starts at
# 19,28. Its scrollback starts 4 pixels in, and text 3 more, in rows of 10 pixels.
TEXT_X, TEXT_Y = 19 + 4 + 3, 28 + 4 + 3
SESSION = os.path.join(OUT, 'session.ppm')   # the desktop after the paste, to look at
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


WAIT = '\x01\x01'   # four seconds: an application starts, or a command gets going


def inputs():
    """The launcher lists Notes, Term, args, cat, grep, shell, sort, spin and uniq."""
    row2 = TEXT_Y + 2 * 10 + 4   # the scrollback's third line: "error a"
    return ''.join([
        key('alt-spc'), key('down'), key('ret'), WAIT,                    # Term: window 1
        typed('cd t\n'), typed(PIPELINE + '\n'), '\x01',
        typed('spin\n'), WAIT,                                            # runs for ever
        key('alt-spc'), key('ret'), WAIT,                                 # Notes: window 2
        'hi\n',                                                           # Notes answers
        key('alt-tab'), key('ctrl-c'), '\x01',                            # back to Term: cancel
        typed('args $?\n'), '\x01',                                       # [130]
        move(-4000, -4000), move(TEXT_X + 1, row2),
        mon('mouse_button 1'), move(7 * 8, 0), mon('mouse_button 0'),     # select "error a"
        key('ctrl-c'),                                                    # copy
        typed('args '), key('ctrl-v'), '\n', '\x01',                      # [error][a]
        mon('screendump ' + SESSION.replace(os.sep, '/')),                # for the reader, not judged
        key('alt-tab'), key('ctrl-v'), '\n',                              # Notes: "text hierror a"
        key('alt-tab'),
        typed('spin <notes.txt\n'), WAIT,                                 # its input is a file
        'x\n' * 16, '\x01',                                               # the shell holds 16 lines
        key('ctrl-c'), '\x01', key('ctrl-c'), WAIT,                       # unread, so a restart
        typed('args ok\n'), '\x01',
        typed('sort\n'), '\x01', 'b\na\n', key('ctrl-d'), '\x01',          # typed input, then its end
        key('alt-tab'), key('esc'), '\x01',                               # Notes ends
        key('ctrl-q'), WAIT,                                              # Term ends
    ])


# In order; {t} is the terminal's pid, {n} Notes'.
STEPS = [
    'proc 1: session setup ok', 'proc 1: launched Term', 'win 1 open: proc {t}', 'proc {t}: term shell started',
    'proc {t}: term out $ cd t', f'proc {{t}}: term out $ {PIPELINE}', 'proc {t}: term out error a',
    'proc {t}: term out error b', 'proc {t}: term out $ spin', 'proc {t}: term err spinning',
    'proc 1: launched Notes', 'win 2 open: proc {n}', 'proc {n}: text hi',
    'win focus 1', 'proc {t}: term cancel', 'proc {t}: term out ^C', 'proc {t}: term out $ args $?',
    'proc {t}: term out [130]',
    'proc {t}: term copy 7: 0', 'proc {t}: term paste 7', 'proc {t}: term out $ args error a',
    'proc {t}: term out [error][a]',
    'win focus 2', 'proc {n}: paste 7', 'proc {n}: text hierror a', 'win focus 1',
    'proc {t}: term out $ spin <notes.txt', 'proc {t}: term err spinning',
    # The events are logged at once, the scrollback's lines after the keys of that turn.
    'proc {t}: term cancel', 'proc {t}: term out ^C', 'proc {t}: term restart', 'proc {t}: term shell started',
    'proc {t}: term out ^C', 'proc {t}: term err [shell restarted]', 'proc {t}: term out $ args ok',
    'proc {t}: term out [ok]',
    # sort reads the typed lines, as lines, until Ctrl+D: the echo, then the sorted output.
    'proc {t}: term out $ sort', 'proc {t}: term out b', 'proc {t}: term out a', 'proc {t}: term out a',
    'proc {t}: term out b',
    'proc {n}: bye', 'win 2 closed', 'proc {t}: term bye', 'win 1 closed',
    'proc 1: counts after', 'win screen hash',
]


def build():
    os.makedirs(OUT, exist_ok=True)
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src]
        subprocess.run(cmd, check=True, cwd=ROOT)


def image():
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
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{IMAGES[0][0]} {" ".join(args[1:])}\n' + ''.join(f'/Modern/{e}\n' for e, _ in IMAGES[1:]))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def counts(log, name):
    """The kernel's counts that must return: files, handles, channels, queued bytes and windows."""
    m = re.search(rf'^modern counts {name}: .*?(files .*)$', log, re.M)
    w = re.search(rf'^win counts {name}: (.*)$', log, re.M)
    return (m[1].strip() if m else None, w[1].strip() if w else None)


def judge(log, shot):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((line for line in lines if line.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing {need!r}' for need in ('modern input: PS/2 keyboard and mouse polled',
                                              'nvme: 1 of 3 partitions mounted') if need not in log]
    pids = {}
    for name, tag in (('Term', 't'), ('Notes', 'n')):
        opened = re.search(rf'proc 1: launched {name}.*?^win \d+ open: proc (\d+)', log, re.M | re.S)
        if not opened:
            return fails + [f'{name} was not launched'], None
        pids[tag] = opened[1]
    pos = 0
    for step in STEPS:
        s = step.format(**pids)
        at = log.find(s, pos)
        if at < 0:
            fails.append(f'{s!r} missing or out of order')
            break
        pos = at + len(s)
    # spin still ran while Notes took its line: the cancel comes after.
    if not re.search(rf'term err spinning.*proc {pids["n"]}: text hi.*term cancel', log, re.S):
        fails.append('Notes did not answer while spin ran')
    # 16 typed lines echoed while the second spin held the shell.
    restart = log.split(f'proc {pids["t"]}: term out $ spin <notes.txt', 1)[-1].split('term restart', 1)[0]
    if restart.count(f'proc {pids["t"]}: term out x') != 16:
        fails.append('the 16 lines typed during the second spin were not all echoed')
    before, after = counts(log, 'before'), counts(log, 'after')
    if None in before or before != after:
        fails.append(f'counts before {before} and after {after} differ: the shell or a stage was not reclaimed')
    for bad in ('halted', 'panic'):
        if bad in log:
            fails.append(f'the log has {bad!r}')
    if any(line.startswith('fault 0x') for line in lines):
        fails.append('the kernel dumped a fault')
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m:
        fails.append('no screen hash')
    elif not os.path.exists(shot):
        fails.append('no screen dump')
    else:
        w, h, px = ppm(shot)
        if (w, h) != SIZE or f'{fnv(px):016x}' != m[-1]:
            fails.append(f'screen {w}x{h} hash {fnv(px):016x}, logged {SIZE} {m[-1]}')
    return fails, None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    build()
    img = image()
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=tosterm0,drive=nv0')
    shot = os.path.join(OUT, f'{SIZE[0]}x{SIZE[1]}.ppm')
    if os.path.exists(shot):
        os.remove(shot)
    log = run_kernel.run(timeout=180, shot=shot, keys=inputs(), ready=('ad12term', 1), image=img,
                         boot_profile=b'modern\n')
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log, shot)
    if not_run:
        print(f'not run: {not_run}')
        sys.exit(2)
    for line in log.splitlines():
        if re.match(r'proc \d+: (term |text |paste |bye|launched|ended)', line) or line.startswith('win focus'):
            print(f'  {line}')
    if fails:
        print('FAILED: ' + '; '.join(fails))
        sys.exit(1)
    print('test_ad12_terminal: ok')


if __name__ == '__main__':
    main()
