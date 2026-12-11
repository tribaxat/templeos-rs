"""AD19 staging and activation through calls 37 and 38 (U5, #310; docs/AD19-Update.md "The two calls"),
image files only.

Usage: py -I tools/scripts/test_ad19_stage.py

Every kernel and the selector are KERNEL_NVME=qemu builds; every boot uses -accel whpx (TOS_QEMU_ARGS_BASE
overrides), the modern ones with -cpu host; the disk is target/ad19stage/disk.img.
  0. update_sign.py makes a throwaway key under target/ad19stage/key; the supervisor fixture
     tools/fixtures/ad19/sup.rs is built against the tls crate with that public key compiled in. The
     candidate is the run's kernel and a RAM disk image holding only /Modern (the fixture, argument
     `candidate`), signed as version u5-candidate.
  1. install: a compatibility boot installs onto a blank 512 MiB disk; slot A's image holds the full tree,
     /Modern with the fixture (argument `stage`) and the candidate's four files under /Cand;
  2. copy: a compatibility boot through the selector copies /Cand to the file service's directory
     C:/Modern/Files/ on drive C;
  3. stage: a modern boot through the selector runs the fixture on slot A: it checks the refusals and the
     signature, stages slot B (aborted, with a changed byte, then whole) and activates it; check_install.py
     reads B the trial with two tries;
  4. trial: the selector boots B as a trial; the candidate checks the refusals of a pending trial and
     confirms;
  5. kept: B boots as the active slot; check_install.py reads B active, A and B confirmed, B verifying.
The confined probe's refusals of calls 37 and 38 (E_RIGHTS) are test_ad16_policy.py's.
Exits 1 on the first failed oracle, 2 when the CPU lacks what the modern profile needs.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage   # noqa: E402
import run_kernel   # noqa: E402
import test_ad13_https as https   # noqa: E402
import test_ad6_memory as mem   # noqa: E402
import test_install   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad19stage')
DISK = 'target/ad19stage/disk.img'
KEY = os.path.join(OUT, 'key')
SIGN = [sys.executable, '-I', os.path.join(HERE, 'update_sign.py')]
CHECK = test_install.CHECK
NAMES = ('Upd.KER', 'Upd.IMG', 'Upd.MAN', 'Upd.SIG')
# Adam's Copy is not compiled when Test.HC replaces StartOS.HC; the kernel's FileRead and FileWrite are.
COPY = ('DirMk("C:/Modern");\nDirMk("C:/Modern/Files");\nI64 size;\nU8 *buf;\n'
        + ''.join(f'buf=FileRead("B:/Cand/{n}",&size);\n'
                  f'"copied {n} %d\\n",FileWrite("C:/Modern/Files/{n}",buf,size);\nFree(buf);\n' for n in NAMES))


def overlay(name, files, run_line):
    """A directory with /Modern/Ad19Sup.ELF, its Run.TXT line and `files` (path to source)."""
    over = os.path.join(OUT, name)
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    shutil.copyfile(os.path.join(OUT, 'Ad19Sup.ELF'), os.path.join(over, 'Modern', 'Ad19Sup.ELF'))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Ad19Sup.ELF {run_line}\n')
    for dst, src in files.items():
        os.makedirs(os.path.dirname(os.path.join(over, dst)), exist_ok=True)
        shutil.copyfile(src, os.path.join(over, dst))
    return over


def write(name, data):
    path = os.path.join(OUT, name)
    with open(path, 'wb') as f:
        f.write(data)
    return path


def candidate():
    """Builds the fixture and the kernel, then the signed candidate; returns slot A's image path."""
    shutil.rmtree(KEY, ignore_errors=True)
    subprocess.run(SIGN + ['init', '--dir', KEY], check=True)
    os.environ['AD19_UPDATE_KEY'] = subprocess.run(SIGN + ['key', '--dir', KEY], check=True, capture_output=True,
                                                   text=True).stdout.strip()
    mem.OUT = OUT
    https.build_app(os.path.join('tools', 'fixtures', 'ad19', 'sup.rs'), 'Ad19Sup.ELF')
    mem.build_kernel()
    img = write('Cand.IMG', mkimage.build_image([overlay('cand', {}, 'candidate')], free_mb=1))
    subprocess.run(SIGN + ['sign', mem.KERNEL, img, 'u5-candidate', os.path.join(OUT, 'Upd'), '--dir', KEY],
                   check=True)
    files = {f'Cand/{n}': p for n, p in zip(NAMES, (mem.KERNEL, img, os.path.join(OUT, 'Upd.MAN'),
                                                     os.path.join(OUT, 'Upd.SIG')))}
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = overlay('slota', files, 'stage')
    return write('SlotA.IMG', mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))


def select_boot(profile=None, test='"no Test.HC\\n";\n'):
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -cpu host -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=ad19s0,drive=nv0')
    path = os.path.join(OUT, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(test)
    log = run_kernel.run(timeout=240, test=path, keys=None, selector=True, boot_profile=profile)
    with open(os.path.join(OUT, f'boot{select_boot.n}.log'), 'w', newline='\n') as f:
        f.write(log)
    select_boot.n += 1
    if 'refused: CPU lacks' in log:
        print('not run: the CPU lacks what the modern profile needs')
        sys.exit(2)
    if any(x == 'halted' or x.startswith('fault 0x') for x in log.splitlines()) and profile:
        sys.stdout.write(log[-3000:])
        raise SystemExit('the kernel halted or dumped a fault')
    return log


select_boot.n = 1


def record(*want):
    out = subprocess.run(CHECK + ['record', DISK], check=True, capture_output=True, text=True).stdout
    print(out.strip())
    for w in want:
        if w not in out:
            raise SystemExit(f'record: missing {w!r}')


def main():
    os.makedirs(OUT, exist_ok=True)
    os.makedirs(test_install.DIR, exist_ok=True)   # source_boot writes its Test.HC there
    test_install.env()
    os.environ.pop('KERNEL_UPDATE_FAULT', None)
    slot_a = candidate()

    test_install.blank(DISK, '512M')
    log = test_install.source_boot(DISK, image=slot_a)
    test_install.need(log, 'install: done', 'r=1')

    log = select_boot(test=COPY)
    test_install.need(log, 'select: starting slot A', *[f'copied {n} ' for n in NAMES])

    modern = b'modern\n'
    log = select_boot(modern)
    test_install.need(log, 'select: starting slot A', 'boot profile: modern', 'test ad19.refuse pass',
                      'test ad19.signature pass', 'test ad19.abort pass', 'test ad19.digest pass',
                      'test ad19.stage pass', 'test ad19.activate pass', 'update: slot B staged',
                      'update: slot B is the trial', 'ad19 done ok')
    record("'trial': 1, 'tries': 2")

    log = select_boot(modern)
    test_install.need(log, 'select: starting slot B', 'ad19 candidate running', 'test ad19.confirm pass',
                      'update: slot B confirmed', 'ad19 done ok')

    log = select_boot(modern)
    test_install.need(log, 'select: starting slot B', 'ad19 candidate running', 'test ad19.kept pass',
                      'ad19 done ok')
    record("'active': 1, 'trial': 255, 'tries': 0, 'confirmed': 3")
    out = subprocess.run(CHECK + ['slots', DISK], check=True, capture_output=True, text=True).stdout
    print(out.strip())
    print('test_ad19_stage: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
