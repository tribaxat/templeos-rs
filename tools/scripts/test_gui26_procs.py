"""GUI26 process and resource calls, issue #377 (docs/AD6-Process-Contract.md, decision I111), in
two modern-profile boots of the debug kernel under QEMU on an NVMe disk image, at two scales.

Usage: py -I tools/scripts/test_gui26_procs.py

1. Makes target/gui26procs/disk.img and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does, and keeps a copy that each boot starts
   from.
2. Builds the supervisor tools/fixtures/gui26/sup.rs and the probe tools/fixtures/gui26/probe.rs
   with rustc for x86_64-unknown-none (D15). Modern/Run.TXT lists the supervisor with the
   probe's size and CRC-32, which it installs as `probe`, then the probe four times: plain, `bad`
   (the culprit), `spin` and `view`.
3. Boots the modern profile at the firmware's 1280x800 (scale 1) and with Display.TXT asking for
   1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host". The supervisor runs
   the rows list, totals, confine, malformed, end, force and view, then the view keeps its window
   open while the host saves two frames bracketed by guest hashes. For force (GUI4) the host presses
   Alt+F4 on tree's window, waits until it is marked not responding and presses it again.
The test needs every row's `test gui26.<row> pass`, the culprit's page fault, the end of the
spinner by the culprit logged, the kernel's counts equal before and after the rows, a screen dump
of the frame buffer's size with the hash the kernel logged, and no halt, panic or fault dump.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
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
from test_ad11_windows import counts, mon  # noqa: E402
from test_display import fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui26procs')
DISK = 'target/gui26procs/disk.img'
IMAGES = [('G26Sup.ELF', 'tools/fixtures/gui26/sup.rs'), ('G26Probe.ELF', 'tools/fixtures/gui26/probe.rs')]
ROWS = ['list', 'totals', 'confine', 'malformed', 'end', 'force', 'view']
VIEW = 'proc 1: test gui26.view pass'
# GUI4: once the supervisor logs `force`, tree's window has the focus; Alt+F4 asks it to close, and
# once it is marked not responding a second Alt+F4 ends it with what it launched.
KEYS = '\x05proc 1: force\n' + mon('sendkey alt-f4') + '\x05win not responding \n' + mon('sendkey alt-f4')
CASES = [('1280x800 scale 1', None, (1280, 800)), ('1920x1080 scale 2', b'1920x1080\n', (1920, 1080))]


def build():
    """Both images; returns the probe's bytes."""
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src]
        subprocess.run(cmd, check=True, cwd=ROOT)
    return open(os.path.join(OUT, IMAGES[1][0]), 'rb').read()


def image(probe):
    """The boot image: the tree, the patches and /Modern with the images and Run.TXT."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    sup, p = (f'/Modern/{e}' for e, _ in IMAGES)
    run = [f'{sup} {len(probe)} {zlib.crc32(probe):08x}', p, f'{p} bad', f'{p} spin', f'{p} view']
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(line + '\n' for line in run))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def check_frame(log, shots, size):
    """Require a stable interval. Never let another dump excuse corrupt pixels or geometry."""
    lines = log.replace('\r\n', '\n').split('\n')[:-1]
    events = [x for x in lines if x == VIEW or x.startswith(('proc 1: gui26 dump ', 'proc 1: gui26 ack ',
                                                             'win screen hash '))]
    if VIEW not in events:
        return ['no completed view']
    events = events[events.index(VIEW):]
    if (len(events) != 8 or events[2:4] != ['proc 1: gui26 dump a', 'proc 1: gui26 ack a']
            or events[5:7] != ['proc 1: gui26 dump b', 'proc 1: gui26 ack b']
            or not all(re.fullmatch(r'win screen hash [0-9a-f]{16}', x) for x in events[1::3])):
        return ['missing or out-of-order screen hash or dump acknowledgement']
    hashes = [x[-16:] for x in events[1::3]]
    fails = []
    if hashes[0] != hashes[1] != hashes[2]:
        fails.append('screen changed across both dumps')
    for shot, before, after in zip(shots, hashes[:-1], hashes[1:], strict=True):
        if not os.path.exists(shot):
            fails.append(f'no screen dump {shot}')
            continue
        w, h, px = ppm(shot)
        actual = f'{fnv(px):016x}'
        if (w, h) != size or actual not in (before, after):
            fails.append(f'{shot}: screen {w}x{h} hash {actual}, expected {size} between {before} and {after}')
    return fails


def judge(log, shots, size):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 6 partitions mounted', 'proc 1: gui26 setup ok',
                                             'force close: its window does not respond', 'win not responding none')
             if not any(need in x for x in lines)]
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test gui26\.(\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{row}: {verdicts.get(row, "missing")}' for row in ROWS if verdicts.get(row) != 'pass']
    culprit = re.search(r'^proc (\d+) start: image 2,', log, re.M)
    spin = re.search(r'^proc (\d+) start: image 3,', log, re.M)
    if not culprit or not re.search(rf'^proc {culprit[1]} fault 14 ', log, re.M):
        fails.append('the culprit did not end with fault 14')
    if not culprit or not spin or not re.search(rf'^proc {spin[1]} ended by proc {culprit[1]}\r?$', log, re.M):
        fails.append('the culprit did not end the spinner')
    # The supervisor's heap keeps page tables: the pool's free frames plus its own must match.
    before, after = counts(log, 'before'), counts(log, 'after')
    own = dict(re.findall(r'proc 1: sup frames (\w+) (\d+)', log))
    if before is None or after is None or before[1:] != after[1:] or len(own) != 2 or \
            int(before[0]) + int(own['before']) != int(after[0]) + int(own['after']):
        fails.append(f'counts before {before} and after {after} the rows differ, own frames {own}')
    if 'proc.deadlock' in log:
        fails.append('every process blocked: the view does not wait on its window')
    if any(x == 'halted' or x.startswith('fault 0x') or 'panic' in x for x in lines):
        fails.append('the kernel halted, panicked or dumped a fault')
    fails += check_frame(log, shots, size)
    return fails, None


def capture(img, display, shots):
    keys = KEYS
    for key, shot in zip('ab', shots, strict=True):
        if os.path.exists(shot):
            os.remove(shot)
        # The supervisor requests a dump only after hashing. Resume and acknowledge
        # it through the view so the next hash cannot precede this monitor command.
        keys += f'\x05proc 1: gui26 dump {key}\n' + mon('stop')
        keys += mon('screendump ' + os.path.abspath(shot).replace(os.sep, '/')) + mon('cont') + key
    return run_kernel.run(timeout=150, keys=keys, ready=('modern', 1), image=img,
                          boot_profile=b'modern\n', boot_display=display, finish_after='proc 1: gui26 ack b')


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    clean = os.path.join(OUT, 'installed.img')
    shutil.copyfile(os.path.join(ROOT, DISK), clean)
    img = image(build())
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=g26p0,drive=nv0'
    failed = False
    for name, display, size in CASES:
        shutil.copyfile(clean, os.path.join(ROOT, DISK))
        shots = [os.path.join(OUT, f'{size[0]}x{size[1]}-{key}.ppm') for key in 'ab']
        log = capture(img, display, shots)
        with open(os.path.join(OUT, f'serial-{size[0]}.log'), 'w', newline='\n') as f:
            f.write(log)
        fails, not_run = judge(log, shots, size)
        if not_run:
            print(f'not run: {not_run}')
            return 2
        for x in log.splitlines():
            if re.search(r'proc 1: (test gui26|totals|result|gui26 )|modern counts|ended by', x):
                print(' ', x)
        if fails:
            failed = True
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    print('test_gui26_procs:', 'FAIL' if failed else 'ok')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
