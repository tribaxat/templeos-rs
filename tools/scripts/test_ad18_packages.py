"""AD18, issue #63 (docs/AD18-Packages.md): applications built in the guest are installed with
their build record and a revision of their project's history, updated, removed, returned to the
previous version across journal cuts, refused with a record that does not match, exported as one
.XFILE package (D27) in the guest, which the host's export of the same disk equals byte for byte,
and installed from the package in a blank VM, where its sources rebuild the same bytes.

Usage: py -I tools/scripts/test_ad18_packages.py [SDK image]

The SDK image defaults to target/sdk/sdk.img (docs/AD17-SDK.md); without it the test is "not run"
(exit 2).
1. Makes target/ad18pkg/disk.img (512 MiB) and installs onto it with compatibility boots, as
   test_ad7_services.py does, and copies it to target/ad18pkg/blank.img for step 5.
2. Builds the runtime and `build` as test_ad17_wasi.py does, and the supervisor
   tools/fixtures/ad18/sup.rs.
3. Boots the modern profile of a KERNEL_NVME=qemu kernel under TOS_QEMU_ARGS_BASE (default
   "-accel whpx -cpu host") with "-nic none" and the SDK image as NVMe namespace 2, once per
   phase, each on the disk the boot before left:
     first   ad18.record, ad18.install, ad18.remove, ad18.reject, ad18.update, ad18.previous,
             ad18.export: Tally 2 installed, Tally 1 kept, Tally 2 exported to tally/Tally.XFILE,
             Tally 3 built in the project
     cut     a KERNEL_JOURNAL_FAULT=commit kernel: app_previous stops at the commit point; the
             host finds a committed journal header
     check   the replay returned to Tally 1, which runs (ad18.recover)
     cut     a KERNEL_JOURNAL_FAULT=data kernel: app_previous stops before the commit point; the
             host finds a clear header
     check   Tally 1 still runs (ad18.recover)
     cut     a KERNEL_JOURNAL_FAULT=commit kernel: the install of Tally 3 stops after its first
             commit, its revision checkpoint
     installed  Tally 1 still runs; the install then succeeds as revision 6, checkpoint 5 being
             the cut install's (ad18.cutinstall)
4. Between the first boot and the cuts, tools/scripts/app_export.py exports Tally 2 from the disk
   into target/ad18pkg/Tally.XFILE, which must equal the guest's tally/Tally.XFILE byte for byte
   and hold the manifest, the image, the record and the four sources.
5. Boots blank.img once with the supervisor built with --cfg import, holding the package and its
   sources as a files_write request (target/ad18pkg/import.bin): it installs the package, runs it
   and builds the sources (ad18.import). The host reads the project's built App.ELF and Build.REC
   back and requires the package's bytes.
Each normal boot needs its rows passing, the kernel's counts equal at its start and end, every
process ended, and no halt, panic or fault dump. Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, the SDK image and rustc with the
x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import app_export  # noqa: E402
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad17_wasi as ad17w  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_durable  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad18pkg')
DISK = 'target/ad18pkg/disk.img'
BLANK = 'target/ad18pkg/blank.img'
FIRST = ['ad18.record', 'ad18.install', 'ad18.remove', 'ad18.reject', 'ad18.update', 'ad18.previous', 'ad18.export']
# (phase arguments, journal fault, rows, journal header after the boot)
CUTS = [(['cut', 'previous'], 'commit', [], 'committed'), (['check', '1'], None, ['ad18.recover'], None),
        (['cut', 'previous'], 'data', [], 'clear'), (['check', '1'], None, ['ad18.recover'], None),
        (['cut', 'install'], 'commit', [], 'committed'), (['installed'], None, ['ad18.cutinstall'], None)]


def compile_sup(elf, *extra):
    subprocess.run([ad6.RUSTC, *ad17w.FLAGS, '-C', 'opt-level=1', '-C', 'strip=debuginfo', '--check-cfg', 'cfg(import)',
                    *extra, '-o', os.path.join(OUT, elf), os.path.join(ROOT, 'tools', 'fixtures', 'ad18', 'sup.rs')],
                   check=True)


def build():
    """The runtime and `build` (in OUT) and the supervisor; their `size crc` arguments."""
    ad17w.OUT = OUT
    ad17w.build()
    compile_sup('Ad18Sup.ELF')
    sizes = []
    for elf in ('Wasi.ELF', 'Build.ELF'):
        data = open(os.path.join(OUT, elf), 'rb').read()
        sizes.append(f'{len(data)} {zlib.crc32(data):08x}')
    return sizes


def image(sup, args):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for src, elf in ((sup, 'Ad18Sup.ELF'), ('Wasi.ELF', 'Wasi.ELF'), ('Build.ELF', 'Build.ELF')):
        shutil.copyfile(os.path.join(OUT, src), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Ad18Sup.ELF {" ".join(args)}\n/Modern/Wasi.ELF\n/Modern/Build.ELF\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(name, disk, sdk, base, args, fault=None, sup='Ad18Sup.ELF'):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5', 'KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    if fault:
        os.environ['KERNEL_JOURNAL_FAULT'] = fault
    os.environ['TOS_QEMU_ARGS'] = (
        f'{base} -nic none -drive file={disk},format=raw,if=none,id=nv0 '
        f'-drive file={sdk},format=raw,if=none,id=sdk,readonly=on '
        '-device nvme,serial=ad18p0,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    try:
        log = run_kernel.run(keys=None, timeout=900, image=image(sup, args), boot_profile=b'modern',
                             ready=('modern', 1))
    finally:
        os.environ.pop('KERNEL_JOURNAL_FAULT', None)
    with open(os.path.join(OUT, f'{name}.log'), 'w', newline='\n') as f:
        f.write(log)
    for x in log.splitlines():
        if re.match(r'(proc 1: (sup |test )|app (install|previous)|checkpoint |journal: )', x):
            print(f'  [{name}]', x[:200])
    return log


def judge(log, rows, fault):
    """(failures, not_run) of one boot."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [] if any('journal: partition' in x for x in lines) else ['drive C has no journal']
    if fault:
        if f'journal: fault {fault} stops the machine' not in log:
            fails.append(f'no {fault} cut')
        if re.search(r'^app (previous|install): ', log, re.M):
            fails.append('the call went on after its cut')
        return fails, None
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test (ad18\.\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{r}: {verdicts.get(r, "missing")}' for r in rows if verdicts.get(r) != 'pass']
    if 'proc 1: sup done' not in lines or 'modern: every process has ended' not in log:
        fails.append('the supervisor did not finish, or a process did not end')
    if any(x == 'halted' or x.startswith(('fault 0x', 'panic')) for x in lines):
        fails.append('the kernel halted, panicked or dumped a fault')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    return fails, None


def check_export(disk):
    """The guest's package tally/Tally.XFILE, which the host's export of the same disk must equal
    byte for byte, as {member: bytes}; failures."""
    host = app_export.export(os.path.join(ROOT, disk), 'Tally', os.path.join(OUT, 'Tally.XFILE'))
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(os.path.join(ROOT, disk), tmp)
        guest = open(os.path.join(tmp, 'Modern', 'Files', 'tally', 'Tally.XFILE'), 'rb').read()
    fails = [] if guest == host else [f'the guest package ({len(guest)} bytes) differs from the host export ({len(host)})']
    members = dict(app_export.unpack(guest))
    want = ['App.TXT', 'App.ELF', 'Build.REC', 'src/greet.txt', 'src/main.rs', 'src/note.rs', 'src/tos.rs']
    if list(members) != want:
        fails.append(f'package members {list(members)}, expected {want}')
    return members, fails


def files_request(project, app, package, members):
    """klib::app::files_request of the package and its sources in `project`."""
    files = [(f'{project}/{app}.XFILE', package)] + [(f'{project}/{n[4:]}', d) for n, d in members.items()
                                                     if n.startswith('src/')]
    r = b''
    for p, d in files:
        p = p.encode()
        r += len(p).to_bytes(2, 'little') + len(d).to_bytes(4, 'little') + p + d
    return r


def main():
    sdk = sys.argv[1] if len(sys.argv) > 1 else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        print(f'not run: no SDK image {sdk} (docs/AD17-SDK.md, "Commands")')
        return 2
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    shutil.copyfile(os.path.join(ROOT, DISK), os.path.join(ROOT, BLANK))
    sizes = ' '.join(build()).split()

    fails, not_run = judge(boot('first', DISK, sdk, base, ['first', *sizes]), FIRST, None)
    if not_run:
        print('not run:', not_run)
        return 2
    if not fails:
        members, f = check_export(DISK)
        fails += f
        package = open(os.path.join(OUT, 'Tally.XFILE'), 'rb').read()
        app, version = app_export.record(members['Build.REC'])[:2]
        project = 'tally'
    for i, (args, fault, rows, header) in enumerate(CUTS if not fails else []):
        name = '-'.join(args) + f'-{fault or i}'
        f, _ = judge(boot(name, DISK, sdk, base, [args[0], *sizes, *args[1:]], fault), rows, fault)
        if header:
            h = test_durable.journal_header(DISK)
            got = 'committed' if h[:8] == b'TOSJRNL1' else 'clear' if h == bytes(512) else h[:16].hex()
            if got != header:
                f.append(f'journal header after the {fault} cut: {got}, expected {header}')
        fails += [f'{args[0]} {fault or ""}: {x}' for x in f]
        if f:
            break

    if not fails:
        req = os.path.join(OUT, 'import.bin')
        with open(req, 'wb') as fh:
            fh.write(files_request(project, app, package, members))
        os.environ['AD18_IMPORT'] = req
        try:
            compile_sup('Ad18Import.ELF', '--cfg', 'import')
        finally:
            os.environ.pop('AD18_IMPORT')
        log = boot('import', BLANK, sdk, base, ['import', *sizes, project, app, version], sup='Ad18Import.ELF')
        f, _ = judge(log, ['ad18.import'], None)
        fails += [f'import: {x}' for x in f]
        if not f:
            with tempfile.TemporaryDirectory() as tmp:
                app_export.extract(os.path.join(ROOT, BLANK), tmp)
                built = os.path.join(tmp, 'Modern', 'Files', project)
                for n in ('App.ELF', 'Build.REC'):
                    got = open(os.path.join(built, n), 'rb').read()
                    same = got == members[n]
                    print(f'{"ok  " if same else "FAIL"} the blank VM rebuilt {n}: {len(got)} bytes, '
                          f'CRC-32 {zlib.crc32(got):08x}, package {zlib.crc32(members[n]):08x}')
                    if not same:
                        fails.append(f'the rebuilt {n} differs from the package')
    for f in fails:
        print('FAIL', f)
    print('test_ad18_packages:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
