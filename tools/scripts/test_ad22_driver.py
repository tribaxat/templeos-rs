"""AD22 HD Audio in an isolated driver process, issue #642 (docs/AD22-Driver-Agent.md).

Usage: py -I tools/scripts/test_ad22_driver.py [--host] [whpx] [tcg] [noiommu] [quarantine]

1. Builds the AD22 fixtures with rustc for x86_64-unknown-none: the supervisor
   tools/fixtures/ad22/sup.rs, the AD6 peer and the driver tools/fixtures/ad22/drv.rs.
2. Boots the modern profile of a debug kernel built with KERNEL_HDA=qemu KERNEL_IOMMU=qemu on
   q35 with QEMU's VT-d unit and HD Audio at 00:06.0, recording the audio to a WAV file. Case
   noiommu omits the VT-d unit; tcg uses TCG instead of WHPX; quarantine adds
   KERNEL_GRANT_FAULT=stop, which fails the stop proof of every release.
3. The oracle is the serial log and the WAV file. whpx and tcg: the supervisor's test events
   right, contend, cancel, restart, revoked, baddma, crash, aftercrash, stale, exit and peer
   pass; exactly two recorded write faults of 0030, one on the sentinel page and one on the
   page the stale case reports, both pages unchanged; 13 grants each released with its pages
   freed after a stop with bus mastering read back off; equal counts at the start and the end;
   every process ended; the WAV holds a 440 Hz square wave. noiommu: right, isolation and peer
   pass, the grant is refused for the absent DMAR, nothing is granted. quarantine: right,
   cancel, quarantine and peer pass, the cancel case's release quarantines its 17 pages and the
   device, and the next grant is refused.
--host checks the oracle against synthetic logs only. Exit 1 on failure.
"""
import os
import re
import shutil
import subprocess
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad22')
FIX = os.path.join(ROOT, 'tools', 'fixtures')
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
IMAGES = [('Sup.ELF', 'ad22/sup.rs'), ('Peer.ELF', 'ad6/peer.rs'), ('Drv.ELF', 'ad22/drv.rs')]
BUILD = {'KERNEL_HDA': 'qemu', 'KERNEL_IOMMU': 'qemu'}
FULL = ['right', 'contend', 'cancel', 'restart', 'revoked', 'baddma', 'crash', 'aftercrash', 'stale',
        'exit', 'peer']
TESTS = {'whpx': FULL, 'tcg': FULL, 'noiommu': ['right', 'isolation', 'peer'],
         'quarantine': ['right', 'cancel', 'quarantine', 'peer']}
# probe twice, cancel, probe, restart (the contender is refused), revoked, baddma, crash,
# aftercrash, stale twice, exit and the play after it
GRANTS = 13
STOP = 'hda grant: stopped bme=0 run=0 corb=0 rirb=0 stable=20ms crst=0'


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


def qemu(case, wav):
    accel = '-accel tcg -cpu max' if case == 'tcg' else '-accel whpx -cpu host'
    args = f'{accel} -M q35 -smp 1 -nic none'
    if case != 'noiommu':
        args += ' -device intel-iommu,intremap=off,aw-bits=39'
    path = wav.replace('\\', '/')
    return (args + f' -audiodev wav,id=snd,path={path}'
            ' -device intel-hda,id=hda,bus=pcie.0,addr=06.0,msi=off'
            ' -device hda-duplex,bus=hda.0,cad=0,audiodev=snd,mixer=on')


def tone(path):
    """(loud frames, zero crossings per second of loud audio) of the recorded WAV. The samples
    run to the end of the file even when QEMU's exit left the header's sizes unwritten."""
    with open(path, 'rb') as f:
        raw = f.read()
    fmt, data = raw.find(b'fmt '), raw.find(b'data')
    if raw[:4] != b'RIFF' or fmt < 0 or data < 0:
        return 0, 0.0
    _, channels, rate, _, _, bits = struct.unpack_from('<HHIIHH', raw, fmt + 8)
    data = raw[data + 8:]
    if bits != 16 or channels < 1:
        return 0, 0.0
    step = 2 * channels
    left = [int.from_bytes(data[i:i + 2], 'little', signed=True) for i in range(0, len(data) - 1, step)]
    loud = [v for v in left if abs(v) > 500]
    crossings = sum(1 for a, b in zip(loud, loud[1:]) if (a > 0) != (b > 0))
    return len(loud), crossings * rate / max(len(loud), 1)


def vtd_faults(lines):
    """The two bad transfers behind VT-d: one recorded write fault each, naming its page."""
    bad = []
    faults = [l for l in lines if l.startswith('iommu: fault sid=')]
    sentinel = next((l.split('sentinel=')[1] for l in lines if 'sentinel=' in l), None)
    m = next((re.search(r'D stale page ([0-9a-f]{16})$', l) for l in lines if 'D stale page ' in l), None)
    stale = f'{int(m.group(1), 16):#x}' if m else None
    pages = [re.search(r' page=(0x[0-9a-f]+) ', l).group(1) for l in faults if ' page=0x' in l]
    if len(faults) != 2 or not all(l.startswith('iommu: fault sid=0030 reason=5 write page=') for l in faults) \
            or None in (sentinel, stale) or pages != [sentinel, stale] or sentinel == stale:
        bad.append(f'expected write faults of 0030 on the sentinel {sentinel} then the stale page {stale}: {faults}')
    for page in (sentinel, stale):
        if f'iommu: faulted page unchanged bytes=4096 page={page}' not in lines:
            bad.append(f'missing: iommu: faulted page unchanged bytes=4096 page={page}')
    if sum(' device fault reason 5 ' in l for l in lines) != 2:
        bad.append('expected two drivers ended for their device faults')
    return bad


def judge(case, log, sound, judge_faults=vtd_faults):
    lines = [l.rstrip('\r') for l in log.splitlines()]
    events = {}
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            _, _, _, name, verdict = l.split('\t')
            events[name] = verdict
    bad = [f'test {t}: {events.get(t, "missing")}' for t in TESTS[case] if events.get(t) != 'pass']
    bad += [f'unexpected test {t}' for t in events if t not in TESTS[case]]
    # The kernel's own start and end enclose the supervisor's: the pairs nest.
    counts = {'start': [], 'end': []}
    for l in lines:
        m = re.match(r'modern counts (start|end): (.*)', l)
        if m:
            counts[m.group(1)].append(re.sub(r' heap \d+', '', m.group(2)))   # tables may grow once
    if not counts['start'] or counts['start'] != counts['end'][::-1]:
        bad.append(f'counts differ: {counts}')
    if 'modern: every process has ended' not in lines:
        bad.append('missing: modern: every process has ended')
    if any(l == 'halted' or l.startswith('fault 0x') or 'panic' in l for l in lines):
        bad.append('the kernel halted, panicked or dumped a fault')
    grants = [l for l in lines if ' device grant 00:06.0 ' in l]
    released = [l for l in lines if ' device grant released: ' in l]
    if case == 'quarantine':
        want = ['hda grant: closed stop=Err("injected stop failure")',
                ' device grant quarantined: injected stop failure; 17 pages kept',
                ' device grant refused: Unavailable']
        for w in want:
            if not any(w in l for l in lines):
                bad.append(f'missing: {w}')
        if len(grants) != 3 or len(released) != 2:
            bad.append(f'{len(grants)} grants, {len(released)} released; expected 3 and 2')
        return bad
    if case == 'noiommu':
        if not any(l == 'hda grant: refused absent DMAR' for l in lines):
            bad.append('missing: hda grant: refused absent DMAR')
        if grants or any('iommu: TE=1' in l for l in lines):
            bad.append('a grant or translation without an IOMMU')
        return bad
    if not any(l.startswith('hda grant: ready ') for l in lines):
        bad.append('missing: hda grant: ready')
    if len(grants) != GRANTS or len(released) != GRANTS:
        bad.append(f'{len(grants)} grants, {len(released)} released; expected {GRANTS} each')
    if any(' quarantined' in l for l in lines):
        bad.append('a grant was quarantined')
    stops = [l for l in lines if l.startswith('hda grant: stopped ')]
    if len(stops) != GRANTS + 1 or any(l != STOP for l in stops):
        bad.append(f'expected {GRANTS + 1} proven stops (attach and every release): {stops}')
    bad += judge_faults(lines)
    loud, rate = sound
    # Three plays of at least a second each, a 440 Hz square wave: 880 crossings a second.
    if loud < 3 * 44_100 or not 800 <= rate <= 960:
        bad.append(f'audio: {loud} loud frames, {rate:.0f} crossings a second')
    return bad


def boot(case):
    build_fixtures()
    wav = os.path.join(OUT, f'{case}.wav')
    if os.path.exists(wav):
        os.remove(wav)
    log = run_kernel.run(240, keys=None, image=image(), boot_profile=b'modern', ready=('modern', 1),
                         qemu_args=qemu(case, wav),
                         build_env={**BUILD, 'KERNEL_GRANT_FAULT': 'stop' if case == 'quarantine' else None})
    sound = tone(wav) if os.path.exists(wav) else (0, 0.0)
    for l in log.splitlines():
        if l.startswith(('hda grant', 'iommu:', 'modern counts')) or ' device ' in l \
                or l.startswith(('@TOS-EVENT\t1\ttest\t', 'proc ')):
            print(' ', l.replace('\t', ' '))
    print(f'  audio: {sound[0]} loud frames, {sound[1]:.0f} crossings a second')
    bad = judge(case, log, sound)
    for b in bad:
        print('FAIL', case, b)
    print('test_ad22_driver', case, 'FAIL' if bad else 'ok', flush=True)
    return not bad


def host():
    """The oracle refuses logs that miss any required observation."""
    full = ['hda grant: ready bar=0xfebf0000 root=0x100000 sentinel=0x107000', 'modern counts start: a b c d heap 1 x',
            'iommu: fault sid=0030 reason=5 write page=0x107000 record=0x1/0x2',
            'proc 9 device fault reason 5 page 0x107000',
            'iommu: faulted page unchanged bytes=4096 page=0x107000',
            'proc 1: D stale page 0000000000109000',
            'iommu: fault sid=0030 reason=5 write page=0x109000 record=0x1/0x2',
            'proc 12 device fault reason 5 page 0x109000',
            'iommu: faulted page unchanged bytes=4096 page=0x109000',
            'modern counts end: a b c d heap 2 x', 'modern: every process has ended']
    full += [STOP] * (GRANTS + 1) + ['proc 3 device grant 00:06.0 token 1 bar 0x1'] * GRANTS
    full += ['proc 3 device grant released: 17 pages freed'] * GRANTS
    full += [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in FULL]
    good = (3 * 44_100, 880.0)
    assert judge('whpx', '\n'.join(full), good) == [], judge('whpx', '\n'.join(full), good)
    for i in range(len(full)):
        if full[i] in full[:i]:
            continue
        cut = '\n'.join(l for l in full if l != full[i])
        assert judge('whpx', cut, good), full[i]
    assert judge('whpx', '\n'.join(full), (44_100, 880.0))
    assert judge('whpx', '\n'.join(full + ['halted']), good)
    assert judge('whpx', '\n'.join(full + ['proc 3 device grant quarantined: x; 1 pages kept']), good)
    noiommu = ['hda grant: refused absent DMAR', 'modern counts start: a', 'modern counts end: a',
               'modern: every process has ended'] + [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in TESTS['noiommu']]
    assert judge('noiommu', '\n'.join(noiommu), (0, 0)) == []
    assert judge('noiommu', '\n'.join(noiommu + ['iommu: TE=1 sid=0030']), (0, 0))
    # A stale write that reached memory leaves no fault: one fault only must fail.
    assert judge('whpx', '\n'.join(l for l in full if 'page=0x109000 record' not in l), good)
    quarantine = ['modern counts start: a', 'modern counts end: a', 'modern: every process has ended',
                  'proc 4 device grant 00:06.0 token 1 bar 0x1', 'proc 4 device grant released: 0 pages freed',
                  'proc 5 device grant 00:06.0 token 2 bar 0x1', 'proc 5 device grant released: 0 pages freed',
                  'proc 6 device grant 00:06.0 token 3 bar 0x1',
                  'hda grant: closed stop=Err("injected stop failure") leaves=Ok(()) iotlb=Ok(()) buffers=2',
                  'proc 6 device grant quarantined: injected stop failure; 17 pages kept',
                  'proc 5 device grant refused: Unavailable']
    quarantine += [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in TESTS['quarantine']]
    assert judge('quarantine', '\n'.join(quarantine), (0, 0)) == [], judge('quarantine', '\n'.join(quarantine), (0, 0))
    for i in range(7, 11):
        assert judge('quarantine', '\n'.join(quarantine[:i] + quarantine[i + 1:]), (0, 0)), quarantine[i]
    print('host oracle controls PASS')


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return 0
    cases = sys.argv[1:] or ['whpx', 'noiommu']
    for c in cases:
        if c not in TESTS:
            raise SystemExit(f'unknown case {c}')
    return 0 if all([boot(c) for c in cases]) else 1


if __name__ == '__main__':
    sys.exit(main())
