"""GUI24 session supervisor, issue #375 (docs/AD12-Shell.md, I106): the modern profile starts
/Modern/Session.ELF when no /Modern/Run.TXT is read and restarts it when it ends, in modern-profile
boots of the debug KERNEL_NVME=qemu kernel under QEMU.

Usage: py -I tools/scripts/test_gui24_session.py

1. Makes target/gui24/disk.img and installs onto it with a compatibility boot (as
   test_ad7_services.py does): drive C on QEMU's NVMe disk.
2. Builds the session tools/apps/session.rs, the fixtures tools/fixtures/gui24/seed.rs and ends.rs
   and the application tools/fixtures/ad12/notes.rs as static PIE ELF images (D15).
3. Boots the modern profile five times on that disk, TOS_QEMU_ARGS_BASE default
   "-accel whpx -cpu host", with no network device:
   control  Run.TXT lists seed.rs and Notes; Session.ELF is there too. The seed installs Notes,
            writes Startup.TXT (Notes, a comment, a blank line, Missing) and exits. The negative
            control: the kernel does not restart a Run.TXT supervisor, never starts Session.ELF, and
            the run ends with every process ended.
   scale 1  No Run.TXT: the kernel starts the session at 1280x800. It starts Notes from the list,
   scale 2  shows that Missing failed, and serves the launcher: Super+Space and Enter start Notes
            again. Then at 1920x1080 (Display.TXT). The screen dump has the logged size.
   ended    No Run.TXT, Session.ELF is session.rs built with --cfg session_test: it starts Notes
            from the list and exits 4 at its first launch request instead of starting Notes; the
            kernel restarts it as proc 3 with "restart", which skips the list and serves the
            launcher: a second Super+Space and Enter start Notes from proc 3 (#467). Both Notes
            windows, procs 2 and 4, stay open; the screen dump is 1280x800.
   restart  No Run.TXT, Session.ELF is ends.rs: it starts Notes and exits 3; the kernel restarts it
            with "restart", it reports the test event gui24.restarted (only a supervisor's
            verdicts become events; each needs the GUI26 end right to have followed the restart)
            and faults, 8 times in all; the ninth end is not restarted (proc.session). The first
            restart, proc 3, ends Notes (proc 2, parent 1) with process_end, closing its window.
4. The oracle is the serial log. No "halted" or "panic" line.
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
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui24')
DISK = 'target/gui24/disk.img'
BUILDS = [('Session.ELF', 'tools/apps/session.rs'), ('Seed.ELF', 'tools/fixtures/gui24/seed.rs'),
          ('Ends.ELF', 'tools/fixtures/gui24/ends.rs'), ('Notes.ELF', 'tools/fixtures/ad12/notes.rs')]


def mon(cmd):
    return '\x02' + cmd + '\n'


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # notes.rs includes desktop/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)
    test = mkimage.session_overlay(os.path.join(OUT, 'session-test'), ['session_test'])
    shutil.copyfile(os.path.join(test, 'Modern', 'Session.ELF'), os.path.join(OUT, 'SessionTest.ELF'))


def image(name, session, run=None):
    """TempleOS.IMG with /Modern/Session.ELF from `session` and, given `run`, /Modern/Run.TXT."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay-' + name)
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ('Seed.ELF', 'Notes.ELF'):
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    shutil.copyfile(os.path.join(OUT, session), os.path.join(over, 'Modern', 'Session.ELF'))
    if run is not None:
        with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
            f.write(run)
    path = os.path.join(OUT, name + '.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def in_order(log, steps):
    pos = 0
    for s in steps:
        at = log.find(s, pos)
        if at < 0:
            return [f'{s!r} missing or out of order']
        pos = at + len(s)
    return []


def control(log):
    fails = in_order(log, ['test\tgui24.seed\tpass', 'proc 1 exit 0', 'modern: every process has ended'])
    for bad in ('session supervisor', 'proc.session', 'proc 2 start'):
        if bad in log:
            fails.append(f'a Run.TXT boot has {bad!r}')
    return fails


def session(log, shot, size):
    fails = in_order(log, [
        'proc 1 start: image 0', 'modern: session supervisor /Modern/Session.ELF',
        'proc 1: start-up Notes', 'shell notice start-up Missing failed: not installed',
        'ready\tsession', 'shell launch Notes', 'proc 1: launch Notes',
    ])
    if len(re.findall(r'^win \d+ open: proc \d+ ', log, re.M)) != 2:
        fails.append('not two Notes windows')
    if 'a comment' in log:
        fails.append('the comment line was started')
    if not os.path.exists(shot):
        fails.append('no screen dump')
    elif ppm(shot)[:2] != size:
        fails.append(f'screen dump is {ppm(shot)[:2]}, not {size}')
    return fails


def ended(log, shot):
    """session.rs itself ends (the test build exits 4 at its first launch request) and comes back."""
    fails = in_order(log, [
        'modern: session supervisor /Modern/Session.ELF', 'proc 1: start-up Notes', 'ready\tsession',
        'shell launch Notes', 'proc 1 exit 4', 'modern: session supervisor restarted as proc 3',
        'proc 3: ready session', 'shell launch Notes', 'proc 3: launch Notes',
    ])
    for bad in ('proc 3: start-up', 'proc 1: launch', 'proc.session'):
        if bad in log:
            fails.append(f'the log has {bad!r}')
    # Notes from the list is proc 2; the restart is proc 3; Notes from its launcher is proc 4.
    owners = re.findall(r'^win \d+ open: proc (\d+) ', log, re.M)
    if owners != ['2', '4'] or re.search(r'^win \d+ closed', log, re.M):
        fails.append(f'not the Notes windows of procs 2 and 4 open: {owners}')
    if not os.path.exists(shot):
        fails.append('no screen dump')
    elif ppm(shot)[:2] != (1280, 800):
        fails.append(f'screen dump is {ppm(shot)[:2]}, not (1280, 800)')
    return fails


def restart(log):
    fails = in_order(log, ['modern: session supervisor /Modern/Session.ELF', 'proc 1: first 0', 'proc 1 exit 3']
                     + [f'modern: session supervisor restarted as proc {p}' for p in range(3, 11)]
                     + ['modern: the session supervisor ended 9 times; not restarted',
                        'diagnostic\terror\tproc.session'])
    pids = re.findall(r'^proc (\d+): restarted (\d+)\r?$', log, re.M)
    if len(pids) != 8 or any(a != b for a, b in pids):
        fails.append(f'restarted instances {pids}')
    # Only the supervisor's verdicts become test events: each restarted instance holds its rights.
    if len(re.findall(r'\ttest\tgui24\.restarted\tpass\r?$', log, re.M)) != 8:
        fails.append('not 8 gui24.restarted test events from a supervisor')
    if len(re.findall(r'^proc \d+ fault 14 ', log, re.M)) != 8:
        fails.append('not 8 faults')
    # The first restart holds GUI26's end right and ends Notes, the first instance's child (#469).
    # Notes' window may open before the first instance exits: app_spawn uses up its slice (#466).
    fails += in_order(log, ['proc 2 start: ', 'win 1 open: proc 2 ', 'proc 2 ended by proc 3',
                            'proc 3: ended notes 2 parent 1 0'])
    fails += in_order(log, ['proc 2 ended by proc 3', 'win 1 closed'])
    if len(re.findall(r'^proc \d+: ended notes ', log, re.M)) != 1:
        fails.append('Notes was not ended exactly once')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    build()
    with open(os.path.join(OUT, 'Notes.ELF'), 'rb') as f:
        notes = f.read()
    run = f'/Modern/Seed.ELF {len(notes)} {zlib.crc32(notes):08x}\n/Modern/Notes.ELF\n'
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=tosdesk0,drive=nv0')
    launch = mon('sendkey meta_l-spc') + '\x01' + mon('sendkey ret') + '\x01\x01'
    cases = [
        ('control', image('control', 'Session.ELF', run), dict(timeout=60, keys=None), control),
        ('scale 1', image('session', 'Session.ELF'), dict(timeout=60, keys=launch, ready=('session', 1)),
         lambda log, shot: session(log, shot, (1280, 800))),
        ('scale 2', image('session', 'Session.ELF'),
         dict(timeout=60, keys=launch, ready=('session', 1), boot_display=b'1920x1080\n'),
         lambda log, shot: session(log, shot, (1920, 1080))),
        ('ended', image('ended', 'SessionTest.ELF'),
         dict(timeout=60, keys=launch + '\x05proc 3: ready session\n' + launch, ready=('session', 1)), ended),
        ('restart', image('restart', 'Ends.ELF'), dict(timeout=40, keys=None), restart),
    ]
    failed = False
    for name, img, kw, judge in cases:
        shot = os.path.join(OUT, name.replace(' ', '') + '.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        log = run_kernel.run(shot=shot, image=img, boot_profile=b'modern\n', **kw)
        if 'refused: CPU lacks' in log:
            print('not run: the CPU lacks what the modern profile needs')
            sys.exit(2)
        fails = judge(log, shot) if name.startswith(('scale', 'ended')) else judge(log)
        fails += [f'the log has {bad!r}' for bad in ('halted', 'panic') if bad in log]
        for line in log.splitlines():
            if line.startswith(('modern: session', 'modern: the session', 'shell ', 'proc 1')):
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
