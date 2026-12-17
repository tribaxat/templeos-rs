"""The AD10 file commands, issue #46 (docs/AD10-Files-Contract.md), in modern-profile boots of
the debug kernel under QEMU on an NVMe disk image, typed into the AD9 shell.

Usage: py -I tools/scripts/test_ad10_files.py

1. Makes target/ad10files/disk.img (512 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does.
2. Builds the session tools/fixtures/ad10/sup.rs, the shell tools/apps/shell.rs, the file
   commands tools/apps/files.rs and the AD9 command image tools/fixtures/ad9/tool.rs with rustc
   for x86_64-unknown-none (D15). Modern/Run.TXT lists them in that order, the session with the
   sizes and CRC-32 of the last two, which it installs: pwd, ls, find, cp, mv, rm and mkdir, and
   the tool as args and cat. A second entry for the session supplies the confined probe.
3. Boots the modern profile under TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"). The
   session makes the tree (400 files in eight projects for the large traversals), checks the
   refusals of calls 32 and 33, types its script into the shell and logs `[NN] line|out|err`.
   The test compares that log with EXPECT line by line, needs the session's checks, `shell
   exit 0`, the kernel's counts equal at the start and the end with no file, handle, channel or
   queued byte left, and no halt or fault dump. It also grows a directory with call 40.
4. Checks first write, failed replacement and retry on live RAM. Shortens the journal, then constrains the disposable
   bitmap on a separate boot to check both refusals and continued writes.
5. Exercises malformed directory and bitmap metadata and a failed staged root move
   followed by a clean remount on separate synthetic journaled images.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import uuid
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import mkimage  # noqa: E402
import mkrelease  # noqa: E402
import mksdk  # noqa: E402
import mknvme_fixture as nvme  # noqa: E402
import redsea_mkiso  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad10files')
DISK = 'target/ad10files/disk.img'
IMAGES = [('Ad10Sup.ELF', 'tools/fixtures/ad10/sup.rs'), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Files.ELF', 'tools/apps/files.rs'), ('Tool.ELF', 'tools/fixtures/ad9/tool.rs')]
ROOTS = ['/', '/empty', '/h', '/sub'] + [f'/t{i}' for i in range(8)] + ['/w']
A37, A38 = 'a' * 37, 'a' * 38


def o(*lines):
    return [('out', x) for x in lines]


def e(*lines):
    return [('err', x) for x in lines]


# What the shell writes for each line of the session's script, in order: (stream, text); a
# counted line gives ('count', n).
EXPECT = [
    ('pwd', o('/')),
    ('cd w', []),
    ('pwd', o('/w')),
    ('ls', o('a.txt', 'b.bin', 'with space.txt')),
    ('ls ../empty', []),
    ('ls missing a.txt', e('ls: missing: not-found') + o('a.txt')),
    ('args $?', o('[1]')),
    ('ls -ld "with space.txt" ../empty', o('- 2 - with space.txt', 'd 0 - ../empty')),
    ('ls ../sub a.txt ../empty', o('a.txt', '', '../sub:', 'c.txt', 'd.txt', '', '../empty:')),
    ('ls -l b.bin', o('- 3 - b.bin')),
    ('find ../sub', o('../sub', '../sub/c.txt', '../sub/d.txt')),
    ("find /w -name '*?t'", o('/w/a.txt', '/w/with space.txt')),
    ('find ../empty', o('../empty')),
    ('find missing .', e('find: missing: not-found') + o('.', './a.txt', './b.bin', './with space.txt')),
    ("find /t3 -type f -name 'f1?'", [('count', '10')]),
    ("find / -type f -name 'f*'", [('count', '400')]),
    ('find / -maxdepth 1 -type d', o(*ROOTS)),
    ("find . -name 'a\\.tx?' -type f", o('./a.txt')),
    ('cp a.txt new.txt', []),
    ('cat <new.txt', o('alpha')),
    ('cp b.bin ../sub', []),
    ('ls ../sub', o('b.bin', 'c.txt', 'd.txt')),
    ('cp a.txt ./a.txt', e('cp: a.txt: same-file')),
    ('cp ../sub dst', e('cp: ../sub: is-a-directory')),
    ('cp -r ../sub /copy', []),
    ('ls /copy', o('b.bin', 'c.txt', 'd.txt')),
    ('cp -r ../sub ..', e('cp: ../sub: same-file')),
    ('cp -r ../sub .', []),
    ('cd sub', []),
    ('pwd', o('/w/sub')),
    ('cat <c.txt', o('c')),
    ('cd ..', []),
    ('mkdir -p sub/src/lib', []),
    ('mv sub/c.txt sub/src/lib/main', []),
    ('find sub/src', o('sub/src', 'sub/src/lib', 'sub/src/lib/main')),
    ('cp -r sub/src sub/copy', []),
    ('cat <sub/copy/lib/main', o('c')),
    ('mkdir -p sub/sub/sub', []),
    ('cp a.txt sub/sub/key', []),
    ('cp sub/d.txt sub/sub/sub/key', []),
    ('cp -r sub/sub .', e('cp: sub/sub: into-self')),
    ('args $?', o('[1]')),
    ('cat <sub/sub/key', o('alpha')),
    ('cat <sub/sub/sub/key', o('d')),
    ('ls sub/key', e('ls: sub/key: not-found')),
    ('cp -r sub sub/src', e('cp: sub: into-self')),
    ('rm -r sub', []),
    ('cp a.txt ../sub/c.txt', []),
    ('cp -n b.bin ../sub/c.txt', []),
    ('cat <../sub/c.txt', o('alpha')),
    ('cp a.txt b.bin new.txt', e('cp: new.txt: not-a-directory')),
    ('mv "with space.txt" "two words.txt"', []),
    ('ls', o('a.txt', 'b.bin', 'new.txt', 'two words.txt')),
    ('cp "two words.txt" "copy two.txt"', []),
    ('cat <"copy two.txt"', o('x')),
    ('rm "copy two.txt" "no such.txt"', e('rm: no such.txt: not-found')),
    ('mv new.txt ../empty', []),
    ('ls ../empty', o('new.txt')),
    ('mv ../copy ../renamed', []),
    ('ls ../renamed', o('b.bin', 'c.txt', 'd.txt')),
    ('mv ../renamed ../renamed', e('mv: ../renamed: into-self')),
    ('mv ../sub ../empty', e('mv: ../sub: permission-denied')),
    ('mv "two words.txt" ../sub/b.bin', []),
    ('cat <../sub/b.bin', o('x')),
    ('rm ../empty', e('rm: ../empty: is-a-directory')),
    ('rm -r ../empty ../renamed', []),
    ('ls ../empty', e('ls: ../empty: not-found')),
    ('rm missing', e('rm: missing: not-found')),
    ('rm -f missing new.txt b.bin', []),
    ('ls', o('a.txt')),
    ('rm -r / .. /w ./', e('rm: /: refused', 'rm: ..: refused', 'rm: /w: refused', 'rm: ./: refused')),
    ('mkdir ../sub', e('mkdir: ../sub: exists')),
    ('mkdir -p ../sub ../made', []),
    ('ls -d ../made', o('../made')),
    ('mkdir inner', []),
    ('mkdir ../nope/inner', e('mkdir: ../nope/inner: not-found')),
    (f'mkdir "../bad*name" "../two words" ../{A38}',
     e('mkdir: ../bad*name: invalid-name', 'mkdir: ../two words: invalid-name', f'mkdir: ../{A38}: invalid-name')),
    (f'mkdir ../{A37}', []),
    ('ls -x', e('ls: usage: ls [-a] [-l] [-d] [PATH...]')),
    ('args $?', o('[2]')),
    ('cp a.txt /p/q/r', e('cp: /p/q/r: not-found')),
    ('ls /w/a/b', e('ls: /w/a/b: not-found')),
    ('rm -r /x/y/z', e('rm: /x/y/z: not-found')),
    ('rm -r /h', e('rm: /h: permission-denied')),
    ('args $?', o('[1]')),
    ('rm -r /t1', []),
    ('args $?', o('[130]')),
    ('find /t1 -type f', [('count', '50')]),
    ('cp -r /t0 /c0', []),
    ('args $?', o('[130]')),
    ('rm -r /t2', []),
    ('args $?', o('[130]')),
    ('rm -r /t2', []),
    ('args $?', o('[0]')),
    ('ls /t2', e('ls: /t2: not-found')),
    ('pwd extra', e('pwd: usage: pwd')),
    ('args $?', o('[2]')),
]


def build():
    """The four images; returns the bytes of the file commands and of the tool."""
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src]
        subprocess.run(cmd, check=True, cwd=ROOT)
    return [open(os.path.join(OUT, e), 'rb').read() for e in ('Files.ELF', 'Tool.ELF')]


def boot(base, files, tool, mode=None, disk=DISK):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    if mode is None:
        # live() reuses this EFI binary. The fault only applies to RAM C.
        os.environ['KERNEL_JOURNAL_FAULT'] = 'files-ram'
    if mode in ('abort', 'change-abort'):
        os.environ['KERNEL_JOURNAL_FAULT'] = 'files-root'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={disk},format=raw,if=none,id=nv0 -device nvme,serial=ad10f0,drive=nv0'
    return run_kernel.run(keys=None, timeout=480, image=image(files, tool, mode), boot_profile=b'modern',
                          ready=('modern', 1))


def image(files, tool, mode):
    """The boot image: the tree, the patches and /Modern with the images and Run.TXT, whose first
    line gives the session the sizes and CRC-32 of the file commands and the tool."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    sup = Path(OUT, IMAGES[0][0]).read_bytes()
    args = mode or ' '.join(f'{len(data)} {zlib.crc32(data):08x}' for data in (files, tool, sup))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/{IMAGES[0][0]} {args}\n' + ''.join(f'/Modern/{e}\n' for e, _ in IMAGES[1:]))
        f.write(f'/Modern/{IMAGES[0][0]}\n')  # image 4 for the confined probe
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def live(base, files, tool):
    """Boot the same supervisor through Try Eve on disposable AD27 media."""
    esp = Path(ad7.latest_run(), 'esp')
    ram = image(files, tool, 'live')
    tree = {
        b'EFI        ': {
            b'BOOT       ': {b'BOOTX64 EFI': (esp / 'EFI/TOS/SELECT.EFI').read_bytes()},
            b'TOS        ': {b'KERNEL  EFI': (esp / 'EFI/BOOT/BOOTX64.EFI').read_bytes(),
                             b'PROFILE TXT': b'modern\n'},
        },
        b'TEMPLEOSIMG': Path(ram).read_bytes(),
    }
    with Path(OUT, 'live.img').open('wb') as f:
        mkrelease.write_disk(f, tree)
    os.environ['TOS_QEMU_ARGS'] = (base + ' -drive file=target/ad10files/live.img,format=raw,if=none,id=src,snapshot=on'
                                   ' -device ide-hd,drive=src,bootindex=0')
    return run_kernel.run(timeout=150, esp=False, image=ram, ready=('select', 0),
                          keys='\x05select: waiting for A, E or I\ne')


def budget(base, files, tool):
    """Temporarily shorten the installed journal to 79 home blocks."""
    path = Path(ROOT, DISK)
    blocks = path.stat().st_size // 512
    with path.open('r+b') as f:
        _, start, _ = check_install.parts_ok(f, blocks)[-1]
        entries = bytearray(check_install.read_blocks(f, 2, 32))
        struct.pack_into('<Q', entries, 5 * 128 + 40, start + 81)
        guid = check_install.read_blocks(f, 1, 1)[56:72]
        tables = mksdk.gpt_tables(blocks, guid, entries)
        saved = {at: check_install.read_blocks(f, at, len(data) // 512) for at, data in tables.items()}
        for at, data in tables.items():
            f.seek(at * 512)
            f.write(data)
    try:
        return boot(base, files, tool, 'budget')
    finally:
        with path.open('r+b') as f:
            for at, data in saved.items():
                f.seek(at * 512)
                f.write(data)


def synthetic_disk(name, volume):
    """One RedSea partition and a fresh 128-block journal on a test image."""
    start = mksdk.START
    journal = start + len(volume) // 512
    parts = [(start, journal - 1), (journal, journal + 127)]
    entries = bytearray(mksdk.gpt(nvme.BLOCKS, parts)[2])
    entries[128:144] = uuid.UUID(check_install.JOURNAL_TYPE).bytes_le
    disk = f'target/ad10files/{name}.img'
    with open(nvme.image_path(Path(ROOT, disk)), 'wb') as f:
        for block, data in mksdk.gpt_tables(nvme.BLOCKS, mksdk.DISK_GUID, entries).items():
            f.seek(block * 512)
            f.write(data)
        f.seek(start * 512)
        f.write(volume)
    return disk


def integrity_cases(base, files, tool, fails):
    def check(disk, mode, *markers):
        log = boot(base, files, tool, mode, disk)
        Path(OUT, mode + '.log').write_text(log, newline='\n')
        for marker in ('journal: partition 1', f'proc 1: ad10 {mode} ok', 'modern: every process has ended', *markers):
            if marker not in log:
                fails.append(f'{mode}: missing {marker}')

    tree = [('Modern', [('Files', [('Claim', [('Saved', b'saved'), ('Next', b'neighbor')]),
                                  ('Tail', [('Keep', b'safe')]), ('Good', [])])])]
    raw, root = redsea_mkiso.build_volume(tree, mksdk.START, 8192)
    volume = bytearray(raw)

    def slot(clus, i):
        return (clus - mksdk.START) * 512 + i * 64

    def child(clus, i):
        return struct.unpack_from('<q', volume, slot(clus, i) + 40)[0]

    folder = child(child(root, 2), 2)
    neighbor = child(child(folder, 2), 3)
    bitmap, = struct.unpack_from('<q', volume, 32)
    bit = neighbor - mksdk.START - bitmap
    volume[512 + bit // 8] &= ~(1 << (bit % 8))
    # Tail slot 3 is the terminator. A new leaf must not expose slot 4.
    volume[slot(child(folder, 3), 4) + 2] = ord('x')
    check(synthetic_disk('malformed', volume), 'malformed', 'ad10 single append refused',
          'ad10 bad extent refused', 'ad10 stale initialization refused')

    # Five leaves put the terminator in the last slot. Keep occupies the
    # adjacent block, forcing a change of root when Modern is first created.
    tree = [('Keep', b'committed')] + [(f'Item{i}', b'') for i in range(4)]
    volume, _ = redsea_mkiso.build_volume(tree, mksdk.START, 8192)
    for prefix in ('', 'change-'):
        disk = synthetic_disk(prefix + 'root', volume)
        check(disk, prefix + 'abort', 'journal: fault files-root after staged root relocation',
              'drive read-only for this boot', 'journal: committed root readable after abort')
        with Path(ROOT, disk).open('rb') as f:
            f.seek(mksdk.START * 512)
            if f.read(len(volume)) != volume or f.read(512) != bytes(512):
                fails.append(f'{prefix}abort changed the volume or journal header')
        check(disk, prefix + 'remount')


def constrain():
    """Leave a pair and two singles inside a previously unused tail byte."""
    path = os.path.join(ROOT, DISK)
    with open(path, 'r+b') as f:
        (_, start, end), (_, journal, _) = check_install.parts_ok(f, os.path.getsize(path) // 512)[-2:]
        header = check_install.read_blocks(f, start, 1)
        offset, blocks, _, bitmap = struct.unpack_from('<qqqq', header, 8)
        if (offset, blocks) != (start, end - start + 1) or not 0 < bitmap < blocks:
            raise ValueError('unexpected RedSea geometry')
        at = (blocks - bitmap) // 8 - 2
        bits = check_install.read_blocks(f, start + 1, bitmap)
        if bits[at] or check_install.journal_header(f, journal) != bytes(512):
            raise ValueError('expected unused tail and clear journal')
        mask = bytearray([255]) * len(bits)
        mask[at] = 0b10101001
        f.seek((start + 1) * 512)
        f.write(mask)


def transcript(log):
    """The session's log as {step: [(kind, text)]} and the lines it sent."""
    steps, sent = {}, {}
    for line in log.splitlines():
        m = re.match(r'proc 1: \[(\d+)\] (line|out|err|count) ?(.*)$', line)
        if not m:
            continue
        n, kind, text = int(m.group(1)), m.group(2), m.group(3)
        if kind == 'line':
            sent[n] = text
        else:
            steps.setdefault(n, []).append((kind, text))
    return steps, sent


def judge(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 6 partitions mounted', 'proc 1: ad10 setup ok',
                                             'proc 1: ad10 calls ok', 'proc 1: ad10 partial ok c0', 'proc 1: ad10 partial ok t2',
                                             'proc 1: shell exit 0', 'modern: every process has ended')
             if not any(need in x for x in lines)]
    steps, sent = transcript(log)
    for i, (line, want) in enumerate(EXPECT, 1):
        if sent.get(i) != line:
            fails.append(f'line {i}: sent {sent.get(i)!r}, expected {line!r}')
        # Standard error and output are separate streams: compare each in order.
        got = steps.get(i, [])
        for kind in ('out', 'err', 'count'):
            g, w = [t for k, t in got if k == kind], [t for k, t in want if k == kind]
            if g != w:
                fails.append(f'line {i} {line!r} {kind}: got {g}, expected {w}')
    extra = {k: v for k, v in steps.items() if k == 0 or k > len(EXPECT)}
    if extra:
        fails.append(f'output outside the script: {extra}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    if any(x == 'halted' or x.startswith('fault 0x') for x in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    files, tool = build()
    log = boot(base, files, tool)
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    steps, sent = transcript(log)
    for i in sorted(sent):
        print(f'  $ {sent[i]}')
        for kind, text in steps.get(i, []):
            print(f'    {kind}: {text}')
    if 'proc 1: ad10 growth ok' not in log:
        fails.append('directory growth control failed')
    if not fails:
        for mode, run, marker in [('live', live, 'modern: live RAM drive C'), ('budget', budget, 'journal: partition 5')]:
            result = run(base, files, tool)
            Path(OUT, mode + '.log').write_text(result, newline='\n')
            if marker not in result or f'proc 1: ad10 {mode} ok' not in result:
                fails.append(f'{mode} control failed')
            if mode == 'budget' and 'proc 1: ad10 conditional ok' not in result:
                fails.append('conditional write, create, delete or confinement failed')
        constrain()
        tight = boot(base, files, tool, 'tight')
        with open(os.path.join(OUT, 'tight.log'), 'w', newline='\n') as f:
            f.write(tight)
        if 'proc 1: ad10 tight ok' not in tight or 'modern: every process has ended' not in tight:
            fails.append('capacity refusal or subsequent write failed')
        integrity_cases(base, files, tool, fails)
    for f in fails:
        print('FAIL', f)
    print('test_ad10_files:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
