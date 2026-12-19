"""AD6 protected processes, issue #38: scenarios S2 to S6 and the spawn part of S13 of
docs/AD6-Process-Contract.md, in one modern-profile boot of the debug kernel under QEMU.

Usage: py -I tools/scripts/test_ad6_memory.py

1. Builds the debug kernel (dev-guest-events), reads its .text and .data addresses from the PE
   image, and builds the fixtures of tools/fixtures/ad6 with rustc for x86_64-unknown-none as
   static PIE ELF images (D15): the supervisor gets the kernel code, kernel data and frame-buffer
   addresses it makes the culprit probe (AD6_KCODE, AD6_KDATA, AD6_FB).
2. Lays Modern/Run.TXT (supervisor, peer, culprit) and the images over the original tree and
   patches/, writes Profile.TXT "modern" and boots with TOS_QEMU_ARGS, default
   "-accel whpx -cpu host"; a WHPX value without -cpu gets -cpu host (qemu_args, #332).
3. The oracle is the serial log: the supervisor's AD2 test events S2, S3, S4, S5, S6, S13 and peer
   all pass; the kernel's counts at the start and the end match (free frames, no handle, channel or
   queued byte left); every process ended; no "halted" line. The kernel's logged image range must
   hold the probed code and data addresses and its logged frame buffer must be the probed one;
   when the frame buffer differs, the fixtures are rebuilt with the logged one and the boot runs
   once more (the address is kept in target/ad6/fb.txt).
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
from tos_ref import ROOT  # noqa: E402

FIX = os.path.join(ROOT, 'tools', 'fixtures', 'ad6')
OUT = os.path.join(ROOT, 'target', 'ad6')
KERNEL = os.path.join(ROOT, 'target', 'x86_64-unknown-uefi', 'debug', 'kernel.efi')
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
IMAGES = [('Sup.ELF', 'sup.rs'), ('Peer.ELF', 'peer.rs'), ('Culprit.ELF', 'culprit.rs')]


def look_args():
    """The rustc arguments an application that includes desktop/src/look.rs needs (docs/AD12-Look.md):
    the guest build of fontdue and tiny-skia (D18), which cargo makes as desktop's dependencies."""
    import json
    import run_kernel
    cmd = [run_kernel.cargo(), 'build', '-p', 'desktop', '--release', '--target', 'x86_64-unknown-none',
           '--message-format=json']
    out = subprocess.run(cmd, check=True, cwd=ROOT, stdout=subprocess.PIPE, text=True).stdout
    args, dirs = [], set()
    for line in out.splitlines():
        m = json.loads(line) if line.startswith('{') else {}
        rlib = next((f for f in m.get('filenames', []) if f.endswith('.rlib')), None)
        if m.get('reason') != 'compiler-artifact' or not rlib:
            continue
        dirs.add(os.path.dirname(rlib))   # every crate's own directory, for their dependencies
        name = m['target']['name']
        if name in ('fontdue', 'tiny_skia'):
            args += ['--extern', f'{name}={rlib}']
    if len(args) != 4:
        raise SystemExit('look_args: cargo built no fontdue or tiny_skia')
    return args + [a for d in sorted(dirs) for a in ('-L', 'dependency=' + d)]
TESTS = ['S2', 'S3', 'S4', 'S5', 'S6', 'S13', 'peer']


def sections(path):
    """Image base and {name: virtual address} of a PE32+ file."""
    with open(path, 'rb') as f:
        d = f.read()
    nt = struct.unpack_from('<I', d, 0x3C)[0]
    count, opt = struct.unpack_from('<HxxxxxxxxxxxxH', d, nt + 6)
    base = struct.unpack_from('<Q', d, nt + 24 + 24)[0]
    out = {}
    for i in range(count):
        s = nt + 24 + opt + 40 * i
        out[d[s:s + 8].rstrip(b'\0').decode('latin-1')] = struct.unpack_from('<I', d, s + 12)[0]
    return base, out


def build_kernel():
    cmd = [run_kernel.cargo(), 'build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi',
           '--features', 'dev-guest-events']
    # The same KERNEL_ADAM=dev default as run_kernel (#775), so the boot uses this very build.
    subprocess.run(cmd, cwd=ROOT, check=True, env={'KERNEL_ADAM': 'dev', **os.environ})
    base, secs = sections(KERNEL)
    return base + secs['.text'], base + secs['.data']


def build_fixtures(env, images=IMAGES):
    os.makedirs(OUT, exist_ok=True)
    for elf, src in images:
        cmd = [RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-o', os.path.join(OUT, elf), os.path.join(FIX, src)]
        subprocess.run(cmd, check=True, env={**os.environ, **env})


def image(images=IMAGES):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in images:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/{elf}\n' for elf, _ in images))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, code, data, fb):
    """(failures, not_run, logged frame buffer)."""
    lines = log.splitlines()
    cpu = next((l for l in lines if l.startswith('modern CPU:')), '')
    if 'refused: CPU lacks' in log:
        return [], cpu or 'CPU check refused', None
    events = {}
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            _, _, _, name, verdict = l.split('\t')
            events[name] = verdict
    bad = [f'test {t}: {events.get(t, "missing")}' for t in TESTS if events.get(t) != 'pass']
    # The heap holds the image list and grown tables between the start and the end.
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (start|end): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ: {counts}')
    elif not counts['end'].endswith('handles 0 channels 0 queued 0'):
        bad.append(f'counts at the start: {counts["start"]}')
    for want in ['modern: every process has ended']:
        if want not in lines:
            bad.append('missing: ' + want)
    # A CPU may raise the TF-set `syscall`'s trap at the entry (dropped there) or only after
    # `sysret` (a Ryzen under WHPX does); S6 checks the #DB record either way.
    if not re.search(r'modern: syscall entry traps dropped \d+', log):
        bad.append('missing: the count of dropped syscall entry traps')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    m = re.search(r'kernel image (0x[0-9a-f]+)\.\.(0x[0-9a-f]+)', log)
    if not m or not all(int(m.group(1), 16) <= a < int(m.group(2), 16) for a in (code, data)):
        bad.append('the probed kernel addresses are not in the logged image')
    m = re.search(r'frame buffer: .* at (0x[0-9a-f]+)', log)
    logged = int(m.group(1), 16) if m else None
    if logged != fb:
        bad.append(f'probed frame buffer {fb:#x}, logged {logged}')
    return bad, None, logged


def qemu_args():
    """TOS_QEMU_ARGS, default "-accel whpx -cpu host". A WHPX run with no -cpu gets -cpu host: QEMU's
    default model lacks SMEP and SMAP, which the modern profile refuses (#332)."""
    base = os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx -cpu host')
    if 'whpx' in base and '-cpu' not in base:
        os.environ['TOS_QEMU_ARGS'] = base + ' -cpu host'


def main():
    qemu_args()
    code, data = build_kernel()
    fb_file = os.path.join(OUT, 'fb.txt')
    fb = int(open(fb_file).read(), 16) if os.path.exists(fb_file) else 0x80000000
    for attempt in range(2):
        build_fixtures({'AD6_KCODE': f'{code:x}', 'AD6_KDATA': f'{data:x}', 'AD6_FB': f'{fb:x}'})
        log = run_kernel.run(180, keys=None, image=image(), boot_profile=b'modern', ready=('modern', 1))
        bad, not_run, logged = judge(log, code, data, fb)
        if not_run:
            print('not run:', not_run)
            return 2
        if logged is not None and logged != fb and attempt == 0:
            fb = logged
            with open(fb_file, 'w') as f:
                f.write(f'{fb:x}')
            print(f'frame buffer is at {fb:#x}; rebuilding the fixtures and booting again')
            continue
        break
    print(next((l for l in log.splitlines() if l.startswith('modern CPU:')), 'no CPU line'))
    for l in log.splitlines():
        if l.startswith(('modern counts', 'modern: syscall entry')) or l.startswith('@TOS-EVENT\t1\ttest\t'):
            print(' ', l.replace('\t', ' '))
    for b in bad:
        print('FAIL', b)
    print('test_ad6_memory:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
