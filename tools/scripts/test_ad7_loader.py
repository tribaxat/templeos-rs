"""AD7 application loader, issue #40: scenario S11 and the map_anon part of S13 of
docs/AD6-Process-Contract.md, in one modern-profile boot of the debug kernel under QEMU, and the
memory grants of X2 (#321): S13 again at a 64 MiB grant, a process granted 1,040 MiB that holds
1 GiB and is cancelled, and grants refused by the call or by the pool.

Usage: py -I tools/scripts/test_ad7_loader.py

1. Builds the debug kernel (dev-guest-events) and the fixtures with rustc for
   x86_64-unknown-none as static PIE ELF images (D15): the supervisor tools/fixtures/ad7/loader.rs,
   the AD6 peer and the application tools/fixtures/ad7/app.rs. Each carries the ABI note (I62).
2. Writes malformed copies of the application (malformed()): cut inside the ELF header and one
   byte short of its last segment's file data, a bad class or machine,
   a writable and executable segment, ABI version 2, no ABI note, a segment beyond the image
   bound, which would reach outside the process's image range, and, last, a valid image whose
   16 MiB of memory with the stack passes the per-process frame bound (refused with E_LIMIT).
3. Lays Modern/Run.TXT (supervisor, peer, application with the arguments ARGS, the malformed
   copies) over the original tree and patches/, writes Profile.TXT "modern" and boots with
   TOS_QEMU_ARGS, default "-accel whpx -cpu host"; a WHPX value without -cpu gets -cpu host
   (test_ad6_memory.qemu_args, #332).
4. The oracle is the serial log: the AD2 test events S11, S13 and peer pass; each malformed image
   is refused with its klib::elf reason and no process starts from it; the kernel's counts before
   and after the refusals are equal, and so are those at the start and the end; the
   application wrote each argument and exited 42; the map_anon refusals came at the 16 MiB
   bound and at the 64 MiB grant; the test events S13grant and grant pass, the kernel's counts
   around the refused grants and around the 1 GiB process are equal, and while that process
   held its 1 GiB the pool had at least 262,144 frames fewer free; every process ended; no
   "halted" line.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, rustc with the x86_64-unknown-none target.
"""
import os
import re
import shutil
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from tos_ref import ROOT  # noqa: E402

FIX = os.path.join(ROOT, 'tools', 'fixtures')
OUT = os.path.join(ROOT, 'target', 'ad7')
IMAGES = [('Loader.ELF', 'ad7/loader.rs'), ('Peer.ELF', 'ad6/peer.rs'), ('App.ELF', 'ad7/app.rs')]
ARGS = ['alpha', 'beta-2', 'x']
TESTS = ['S11', 'S13', 'S13grant', 'grant', 'peer']
PROC_FRAMES = 4096
GRANT_FRAMES = 16384  # the 64 MiB grant of S13grant
GIB_FRAMES = 262144


def phdrs(d):
    """[(header offset, type, flags, file offset, file size)] of an ELF64 image."""
    phoff, = struct.unpack_from('<Q', d, 32)
    phnum, = struct.unpack_from('<H', d, 56)
    out = []
    for i in range(phnum):
        o = phoff + 56 * i
        ty, fl, off = struct.unpack_from('<IIQ', d, o)
        out.append((o, ty, fl, off, struct.unpack_from('<Q', d, o + 32)[0]))
    return out


def note_version_at(d):
    """File offset of the ABI note's version."""
    for _, ty, _, off, size in phdrs(d):
        o = off
        while ty == 4 and o + 12 <= off + size:
            namesz, descsz, nty = struct.unpack_from('<III', d, o)
            name_end = o + 12 + (namesz + 3) // 4 * 4
            if nty == 1 and d[o + 12:o + 12 + namesz] == b'TempleOS\0':
                return name_end
            o = name_end + (descsz + 3) // 4 * 4
    raise SystemExit('the application has no ABI note')


def malformed(good):
    """[(name, bytes, the reason the kernel must log)]."""
    def edit(fn):
        d = bytearray(good)
        fn(d)
        return bytes(d)

    def flags(d, want, new):
        o = next(o for o, ty, fl, _, _ in phdrs(d) if ty == 1 and fl == want)
        struct.pack_into('<I', d, o + 4, new)

    def ptype(d, old, new):
        o = next(o for o, ty, _, _, _ in phdrs(d) if ty == old)
        struct.pack_into('<I', d, o, new)

    def far(d):
        o = [o for o, ty, _, _, _ in phdrs(d) if ty == 1][-1]
        struct.pack_into('<Q', d, o + 16, 1 << 47)

    def big(d):
        o = [o for o, ty, _, _, _ in phdrs(d) if ty == 1][-1]
        vaddr, = struct.unpack_from('<Q', d, o + 16)
        struct.pack_into('<Q', d, o + 40, (16 << 20) - vaddr)

    return [
        ('Short.ELF', good[:63], 'not an ELF file'),
        ('Cut.ELF', good[:max(off + size for _, ty, _, off, size in phdrs(good) if ty == 1) - 1],
         'segment outside the file'),
        ('Class.ELF', edit(lambda d: d.__setitem__(4, 1)), 'not ELF64 little-endian version 1'),
        ('Machine.ELF', edit(lambda d: struct.pack_into('<H', d, 18, 3)), 'not an x86-64 ET_DYN image'),
        ('WX.ELF', edit(lambda d: flags(d, 5, 7)), 'writable and executable segment'),
        ('Abi2.ELF', edit(lambda d: struct.pack_into('<I', d, note_version_at(d), 2)),
         'unsupported ABI version'),
        ('NoNote.ELF', edit(lambda d: ptype(d, 4, 0)), 'no ABI note'),
        ('Far.ELF', edit(far), 'bad or too large PT_LOAD'),
        # Last: passes every check, but its 16 MiB with the stack pass the frame bound.
        ('Big.ELF', edit(big), 'mapping failed with -5'),
    ]


def build():
    os.makedirs(OUT, exist_ok=True)
    bad_count = '9'  # the length of malformed()'s list, which needs the built application
    for elf, src in IMAGES:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-o', os.path.join(OUT, elf), os.path.join(FIX, src)]
        subprocess.run(cmd, check=True, env={**os.environ, 'AD7_BAD': bad_count})
    with open(os.path.join(OUT, 'App.ELF'), 'rb') as f:
        bad = malformed(f.read())
    assert len(bad) == int(bad_count)
    for name, data, _ in bad:
        with open(os.path.join(OUT, name), 'wb') as f:
            f.write(data)
    return bad


def image(bad):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    names = [elf for elf, _ in IMAGES] + [name for name, _, _ in bad]
    for name in names:
        shutil.copyfile(os.path.join(OUT, name), os.path.join(over, 'Modern', name))
    lines = [f'/Modern/{name}' for name in names]
    lines[2] += ' ' + ' '.join(ARGS)
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(l + '\n' for l in lines))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, bad):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    events = {}
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            _, _, _, name, verdict = l.split('\t')
            events[name] = verdict
    fails = [f'test {t}: {events.get(t, "missing")}' for t in TESTS if events.get(t) != 'pass']
    for i, (name, _, reason) in enumerate(bad, start=3):
        if f'proc load refused: image {i}: {reason}' not in lines:
            fails.append(f'{name} (image {i}): no refusal "{reason}"')
        if any(re.match(rf'proc \d+ start: image {i},', l) for l in lines):
            fails.append(f'{name} (image {i}) started a process')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', l) for l in lines) if m}
    for a, b in [('start', 'end'), ('before', 'refused'), ('grant', 'nogrant'), ('grant', 'freed')]:
        if a not in counts or counts[a] != counts.get(b):
            fails.append(f'counts {a} and {b} differ: {counts}')
    if not counts.get('end', '').endswith('handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    app = [m.group(1) for m in (re.match(r'proc \d+: arg (.*)', l) for l in lines) if m]
    if app != ARGS:
        fails.append(f'application arguments {app}, expected {ARGS}')
    if not any(re.fullmatch(r'proc \d+ exit 42', l) for l in lines):
        fails.append('the application did not exit 42')
    held = [int(m.group(1)) for m in re.finditer(r'map_anon 0x1000 refused: (\d+) frames held', log)]
    # A refused page may have needed one or two new page-table pages.
    for bound in (PROC_FRAMES, GRANT_FRAMES):
        if not any(bound - 2 <= h <= bound for h in held):
            fails.append(f'map_anon refusals of a page at {held} frames, none at the bound {bound}')
    if not all(any(b - 2 <= h <= b for b in (PROC_FRAMES, GRANT_FRAMES)) for h in held):
        fails.append(f'map_anon refusals of a page at {held} frames, not at a bound')
    free = {k: int(m.group(1)) for k, v in counts.items() if (m := re.match(r'free frames (\d+)', v))}
    if not ('grant' in free and 'held' in free and free['held'] <= free['grant'] - GIB_FRAMES):
        fails.append(f'free frames while 1 GiB was held: {free}')
    if not any(l.startswith('proc grant refused: 1048576 MiB') for l in lines):
        fails.append('missing: proc grant refused: 1048576 MiB')
    if 'modern: every process has ended' not in lines:
        fails.append('missing: modern: every process has ended')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails, None


def main():
    ad6.qemu_args()
    ad6.build_kernel()
    bad = build()
    log = run_kernel.run(180, keys=None, image=image(bad), boot_profile=b'modern', ready=('modern', 1))
    fails, not_run = judge(log, bad)
    if not_run:
        print('not run:', not_run)
        return 2
    for l in log.splitlines():
        if l.startswith(('modern counts', 'proc load refused', 'modern CPU:')) or ' refused: ' in l \
                or l.startswith('@TOS-EVENT\t1\ttest\t'):
            print(' ', l.replace('\t', ' '))
    for f in fails:
        print('FAIL', f)
    print('test_ad7_loader:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
