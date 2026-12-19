"""AD7 application services, issue #41 (docs/AD7-Services.md): standard streams, exit status,
allocation, files on the journaled drive C and source-linked diagnostics, and two applications of
which one crashes, in a modern-profile boot of the debug kernel under QEMU, with QEMU's NVMe disk.

Usage: py -I tools/scripts/test_ad7_services.py

1. Makes target/ad7svc/disk.img (512 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel (NVMeInstall, docs/P7-Install.md): GPT, ESP, drive C and its journal.
   A second compatibility boot writes Modern/Files/Big.TXT (70,000 bytes), which the worker must be
   refused, and Zip.TXT, marked compressed under a name without .Z, which it must read as stored (#235).
2. Builds the fixtures with rustc for x86_64-unknown-none as static PIE ELF images (D15), from the
   repository root so that source locations read tools/fixtures/ad7/<file>.rs: the supervisor
   svc_sup.rs, the worker svc_app.rs (arguments "alpha beta") and the crasher svc_crash.rs twice
   ("panic", "fault"), all on the SDK tools/sdk/tos.rs.
3. Boots the modern profile with Modern/Run.TXT listing them and the installed disk on QEMU's NVMe
   device, TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host".
4. The oracle is the serial log: drive C mounted with its journal; the test events
   services.streams, services.exit, services.crash, services.handles and services.poll pass; the worker's info diagnostic and the
   crasher's panic arrive as AD2 diagnostic events at the source lines marked LINE-OF-REPORT and
   LINE-OF-PANIC; the records exit 7, exit 101 and fault 14; the kernel's counts before and after
   the services, and at the start and the end, are equal, with no file, handle, channel or queued
   byte left; every process ended; no "halted" line.
5. Boots the modern profile twice more with the supervisor's argument "nodrive" (no disk) and
   "fault" (a KERNEL_JOURNAL_FAULT=io kernel: the first commit's first write fails); the worker's
   writes fail with E_IO at close and services.broken passes; in the fault boot drive C turns
   read-only and Svc.TXT is still read whole.
6. check_install.py reads the disk on the host: the journal header is clear, Modern/Files/Svc.TXT
   holds the worker's 5,000 bytes, Other.TXT the peer's line and Empty.TXT nothing, and Crash.TXT
   and New.TXT do not exist.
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
import test_durable  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad7svc')
DISK = 'target/ad7svc/disk.img'
QEMU_IMG = os.path.join(run_kernel.QEMU_DIR, 'qemu-img')
CHECK = [sys.executable, '-I', os.path.join(HERE, 'check_install.py')]
SRC = 'tools/fixtures/ad7/'
# Run.TXT: (image, source, arguments)
IMAGES = [('SvcSup.ELF', 'svc_sup.rs', ''), ('SvcApp.ELF', 'svc_app.rs', 'alpha beta'),
          ('Crash.ELF', 'svc_crash.rs', 'panic'), ('Crash.ELF', 'svc_crash.rs', 'fault')]
TESTS = ['services.streams', 'services.exit', 'services.crash', 'services.handles', 'services.poll',
         'services.large']
SVC = bytes(b'AD7 services '[i % 13] for i in range(5000))
OTHER = b'the peer of a crash\n'
FILE_MAX = 4 << 20
MAX = bytes(i % 251 for i in range(FILE_MAX))   # Max.TXT, at the limit (X1)
BIG = FILE_MAX + 70000                          # Big.TXT, over it, with m at FILE_MAX and e last
# The compatibility boot after the install puts on drive C a file over FILE_MAX, which the service
# reads at any offset (X1), and one marked compressed under a name without .Z, read as stored: its directory entry gets the
# Z attribute as Touch(...,"+Z") would set it (Adam/ABlkDev/ADskA.HC:207; Touch is Adam's, not loaded here).
PREP = (f'U8 *b=CAlloc({BIG});\n'
        f'b[{FILE_MAX}]=\'m\';b[{BIG - 1}]=\'e\';\n'
        'CDirEntry de;\n'
        f'"big=%d\\n",FileWrite("C:/Modern/Files/Big.TXT",b,{BIG})>0;\n'
        '"zip=%d\\n",FileWrite("C:/Modern/Files/Zip.TXT","zip",3)>0;\n'
        'FileFind("C:/Modern/Files/Zip.TXT",&de,FUF_JUST_FILES);\n'
        'de.attr|=RS_ATTR_COMPRESSED;\n'
        'DirNew(Let2Drv(\'C\'),"/Modern/Files",&de,FALSE);\n'
        'de.attr=0;\n'
        '"z=%d\\n",FileFind("C:/Modern/Files/Zip.TXT",&de,FUF_JUST_FILES) && (de.attr&RS_ATTR_COMPRESSED)!=0;\n')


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


def image(mode=''):
    """The boot image; `mode` is the supervisor's argument (nodrive, fault)."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    args = [mode] + [a for _, _, a in IMAGES[1:]]
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/{elf} {a}'.rstrip() + '\n' for (elf, _, _), a in zip(IMAGES, args)))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, fault=None, disk=True, **kw):
    """One boot of a KERNEL_NVME=qemu kernel with the disk on QEMU's NVMe device, or with no disk;
    `fault` is a KERNEL_JOURNAL_FAULT."""
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    if fault:
        os.environ['KERNEL_JOURNAL_FAULT'] = fault
    base, at, _ = test_durable.confine(base)   # TOS_STORAGE_IOMMU=1: confined NVMe (#760)
    drive = f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad7svc0,drive=nv0{at}' if disk else ''
    os.environ['TOS_QEMU_ARGS'] = base + drive
    return run_kernel.run(keys=None, **kw)


def latest_run():
    runs = os.path.join(ROOT, run_kernel.RUNS)
    return max((os.path.join(runs, d) for d in os.listdir(runs) if os.path.exists(os.path.join(runs, d, 'run.json'))),
               key=os.path.getmtime)


def install(base):
    full = os.path.join(ROOT, DISK)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([QEMU_IMG, 'create', '-f', 'raw', full, '512M'], check=True, stdout=subprocess.DEVNULL)
    test = os.path.join(OUT, 'Test.HC')
    with open(test, 'w', newline='\n') as f:
        f.write('"r=%d\\n",NVMeInstall();\n')
    log = boot(base, timeout=180, test=test)
    for line in ('install: done', 'r=1'):
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'install: missing {line!r}')
    src = latest_run()
    with open(test, 'w', newline='\n') as f:
        f.write(PREP)
    log = boot(base, timeout=180, test=test)
    for line in ('big=1', 'zip=1', 'z=1'):
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'prepare: missing {line!r}')
    return os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')


def judge(log):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    fails = []
    for need in ('nvme: 1 of 6 partitions mounted', 'replayed 0 blocks', 'modern: every process has ended'):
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
    # X1: 16 open handles on Big.TXT, over 4 MiB, hold far less heap than one whole file.
    heap = {m.group(1): int(m.group(2)) for m in (re.match(r'modern counts (\w+): .* heap (\d+)', l) for l in lines)
            if m}
    grew = heap.get('large', 1 << 40) - heap.get('open', 0)
    if ' files 16 ' not in counts.get('large', '') or grew >= 1 << 20:
        fails.append(f'counts large: {counts.get("large")}, heap grew {grew} bytes with 16 large files open')
    else:
        print(f'ok   16 open files over FILE_MAX: the heap grew {grew} bytes')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def judge_broken(log, mode):
    """The nodrive and fault boots: (failures)."""
    lines = log.splitlines()
    need = ['modern: every process has ended', '@TOS-EVENT\t1\ttest\tservices.broken\tpass']
    if mode == 'fault':
        need += ['nvme: 1 of 6 partitions mounted', 'journal: fault io fails a write',
                 'drive read-only for this boot']
    else:
        need += ['proc 1: worker 00']
    fails = [f'{mode}: missing {n!r}' for n in need if not any(n in l for l in lines)]
    if mode == 'nodrive' and any('partitions mounted' in l for l in lines):
        fails.append('nodrive: a drive was mounted')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append(f'{mode}: the kernel halted or dumped a fault')
    return fails


def host_check(efi, img):
    """The disk as the host reads it: (failures)."""
    data = os.path.join(OUT, 'data')
    shutil.rmtree(data, ignore_errors=True)
    r = subprocess.run(CHECK + ['check', DISK, efi, img, data], capture_output=True, text=True)
    if r.returncode:
        return [f'check_install: {r.stdout[-1500:]}{r.stderr[-1500:]}']
    files = os.path.join(data, 'Modern', 'Files')
    fails = []
    for name, want in (('Svc.TXT', SVC), ('Other.TXT', OTHER), ('Crash.TXT', None), ('Empty.TXT', b''),
                       ('New.TXT', None), ('Max.TXT', MAX)):
        path = os.path.join(files, name)
        got = open(path, 'rb').read() if os.path.exists(path) else None
        if got != want:
            fails.append(f'{name} on the disk: {None if got is None else got[:40]!r}, expected '
                         f'{None if want is None else want[:40]!r}')
        else:
            print(f'ok   the host reads {name}: {"absent" if want is None else f"{len(want)} bytes"}')
    return fails


def show(log):
    for l in log.splitlines():
        if l.startswith(('modern counts', 'modern CPU:', 'nvme: ', 'journal: ', 'file service: ', 'proc ',
                         '@TOS-EVENT\t1\ttest\t', '@TOS-EVENT\t1\tdiagnostic\t')) and ': bound' not in l:
            print(' ', l.replace('\t', ' '))  # the 63 reports up to the bound are left out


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
    show(log)
    # Without the disk, then with a commit that fails: drive C read-only, Svc.TXT unchanged.
    for mode, kw in (('nodrive', {'disk': False}), ('fault', {'fault': 'io'})):
        log = boot(base, timeout=240, image=image(mode), boot_profile=b'modern', ready=('modern', 1), **kw)
        show(log)
        fails += judge_broken(log, mode)
    fails += host_check(efi, img)
    for f in fails:
        print('FAIL', f)
    print('test_ad7_services:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
