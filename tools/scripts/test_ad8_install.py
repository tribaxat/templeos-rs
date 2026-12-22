"""AD8 projects, checkpoints and installed applications, issue #43 (docs/AD8-Install.md), in
modern-profile boots of the debug kernel under QEMU on one NVMe disk image, across reboots and
journal cuts.

Usage: py -I tools/scripts/test_ad8_install.py

1. Makes target/ad8inst/disk.img (512 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel (NVMeInstall, docs/P7-Install.md): GPT, ESP, drive C and its journal.
2. Builds tools/fixtures/ad8/sup.rs (the supervisor) and hello.rs (the application to install)
   with rustc for x86_64-unknown-none as static PIE ELF images (D15), on the SDK tools/sdk/tos.rs.
   Modern/Run.TXT lists the supervisor with its phase and the size and CRC-32 of hello's image
   and of image 2, Junk.BIN, a file that is no ELF image; image 3, Large.BIN, is over 4 MiB.
   A second compatibility boot seeds drive C with what the file service cannot write (SEED).
3. Boots the modern profile once per phase, each on the disk the boot before left, under
   TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"):
     refused    ad8.refused (#827): installs with a build record where a regular file has the place
                of Apps/Plain are E_EXIST, twice, and leave every byte of the disk as it was
     refused    the same on a copy of the disk whose directory Apps is marked as a regular file
     recorded   ad8.recorded: the same install without the file, with and without a directory
     session    a boot without Run.TXT, whose fixed session supervisor is the fixture: ad8.refused
                with an approved install, again on an unchanged disk
     flat       the same on the copy whose Apps is a regular file, where provisioning image 2 is E_IO
     control    the same boot with the fixture's --cfg control: ad8.recorded with an approval
     setup      tests ad8.project, ad8.checkpoint, ad8.manifest and ad8.install
     reboot     ad8.survive: the project, its checkpoints and the installed app after a reboot
     update     a KERNEL_JOURNAL_FAULT=commit kernel: installing version 2 stops at the commit
                point; the host finds a committed journal header
     committed  the replay installs version 2, whose manifest of version 2 grants 64 MiB, which
                its process gets (ad8.recover, X2)
     update     a KERNEL_JOURNAL_FAULT=data kernel: installing version 3 stops before the commit
                point; the host finds a clear header
     discarded  version 2 is still installed and runs with its grant (ad8.recover), then
                ad8.remove
   Each normal boot needs drive C mounted with its journal, its test events passing, the kernel's
   counts equal at the start and the end with no file, handle, channel or queued byte left, and
   no halt or fault dump.
4. check_install.py reads the disk on the host: the journal header is clear; Modern/Files holds
   the project's last files, Modern/History its three checkpoints, and Modern/Apps no Hello; the
   regular file Modern/Apps/Plain is as seeded, without a checkpoint of its project.
With TOS_STORAGE_IOMMU=1 every boot runs a KERNEL_IOMMU=qemu kernel on q35 with QEMU's intel-iommu and
the NVMe controller at 00:04.0 in its own VT-d domain (#760); each modern boot then also needs that
domain and no fault.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import hashlib
import os
import re
import shutil
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_durable  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad8inst')
DISK = 'target/ad8inst/disk.img'
SRC = 'tools/fixtures/ad8/'
JUNK = b'not an ELF image\n' * 8
LARGE = bytes((4 << 20) + 1)   # image 3, over app_install's 4 MiB (FILE_MAX, X1)
# The disk copy on which Modern/Apps is a regular file.
FLAT = 'target/ad8inst/flat.img'
# Projects with a build of Hello, its sources and its Build.REC (#827). Plain's application path is a
# regular file; Ready and Held have an empty application directory, Fresh and Guard none.
RECORDED = ('Plain', 'Fresh', 'Ready', 'Guard', 'Held')
MAIN = b'// the recorded source\n'
# The seed boot (compatibility profile) puts on drive C what the file service cannot write: a
# file over 4 MiB (FILE_MAX), a compressed file and a name with a leading dot in their own projects, and
# installed applications whose manifest names another directory (Alias), whose image changed
# after its manifest (Tamp), whose directory holds a directory (Sub) or a dot name (Dot); and
# directories where a restore (Clash/A.TXT) or an install (Apps/Clash/App.ELF) would write a
# file. B: is the RAM disk.
SEED = (f'U8 *b=CAlloc({(4 << 20) + 1}),*s;\nI64 n=0,z;\n'
        + ''.join(f'DirMk("C:/Modern/{d}");\n' for d in (
            'Files/Large', 'Files/Packed', 'Files/Odd', 'Apps', 'Apps/Alias', 'Apps/Tamp', 'Apps/Sub', 'Apps/Sub/D',
            'Apps/Ready', 'Apps/Held', *(f'Files/{n}' for n in RECORDED),
            'Apps/Dot', 'Apps/Clash', 'Apps/Clash/App.ELF', 'Files/Clash', 'Files/Clash/A.TXT', 'History',
            'History/Clash', 'History/Clash/1', 'Files/Long', 'Files/Long/abcdefghijklmnopqrstuvwxyz0123456789',
            *('Files/Deep' + '/d' * i for i in range(8))))
        # Reachable parents with children outside AD7's depth and path byte limits.
        + 'n+=FileWrite("C:/Modern/Files/Deep/d/d/d/d/d/d/d/x","x",1)>0;\n'
        'n+=FileWrite("C:/Modern/Files/Long/abcdefghijklmnopqrstuvwxyz0123456789/'
        'abcdefghijklmnopqrstuvwxyz0123456789","x",1)>0;\n'
        f'n+=FileWrite("C:/Modern/Files/Large/Big.TXT",b,{(4 << 20) + 1})>0;\n'
        'n+=FileWrite("C:/Modern/Files/Packed/A.TXT.Z","zip",3)>0;\n'
        'n+=FileWrite("C:/Modern/Files/Odd/.x","x",1)>0;\n'
        'n+=FileWrite("C:/Modern/Apps/Sub/App.TXT","x",1)>0;\n'
        'n+=FileWrite("C:/Modern/Apps/Dot/.x","x",1)>0;\n'
        'n+=FileWrite("C:/Modern/History/Clash/1/A.TXT","a",1)>0;\n'
        # FileRead and FileWrite, not Copy, which the port's compiler refuses here (#241)
        + ''.join(f's=FileRead("B:/Modern/Seed/{s}",&z);n+=FileWrite("C:/Modern/Apps/{d}",s,z)>0;\n' for s, d in (
            ('Hello.ELF', 'Alias/App.ELF'), ('Alias.TXT', 'Alias/App.TXT'),
            ('Tamp.ELF', 'Tamp/App.ELF'), ('Tamp.TXT', 'Tamp/App.TXT')))
        + 'n+=FileWrite("C:/Modern/Apps/Plain","plain",5)>0;\n'
        + ''.join(f's=FileRead("B:/Modern/Seed/{s}",&z);n+=FileWrite("C:/Modern/Files/{p}/{d}",s,z)>0;\n'
                  for p in RECORDED for s, d in (('Hello.ELF', 'App.ELF'), ('Main.rs', 'main.rs'),
                                                 (p + '.TXT', 'App.TXT'), (p + '.REC', 'Build.REC')))
        + '"seed=%d\\n",n;\n')
CHECK = [sys.executable, '-I', os.path.join(HERE, 'check_install.py')]
SEEDED = 13 + 4 * len(RECORDED)
# (phase, journal fault, test events that must pass, journal header after the boot)
PHASES = [('refused', None, ['ad8.refused'], None),
          ('recorded', None, ['ad8.recorded'], None),
          ('session', None, ['ad8.refused'], None),
          ('flat', None, ['ad8.refused'], None),
          ('control', None, ['ad8.recorded'], None),
          ('setup', None, ['ad8.project', 'ad8.checkpoint', 'ad8.manifest', 'ad8.install'], None),
          ('reboot', None, ['ad8.survive'], None),
          ('update', 'commit', [], 'committed'),
          ('committed', None, ['ad8.recover'], None),
          ('update', 'data', [], 'clear'),
          ('discarded', None, ['ad8.recover', 'ad8.remove'], None)]
# The images of a boot whose supervisor is the fixed session supervisor; without Run.TXT.
SESSIONS = {'session': 'Ad8Sup.ELF', 'flat': 'Ad8Flat.ELF', 'control': 'Ad8Ctl.ELF'}
# What the host must find at the end, under Modern/.
FILES = {'Apps/Plain': b'plain', **{f'History/{n}/1/main.rs': MAIN for n in RECORDED if n != 'Plain'},
         'Files/Note.TXT': b'top\n', 'Files/Hello/Main.rs': b'v2\n', 'Files/Hello/Extra.rs': b'x\n',
         'History/Hello/1/Main.rs': b'v1\n', 'History/Hello/2/Main.rs': b'v2\n', 'History/Hello/2/Extra.rs': b'x\n',
         'History/Hello/3/Main.rs': b'v2\n', 'History/Hello/3/Extra.rs': b'x\n'}


def build():
    for elf, src, *cfg in (('Ad8Sup.ELF', 'sup.rs'), ('Ad8Ctl.ELF', 'sup.rs', '--cfg', 'control'),
                           ('Ad8Flat.ELF', 'sup.rs', '--cfg', 'flat'),
                           ('Hello.ELF', 'hello.rs')):
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               *cfg, '-o', os.path.join(OUT, elf), SRC + src]
        subprocess.run(cmd, check=True, cwd=ROOT)
    with open(os.path.join(OUT, 'Hello.ELF'), 'rb') as f:
        return f.read()


def manifest(name, elf):
    return f'name={name}\nabi=1\nversion=1\nsize={len(elf)}\ncrc={zlib.crc32(elf):08x}\n'.encode()


def record(name, elf):
    """A build record klib::pkg::record accepts, of `elf` from the one source MAIN."""
    zero = '0' * 64
    return (f'build 1\napp {name} 1\ntarget x86_64-unknown-none\nabi 1\nflags test\nrustc {zero} 1\n'
            f'wild {zero} 1\ndep sysroot/core {zero} 1\nsrc main.rs {len(MAIN)} {zlib.crc32(MAIN):08x}\n'
            f'image {len(elf)} {zlib.crc32(elf):08x}\n').encode()


def digest(disk):
    with open(os.path.join(ROOT, disk), 'rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def flatten(path):
    """Takes the directory attribute from the entry Modern/Apps of the installed disk image `path`."""
    with open(path, 'r+b') as f:
        start = check_install.parts_ok(f, os.path.getsize(path) // check_install.BLK)[4][1]
        f.seek(start * check_install.BLK + 24)
        blk, = struct.unpack('<q', f.read(8))   # the root directory
        # CDirEntry: attr U16, name U8[38], clus I64, size I64, datetime
        for name in (b'Modern', b'Apps'):
            at = blk * check_install.BLK
            f.seek(at + 48)
            size, = struct.unpack('<q', f.read(8))
            f.seek(at)
            data = f.read(size)
            off = next(o for o in range(0, size, 64) if data[o + 2:o + 40].split(b'\0')[0] == name)
            blk, = struct.unpack_from('<q', data, off + 40)
        f.seek(at + off)
        f.write(bytes([data[off] & ~0x10]))   # RS_ATTR_DIR


def seed(base, hello):
    """The seed boot: what the service cannot write, onto drive C by HolyC code."""
    test = os.path.join(OUT, 'Test.HC')
    with open(test, 'w', newline='\n') as f:
        f.write(SEED)
    log = ad7.boot(base, timeout=180, test=test, image=image('seed', hello))
    if f'seed={SEEDED}\n' not in log.replace('\r', ''):
        sys.stdout.write(log[-3000:])
        raise SystemExit(f'seed: missing seed={SEEDED}')


def image(phase, hello):
    """The RAM disk image of one phase."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ('Ad8Sup.ELF', 'Hello.ELF'):
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    tamp = hello[:-1] + bytes([hello[-1] ^ 1])
    seed = {'Hello.ELF': hello, 'Tamp.ELF': tamp, 'Alias.TXT': manifest('Hello', hello),
            'Tamp.TXT': manifest('Tamp', hello), 'Main.rs': MAIN}
    for n in RECORDED:
        seed |= {n + '.TXT': manifest(n, hello), n + '.REC': record(n, hello)}
    os.makedirs(os.path.join(over, 'Modern', 'Seed'))
    for name, data in [('Junk.BIN', JUNK), ('Large.BIN', LARGE)] + [('Seed/' + n, d) for n, d in seed.items()]:
        with open(os.path.join(over, 'Modern', name), 'wb') as f:
            f.write(data)
    args = f'{phase} {len(hello)} {zlib.crc32(hello):08x} {len(JUNK)} {zlib.crc32(JUNK):08x}'
    if phase in SESSIONS:   # an image 2, AgentPanel, makes it the product session
        shutil.copyfile(os.path.join(OUT, SESSIONS[phase]), os.path.join(over, 'Modern', 'Session.ELF'))
        shutil.copyfile(os.path.join(OUT, 'Hello.ELF'), os.path.join(over, 'Modern', 'AgentPanel.ELF'))
    else:
        with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
            f.write(f'/Modern/Ad8Sup.ELF {args}\n/Modern/Hello.ELF\n/Modern/Junk.BIN\n/Modern/Large.BIN\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, phase, fault, hello, disk=DISK):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    if fault:
        os.environ['KERNEL_JOURNAL_FAULT'] = fault
    base, at, _ = test_durable.confine(base)   # TOS_STORAGE_IOMMU=1: confined NVMe (#760)
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={disk},format=raw,if=none,id=nv0 '
                                   f'-device nvme,serial=ad8inst0,drive=nv0{at}')
    try:
        return run_kernel.run(keys=None, timeout=240, image=image(phase, hello), boot_profile=b'modern',
                              ready=('modern', 1))
    finally:
        os.environ.pop('KERNEL_JOURNAL_FAULT', None)


def judge(log, tests, fault):
    """(failures, not_run) of one boot."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    wanted = ('nvme: 1 of 6 partitions mounted', 'journal: partition') + \
        (('iommu: domain=1 sid=0020 ',) if test_durable.CONFINED else ())
    fails = [f'missing: {need}' for need in wanted if not any(need in l for l in lines)]
    if test_durable.CONFINED and 'iommu: fault sid=' in log:
        fails.append('a confined storage boot faulted')
    events = [l.split('\t')[2:] for l in lines if l.startswith('@TOS-EVENT\t1\t')]
    verdicts = {}
    for e in events:
        if e[0] == 'test':
            verdicts.setdefault(e[1], e[2])
    fails += [f'test {t}: {verdicts.get(t, "missing")}' for t in tests if verdicts.get(t) != 'pass']
    if fault:
        if f'journal: fault {fault} stops the machine' not in log:
            fails.append(f'no {fault} cut')
        if 'update installed' in log or 'update refused' in log:
            fails.append('the install went on after its cut')
        return fails, None
    if 'modern: every process has ended' not in log:
        fails.append('missing: modern: every process has ended')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def host_check(efi, img):
    data = os.path.join(OUT, 'data')
    shutil.rmtree(data, ignore_errors=True)
    r = subprocess.run(CHECK + ['check', DISK, efi, img, data], capture_output=True, text=True)
    if r.returncode:
        return [f'check_install: {r.stdout[-1500:]}{r.stderr[-1500:]}']
    fails = []
    for name, want in FILES.items():
        path = os.path.join(data, 'Modern', name)
        got = open(path, 'rb').read() if os.path.exists(path) else None
        if got != want:
            fails.append(f'{name} on the disk: {got!r}, expected {want!r}')
    if os.path.exists(os.path.join(data, 'Modern', 'Apps', 'Hello')):
        fails.append('Modern/Apps/Hello is still on the disk')
    if os.path.exists(os.path.join(data, 'Modern', 'History', 'Plain')):
        fails.append('a refused install left a checkpoint, Modern/History/Plain')
    if not fails:
        print(f'ok   the host reads {len(FILES)} project and checkpoint files; Modern/Apps/Hello is gone')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    efi, img = ad7.install(base)
    hello = build()
    seed(base, hello)
    shutil.copyfile(os.path.join(ROOT, DISK), os.path.join(ROOT, FLAT))
    flatten(os.path.join(ROOT, FLAT))
    fails = []
    phases = [(*p, FLAT if p[0] == 'flat' else DISK) for p in PHASES]
    phases.insert(1, (*PHASES[0], FLAT))
    for phase, fault, tests, header, disk in phases:
        before = digest(disk) if tests == ['ad8.refused'] else None
        log = boot(base, phase, fault, hello, disk)
        f, not_run = judge(log, tests, fault)
        if not_run:
            print('not run:', not_run)
            return 2
        for l in log.splitlines():
            if l.startswith(('journal: ', 'app install', 'checkpoint ', 'proc 1: ')) \
                    or l.startswith('@TOS-EVENT\t1\ttest\t'):
                print(f'  [{phase}]', l.replace('\t', ' '))
        if before:
            same = digest(disk) == before
            print(f'  [{phase}] {disk} is {"unchanged" if same else "changed"}')
            if not same:
                f.append('a refused install changed the disk')
        if header:
            h = test_durable.journal_header(DISK)
            got = 'committed' if h[:8] == b'TOSJRNL1' else 'clear' if h == bytes(512) else h[:16].hex()
            print(f'  [{phase}] journal header after the {fault} cut: {got}')
            if got != header:
                f.append(f'journal header after the {fault} cut: {got}, expected {header}')
        if not fault and 'replayed 0 blocks' in log and phase == 'committed':
            f.append('the boot after the commit cut replayed nothing')
        # Version 2's manifest grants 64 MiB, 16,384 frames (X2).
        if phase in ('committed', 'discarded') and \
                not re.search(r'start: an installed app, \d+ frames of 16384\b', log):
            f.append('the installed version 2 did not run with its 64 MiB grant')
        fails += [f'{phase}: {x}' for x in f]
        print(f'{"FAIL" if f else "ok  "} phase {phase}' + (' (Apps a file)' if disk == FLAT else '') + (f' ({fault} cut)' if fault else ''))
        if f:
            break
    if not fails:
        fails += host_check(efi, img)
    for f in fails:
        print('FAIL', f)
    print('test_ad8_install:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
