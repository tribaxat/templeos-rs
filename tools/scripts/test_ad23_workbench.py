"""AD23 driver workbench in QEMU, issue #643 (docs/AD23-Workbench.md).

Usage: py -I tools/scripts/test_ad23_workbench.py [--host] [whpx] [tcg]

1. Builds the AD23 fixtures with rustc for x86_64-unknown-none: the supervisor
   tools/fixtures/ad23/sup.rs, the AD6 peer and the workbench driver tools/fixtures/ad23/drv.rs,
   which links klib/src/workbench.rs and the generated candidate.
2. Boots the modern profile of a debug kernel built with KERNEL_HDA=qemu KERNEL_IOMMU=qemu on
   q35 with QEMU's VT-d unit and HD Audio at 00:06.0, as test_ad22_driver.py does.
   A disposable NVMe volume holds the same driver for a confined app_launch.
3. The oracle is the serial log: the supervisor's test events right, list, confined-grant, confined, stale, good,
   hypothesis, deadline, cancel, after and peer pass in order; pci_list names all seven q35 functions;
   the stale description is refused and never asks for the grant; the incomplete description
   stops at its poll's bound after its two writes and diverges from the known-good trace where
   the correction inserts its two steps; three successful evidence records match
   tools/fixtures/ad23/good.evidence; five grants, each released with a proven stop; no
   refusal, quarantine or IOMMU fault; equal counts at the start and the end. The first QEMU
   evidence record is saved to target/ad23/qemu-good.evidence for reuse.
--host checks the oracle against synthetic logs only. Exit 1 on failure.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib
from pathlib import Path
from unittest.mock import patch

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import mknvme_fixture as nvme  # noqa: E402
import redsea_mkiso  # noqa: E402
import run_kernel  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad23')
DRIVE = 'target/ad23/driver.img'
FIX = os.path.join(ROOT, 'tools', 'fixtures')
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
IMAGES = [('Sup.ELF', 'ad23/sup.rs'), ('Peer.ELF', 'ad6/peer.rs'), ('Drv.ELF', 'ad23/drv.rs')]
BUILD = {'KERNEL_HDA': 'qemu', 'KERNEL_IOMMU': 'qemu', 'KERNEL_NVME': 'qemu'}
TESTS = ['right', 'list', 'confined-grant', 'confined', 'stale', 'good', 'hypothesis', 'deadline', 'cancel', 'after', 'peer']
ARGS = 'pci_list zero=true untouched=true clamp=true same=true short=-2 clean=true unmapped=-2'
# live() prints one row per returned record and rejects counts above 32. Both
# boundary calls compare against that count, so pin the whole scan independently.
PCI = [
    'pci 00:00.0 8086:29c0 rev 00 class 060000',
    'pci 00:01.0 1234:1111 rev 02 class 030000',
    'pci 00:04.0 1b36:0010 rev 02 class 010802',
    'pci 00:06.0 8086:2668 rev 01 class 040300',
    'pci 00:1f.0 8086:2918 rev 02 class 060100',
    'pci 00:1f.2 8086:2922 rev 02 class 010601',
    'pci 00:1f.3 8086:2930 rev 02 class 0c0500',
]
# good, hypothesis (one grant for the failed attempt and the corrected rerun), deadline, cancel, after
GRANTS = 5
STOP = 'hda grant: stopped bme=0 run=0 corb=0 rirb=0 stable=20ms crst=0'
REQUIRED = [
    'wb stale match: the description is for 8086:2668 rev 02 class 040300, the device is '
    '8086:2668 rev 01 class 040300; stop',
    'wb stop timeout step 9 last 00000000',
    'wb diverge at 8: want t 9 w 0060 4 000f0000, got t 9 p 0068 2 00000000 n=64',
    'wb correction inserts 0000000000000002',
    'wb stop cancelled step 1',
]


def build_fixtures():
    os.makedirs(OUT, exist_ok=True)
    for elf, src in IMAGES:
        cmd = [RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-o', os.path.join(OUT, elf), os.path.join(FIX, src)]
        subprocess.run(cmd, check=True)


def image():
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/{elf}\n' for elf, _ in IMAGES))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def drive_name(path, root=ROOT):
    # run_kernel splits on whitespace and starts QEMU in the checkout root.
    # A junction can put the validated image outside that root.
    if Path(root, DRIVE).resolve() != path:
        raise SystemExit('refused: QEMU drive differs from the validated AD23 image')
    return DRIVE


def driver_disk():
    driver = Path(OUT, 'Drv.ELF').read_bytes()
    manifest = f'name=Drv\nabi=1\nversion=1\nsize={len(driver)}\ncrc={zlib.crc32(driver):08x}\n'
    app = [('App.ELF', driver), ('App.TXT', manifest.encode('ascii'))]
    tree = [('Modern', [('Apps', [('Drv', app)]), ('Files', [('Probe', [])])])]
    disk = bytearray(nvme.BLOCKS * nvme.BLK)
    nvme.gpt(disk)
    volume, _ = redsea_mkiso.build_volume(tree, nvme.P2[0], 8192)
    start = nvme.P2[0] * nvme.BLK
    disk[start:start + len(volume)] = volume
    path = Path(nvme.image_path(Path(OUT, 'driver.img')))
    name = drive_name(path)
    path.write_bytes(disk)
    return name


def qemu(case, relative):
    accel = '-accel tcg -cpu max' if case == 'tcg' else '-accel whpx -cpu host'
    return (f'{accel} -M q35 -smp 1 -nic none -device intel-iommu,intremap=off,aw-bits=39'
            f' -drive file={relative},format=raw,if=none,id=nv0 -device nvme,serial=p7nvme0,drive=nv0,addr=04.0'
            ' -audiodev none,id=snd -device intel-hda,id=hda,bus=pcie.0,addr=06.0,msi=off'
            ' -device hda-duplex,bus=hda.0,cad=0,audiodev=snd')


def key(line):
    """What two trace lines compare: operation, offset, width and value (docs/AD23-Workbench.md)."""
    return tuple(line.split(' ')[2:6])


def records(said):
    """The evidence records in the driver's lines, each a list of its lines up to `end`."""
    out, cur = [], None
    for l in said:
        if l.startswith('evidence '):
            cur = [l]
        elif cur is not None:
            cur.append(l)
            if l == 'end':
                out.append(cur)
                cur = None
    return out


def known():
    with open(os.path.join(FIX, 'ad23', 'good.evidence'), encoding='ascii') as f:
        return [key(l) for l in f.read().split('\n') if l.startswith('t ')]


def judge(log, want_trace):
    lines = [l.rstrip('\r') for l in log.splitlines()]
    said = [m.group(1) for m in (re.match(r'proc \d+: (.*)$', l) for l in lines) if m]
    observed = []
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            observed.append(l)
        elif m := re.match(r'proc \d+: (pci(?:_list)? .*)$', l):
            observed.append(m.group(1))
    expected = [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in TESTS]
    expected[1:1] = [ARGS, *PCI]
    bad = []
    if observed != expected:
        bad.append(f'wrong test sequence or PCI listing: {observed}')
    counts = {'start': [], 'end': []}
    for l in lines:
        m = re.match(r'modern counts (start|end): (.*)', l)
        if m:
            counts[m.group(1)].append(re.sub(r' heap \d+', '', m.group(2)))
    if not counts['start'] or counts['start'] != counts['end'][::-1]:
        bad.append(f'counts differ: {counts}')
    if 'modern: every process has ended' not in lines:
        bad.append('missing: modern: every process has ended')
    if any(l == 'halted' or l.startswith('fault 0x') or 'panic' in l for l in lines):
        bad.append('the kernel halted, panicked or dumped a fault')
    for r in REQUIRED:
        if r not in said:
            bad.append(f'missing: {r}')
    grants = [l for l in lines if ' device grant 00:06.0 ' in l]
    released = [l for l in lines if ' device grant released: ' in l]
    if len(grants) != GRANTS or len(released) != GRANTS:
        bad.append(f'{len(grants)} grants, {len(released)} released; expected {GRANTS} each')
    stops = [l for l in lines if l.startswith('hda grant: stopped ')]
    if len(stops) != GRANTS + 1 or any(l != STOP for l in stops):
        bad.append(f'expected {GRANTS + 1} proven stops (attach and every release): {stops}')
    if any(' device grant refused' in l or ' quarantined' in l or l.startswith('iommu: fault ') for l in lines):
        bad.append('a grant was refused or quarantined, or the device faulted')
    recs = records(said)
    good = [r for r in recs if r[0].startswith('evidence hda-bringup 2 ') and r[2] == 'result ok']
    if len(good) != 3 or any([key(l) for l in r if l.startswith('t ')] != want_trace for r in good):
        bad.append(f'expected three successful records matching good.evidence: {good}')
    failed = [r for r in recs if r[0].startswith('evidence hda-bringup 1 ')]
    # The known-good prefix with its two writes, then the exhausted poll: no write repeated.
    want_failed = want_trace[:8] + [('p', '0068', '2', '00000000')]
    if len(failed) != 1 or failed[0][2] != 'result stop timeout step 9 last 00000000' \
            or [key(l) for l in failed[0] if l.startswith('t ')] != want_failed:
        bad.append(f'expected one bounded stop of the incomplete description with two writes: {failed}')
    deadline = [r for r in recs if r[2] == 'result stop cancelled step 1']
    if len(deadline) != 1 or any(l.startswith('t ') for l in deadline[0]):
        bad.append(f'expected one deadline stop before any access: {deadline}')
    return bad, good


def boot(case):
    build_fixtures()
    log = run_kernel.run(240, keys=None, image=image(), boot_profile=b'modern', ready=('modern', 1),
                         qemu_args=qemu(case, driver_disk()), build_env=BUILD)
    for l in log.splitlines():
        if l.startswith(('hda grant', 'iommu:', 'modern counts', '@TOS-EVENT\t1\ttest\t', 'proc ')):
            print(' ', l.replace('\t', ' '))
    bad, good = judge(log, known())
    if good:
        with open(os.path.join(OUT, 'qemu-good.evidence'), 'w', newline='\n', encoding='ascii') as f:
            f.write('\n'.join(good[0]) + '\n')
    for b in bad:
        print('FAIL', case, b)
    print('test_ad23_workbench', case, 'FAIL' if bad else 'ok', flush=True)
    return not bad


def host():
    """The oracle refuses logs that miss any required observation."""
    root = Path(ROOT, 'checkout with spaces').resolve()
    argv = qemu('whpx', drive_name(root / DRIVE, root)).split()
    assert argv[argv.index('-drive') + 1] == 'file=target/ad23/driver.img,format=raw,if=none,id=nv0'
    redirected = root.parent / 'external target/ad23/driver.img'
    with patch.object(Path, 'resolve', autospec=True, return_value=redirected) as resolve:
        assert drive_name(redirected, root) == DRIVE
        resolve.assert_called_once_with(root / DRIVE)
        try:
            drive_name(redirected.with_name('other.img'), root)
        except SystemExit:
            pass
        else:
            raise AssertionError('accepted a mismatched QEMU image')
    trace = known()
    with open(os.path.join(FIX, 'ad23', 'good.evidence'), encoding='ascii') as f:
        ev = [l for l in f.read().split('\n') if l]
    failed = ['evidence hda-bringup 1 fnv 0', 'device x', 'result stop timeout step 9 last 00000000']
    failed += [l for l in ev if l.startswith('t ')][:8] + ['t 9 p 0068 2 00000000 n=64', 'end']
    deadline = ['evidence hda-bringup 2 fnv 0', 'device x', 'result stop cancelled step 1', 'end']
    said = REQUIRED + ev + failed + ev + deadline + ev
    full = ['modern counts start: a heap 1',
            'modern counts end: a heap 2', 'modern: every process has ended']
    full += [STOP] * (GRANTS + 1) + ['proc 3 device grant 00:06.0 token 1 bar 0x1'] * GRANTS
    full += ['proc 3 device grant released: 1 pages freed'] * GRANTS
    events = [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in TESTS]
    full += [events[0], f'proc 4: {ARGS}', *(f'proc 4: {row}' for row in PCI), *events[1:]]
    full += [f'proc 4: {l}' for l in said]
    ok, _ = judge('\n'.join(full), trace)
    assert ok == [], ok
    for row in PCI:
        line = f'proc 4: {row}'
        missing = full.copy()
        missing.remove(line)
        assert judge('\n'.join(missing), trace)[0], row
        duplicate = full.copy()
        duplicate.insert(full.index(line), line)
        assert judge('\n'.join(duplicate), trace)[0], row
    for early in ('list', 'confined'):
        moved = full.copy()
        event = events[TESTS.index(early)]
        moved.remove(event)
        moved.insert(moved.index(events[0]) + 1, event)
        assert judge('\n'.join(moved), trace)[0], early
    for field in ARGS.split()[1:]:
        assert judge('\n'.join(full).replace(field, field.split('=')[0] + '=wrong'), trace)[0], field
    for name in ('confined-grant', 'confined'):
        event = f'@TOS-EVENT\t1\ttest\t{name}\tpass'
        assert judge('\n'.join(full).replace(event, event[:-4] + 'fail'), trace)[0], name
    for i in range(len(full)):
        if full[i] in full[:i]:
            continue
        cut = '\n'.join(l for l in full if l != full[i])
        assert judge(cut, trace)[0], full[i]
    for extra in ['halted', 'proc 3 device grant refused: Busy', 'iommu: fault sid=0030 reason=5',
                  'proc 3 device grant quarantined: x; 1 pages kept']:
        assert judge('\n'.join(full + [extra]), trace)[0], extra
    # A repeated write inside the failed attempt fails the check.
    twice = '\n'.join(full).replace('proc 4: t 9 p 0068 2 00000000 n=64',
                                    'proc 4: t 8 w 0008 4 00000001\nproc 4: t 9 p 0068 2 00000000 n=64')
    assert judge(twice, trace)[0]
    # A successful record whose values differ from the known-good trace fails.
    wrong = '\n'.join(full).replace('proc 4: t 12 r 0064 4 1af40022', 'proc 4: t 12 r 0064 4 1af40023', 1)
    assert judge(wrong, trace)[0]
    print('host oracle controls PASS')


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return 0
    cases = sys.argv[1:] or ['whpx']
    for c in cases:
        if c not in ('whpx', 'tcg'):
            raise SystemExit(f'unknown case {c}')
    return 0 if all([boot(c) for c in cases]) else 1


if __name__ == '__main__':
    sys.exit(main())
