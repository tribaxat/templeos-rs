"""AD7 application services, issue #41 (docs/AD7-Services.md): standard streams, exit status,
allocation, files on the journaled drive C and source-linked diagnostics, and two applications of
which one crashes, in a modern-profile boot of the debug kernel under QEMU, with QEMU's NVMe disk.

Usage: py -I tools/scripts/test_ad7_services.py

1. Makes target/ad7svc/disk.img (256 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel (NVMeInstall, docs/P7-Install.md): GPT, ESP, drive C and its journal.
2. Builds the fixtures with rustc for x86_64-unknown-none as static PIE ELF images (D15), from the
   repository root so that source locations read tools/fixtures/ad7/<file>.rs: the supervisor
   svc_sup.rs, the worker svc_app.rs (arguments "alpha beta") and the crasher svc_crash.rs twice
   ("panic", "fault"), all on the SDK tools/sdk/tos.rs.
3. Boots the modern profile with Modern/Run.TXT listing them and the installed disk on QEMU's NVMe
   device, TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host".
4. The oracle is the serial log: drive C mounted with its journal; the test events
   services.streams, services.exit and services.crash pass; the worker's info diagnostic and the
   crasher's panic arrive as AD2 diagnostic events at the source lines marked LINE-OF-REPORT and
   LINE-OF-PANIC; the records exit 7, exit 101 and fault 14; the kernel's counts before and after
   the services, and at the start and the end, are equal, with no file, handle, channel or queued
   byte left; every process ended; no "halted" line.
5. check_install.py reads the disk on the host: the journal header is clear, Modern/Files/Svc.TXT
   holds the worker's 5,000 bytes and Other.TXT the peer's line, and Crash.TXT does not exist.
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
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad7svc')
DISK = 'target/ad7svc/disk.img'
QEMU_IMG = os.path.join(run_kernel.QEMU_DIR, 'qemu-img')
CHECK = [sys.executable, '-I', os.path.join(HERE, 'check_install.py')]
SRC = 'tools/fixtures/ad7/'
# Run.TXT: (image, source, arguments)
IMAGES = [('SvcSup.ELF', 'svc_sup.rs', ''), ('SvcApp.ELF', 'svc_app.rs', 'alpha beta'),
          ('Crash.ELF', 'svc_crash.rs', 'panic'), ('Crash.ELF', 'svc_crash.rs', 'fault')]
TESTS = ['services.streams', 'services.exit', 'services.crash']
SVC = bytes(b'AD7 services '[i % 13] for i in range(5000))
OTHER = b'the peer of a crash\n'


def marker(src, tag):
    """The 1-based line of `src` that holds `tag`."""
    with open(os.path.join(ROOT, SRC, src)) as f:
        return next(i for i, l in enumerate(f, 1) if tag in l)


def build():
    for elf, src, _ in IMAGES:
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
    for elf, _, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/{elf} {args}'.rstrip() + '\n' for elf, _, args in IMAGES))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, **kw):
    """One boot of a KERNEL_NVME=qemu kernel with the disk on QEMU's NVMe device."""
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad7svc0,drive=nv0'
    return run_kernel.run(keys=None, **kw)


def latest_run():
    runs = os.path.join(ROOT, run_kernel.RUNS)
    return max((os.path.join(runs, d) for d in os.listdir(runs) if os.path.exists(os.path.join(runs, d, 'run.json'))),
               key=os.path.getmtime)


def install(base):
    full = os.path.join(ROOT, DISK)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([QEMU_IMG, 'create', '-f', 'raw', full, '256M'], check=True, stdout=subprocess.DEVNULL)
    test = os.path.join(OUT, 'Test.HC')
    with open(test, 'w', newline='\n') as f:
        f.write('"r=%d\\n",NVMeInstall();\n')
    log = boot(base, timeout=180, test=test)
    for line in ('install: done', 'r=1'):
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'install: missing {line!r}')
    src = latest_run()
    return os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')


def judge(log):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    fails = []
    for need in ('nvme: 1 of 3 partitions mounted', 'replayed 0 blocks', 'modern: every process has ended'):
        if not any(need in l for l in lines):
            fails.append(f'missing: {need}')
    events = [l.split('\t')[2:] for l in lines if l.startswith('@TOS-EVENT\t1\t')]
    verdicts = {e[1]: e[2] for e in events if e[0] == 'test'}
    fails += [f'test {t}: {verdicts.get(t, "missing")}' for t in TESTS if verdicts.get(t) != 'pass']
    diags = [e[1:] for e in events if e[0] == 'diagnostic' and e[2] == 'app.source']
    report = rf'proc \d+ {SRC}svc_app\.rs:{marker("svc_app.rs", "LINE-OF-REPORT")}:\d+: worker report'
    panic = (rf'proc \d+ {SRC}svc_crash\.rs:{marker("svc_crash.rs", "LINE-OF-PANIC")}:\d+: '
             r'panic: index out of bounds: the len is 3 but the index is 7')
    for level, pattern in (('info', report), ('error', panic)):
        if not any(d[0] == level and re.fullmatch(pattern, d[2]) for d in diags):
            fails.append(f'no {level} diagnostic matching {pattern!r}; got {diags}')
    for pattern in (r'proc \d+ exit 7', r'proc \d+ exit 101', r'proc \d+ fault 14 .*'):
        if not any(re.fullmatch(pattern, l) for l in lines):
            fails.append(f'no record matching {pattern!r}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', l) for l in lines) if m}
    for a, b in (('start', 'end'), ('before', 'after')):
        if a not in counts or counts[a] != counts.get(b):
            fails.append(f'counts {a} and {b} differ: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def host_check(efi, img):
    """The disk as the host reads it: (failures)."""
    data = os.path.join(OUT, 'data')
    shutil.rmtree(data, ignore_errors=True)
    r = subprocess.run(CHECK + ['check', DISK, efi, img, data], capture_output=True, text=True)
    if r.returncode:
        return [f'check_install: {r.stdout[-1500:]}{r.stderr[-1500:]}']
    files = os.path.join(data, 'Modern', 'Files')
    fails = []
    for name, want in (('Svc.TXT', SVC), ('Other.TXT', OTHER), ('Crash.TXT', None)):
        path = os.path.join(files, name)
        got = open(path, 'rb').read() if os.path.exists(path) else None
        if got != want:
            fails.append(f'{name} on the disk: {None if got is None else got[:40]!r}, expected '
                         f'{None if want is None else want[:40]!r}')
        else:
            print(f'ok   the host reads {name}: {"absent" if want is None else f"{len(want)} bytes"}')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    efi, img = install(base)
    build()
    log = boot(base, timeout=240, image=image(), boot_profile=b'modern', ready=('modern', 1))
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    for l in log.splitlines():
        if l.startswith(('modern counts', 'modern CPU:', 'nvme: ', 'journal: ', 'proc ')) \
                or l.startswith(('@TOS-EVENT\t1\ttest\t', '@TOS-EVENT\t1\tdiagnostic\t')):
            print(' ', l.replace('\t', ' '))
    fails += host_check(efi, img)
    for f in fails:
        print('FAIL', f)
    print('test_ad7_services:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
