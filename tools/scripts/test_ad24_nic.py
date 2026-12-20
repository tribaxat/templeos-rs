"""AD24 first new driver: QEMU's RTL8139C+ in an isolated driver process, issue #644
(docs/AD24-First-Driver.md).

Usage: py -I tools/scripts/test_ad24_nic.py [--host] [whpx] [tcg] [noiommu] [control]

1. Builds the AD24 fixtures with rustc for x86_64-unknown-none: the supervisor
   tools/fixtures/ad24/sup.rs, the AD6 peer and the driver tools/fixtures/ad24/drv.rs, which
   links klib/src/rtl8139.rs and klib/src/workbench.rs.
2. Boots the modern profile of a debug kernel built with KERNEL_NIC=qemu KERNEL_IOMMU=qemu on
   q35 with QEMU's VT-d unit and an rtl8139 at 00:07.0 (no option ROM) on a restricted user
   network, whose traffic QEMU writes to a pcap file. tcg uses TCG instead of WHPX; noiommu
   omits the VT-d unit; control builds the kernel without KERNEL_NIC (the unsupported
   baseline: no driver may reach the device).
3. The oracle is the serial log and the pcap file. whpx and tcg: the supervisor's test events
   right, arp, baddma, cancel, exit, after and peer pass; pci_list names 10ec:8139 rev 20 at
   00:07.0; the workbench probe's evidence matches tools/fixtures/ad24/probe.evidence; three
   ARP replies from 52:55:0a:00:02:02; exactly one recorded write fault of requester 0038, on
   the sentinel page, which stays unchanged; six grants each released with a proven stop; equal
   counts at the start and the end; every process ended. The pcap holds our ARP requests from
   52:54:00:12:34:56 and the gateway's replies. noiommu and control: right, isolation and peer
   pass, arp fails, nothing is granted and no frame from our MAC reaches the network.
--host checks the oracle against synthetic logs and captures only. Exit 1 on failure.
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

OUT = os.path.join(ROOT, 'target', 'ad24')
FIX = os.path.join(ROOT, 'tools', 'fixtures')
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
IMAGES = [('Sup.ELF', 'ad24/sup.rs'), ('Peer.ELF', 'ad6/peer.rs'), ('Drv.ELF', 'ad24/drv.rs')]
BUILD = {'KERNEL_NIC': 'qemu', 'KERNEL_IOMMU': 'qemu'}
FULL = ['right', 'arp', 'baddma', 'cancel', 'exit', 'after', 'peer']
REFUSED = ['right', 'arp', 'isolation', 'peer']
CASES = {'whpx': FULL, 'tcg': FULL, 'noiommu': REFUSED, 'control': REFUSED}
# probe, arp, baddma, cancel, exit, after
GRANTS = 6
REPLIES = 3
STOP = 'nic grant: stopped bme=0 cr=0 cpcr=0 rst=0'
MAC = '52:54:00:12:34:56'
GATEWAY = '52:55:0a:00:02:02'
REQUIRED = [
    'pci 00:07.0 10ec:8139 rev 20 class 020000',
    f'nic started mac {MAC}',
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


def qemu(case, pcap):
    accel = '-accel tcg -cpu max' if case == 'tcg' else '-accel whpx -cpu host'
    args = f'{accel} -M q35 -smp 1 -nic none'
    if case != 'noiommu':
        args += ' -device intel-iommu,intremap=off,aw-bits=39'
    path = pcap.replace('\\', '/')
    return (args + ' -netdev user,id=n0,restrict=on'
            f' -device rtl8139,netdev=n0,addr=07.0,romfile=,mac={MAC}'
            f' -object filter-dump,id=d0,netdev=n0,file={path}')


def frames(path):
    """The Ethernet frames of a classic little-endian pcap file; None when there is no such file,
    so a failed capture never passes as an empty one."""
    if not os.path.exists(path):
        return None
    with open(path, 'rb') as f:
        raw = f.read()
    if len(raw) < 24 or raw[:8] != b'\xd4\xc3\xb2\xa1\x02\x00\x04\x00':
        return None
    snaplen, link = struct.unpack_from('<II', raw, 16)
    if link != 1 or snaplen < 14:
        return None
    out, at = [], 24
    while at < len(raw):
        if len(raw) - at < 16:
            return None
        incl, original = struct.unpack_from('<II', raw, at + 8)
        at += 16
        if incl != original or not 14 <= incl <= min(snaplen, len(raw) - at):
            return None
        out.append(raw[at:at + incl])
        at += incl
    return out


def mac(b):
    return ':'.join(f'{x:02x}' for x in b)


def arps(capture):
    """(requests from our MAC for the gateway, replies from the gateway to our MAC, frames from
    our MAC) in the capture."""
    req = rep = ours = 0
    for f in capture or []:
        ours += mac(f[6:12]) == MAC
        if len(f) < 42:
            continue
        if f[12:14] != b'\x08\x06' or f[14:20] != b'\x00\x01\x08\x00\x06\x04':
            continue
        op = f[20:22]
        if op == b'\x00\x01' and mac(f[22:28]) == MAC and f[38:42] == bytes([10, 0, 2, 2]):
            req += 1
        if op == b'\x00\x02' and mac(f[0:6]) == MAC and mac(f[22:28]) == GATEWAY:
            rep += 1
    return req, rep, ours


def key(line):
    """What two trace lines compare: operation, offset, width and value (docs/AD23-Workbench.md)."""
    return tuple(line.split(' ')[2:6])


def known():
    with open(os.path.join(FIX, 'ad24', 'probe.evidence'), encoding='ascii') as f:
        return [key(l) for l in f.read().split('\n') if l.startswith('t ')]


def records(said):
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


def judge(case, log, capture):
    lines = [l.rstrip('\r') for l in log.splitlines()]
    said = [m.group(1) for m in (re.match(r'proc \d+: (.*)$', l) for l in lines) if m]
    events = {}
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            _, _, _, name, verdict = l.split('\t')
            events[name] = verdict
    want = CASES[case]
    expected = {t: 'fail' if t == 'arp' and want is REFUSED else 'pass' for t in want}
    bad = [f'test {t}: {events.get(t, "missing")}' for t, v in expected.items() if events.get(t) != v]
    bad += [f'unexpected test {t}' for t in events if t not in want]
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
    grants = [l for l in lines if ' device grant 00:07.0 ' in l]
    if capture is None:
        bad.append('no valid pcap capture')
    req, rep, ours = arps(capture)
    if want is REFUSED:
        refusal = 'nic grant: refused absent DMAR' if case == 'noiommu' else None
        if refusal and refusal not in lines:
            bad.append(f'missing: {refusal}')
        if case == 'control' and any(l.startswith('nic') for l in lines):
            bad.append('the control build has a NIC grant')
        # E_NOENT: no grantable 00:07.0 (control), or its isolation is refused (noiommu).
        if 'nic grant refused fffffffffffffff7' not in said:
            bad.append('missing: nic grant refused fffffffffffffff7')
        if grants or any('iommu: TE=1' in l for l in lines) and case == 'noiommu':
            bad.append('a grant, or translation without an IOMMU')
        if ours:
            bad.append(f'{ours} frames from {MAC} without a driver')
        return bad
    for r in REQUIRED:
        if r not in said:
            bad.append(f'missing: {r}')
    if not any(l.startswith('nic grant: ready ') for l in lines):
        bad.append('missing: nic grant: ready')
    released = [l for l in lines if ' device grant released: ' in l]
    if len(grants) != GRANTS or len(released) != GRANTS:
        bad.append(f'{len(grants)} grants, {len(released)} released; expected {GRANTS} each')
    stops = [l for l in lines if l.startswith('nic grant: stopped ')]
    if len(stops) != GRANTS + 1 or any(l != STOP for l in stops):
        bad.append(f'expected {GRANTS + 1} proven stops (attach and every release): {stops}')
    if not any(' device grant refused: no GRANT_DEVICE right' in l for l in lines):
        bad.append('missing: the right case\'s refusal')
    # The right case's refusal is expected; any other refusal is not.
    if any(' quarantined' in l or ' device grant refused' in l and 'no GRANT_DEVICE right' not in l
           for l in lines):
        bad.append('a grant was refused or quarantined')
    replies = [l for l in said if l == f'nic arp reply from {GATEWAY}']
    if len(replies) != REPLIES:
        bad.append(f'{len(replies)} ARP replies; expected {REPLIES}')
    # arp and after probe the device first.
    probes = [r for r in records(said) if r[0].startswith('evidence rtl8139-id 1 ')]
    if len(probes) != 2 or any(r[2] != 'result ok' or [key(l) for l in r if l.startswith('t ')] != known()
                               for r in probes):
        bad.append(f'expected two probe records matching probe.evidence: {probes}')
    faults = [l for l in lines if l.startswith('iommu: fault sid=')]
    sentinel = next((l.split('sentinel=')[1] for l in lines if l.startswith('nic grant: ready ')), None)
    if len(faults) != 1 or not faults[0].startswith(f'iommu: fault sid=0038 reason=5 write page={sentinel} '):
        bad.append(f'expected one write fault of 0038 on the sentinel {sentinel}: {faults}')
    if f'iommu: faulted page unchanged bytes=4096 page={sentinel}' not in lines:
        bad.append(f'missing: iommu: faulted page unchanged bytes=4096 page={sentinel}')
    if sum(' device fault reason 5 ' in l for l in lines) != 1:
        bad.append('expected one driver ended for its device fault')
    # Requests: arp, baddma, exit, after; replies: all but the one the fault swallowed may be
    # captured before the device's DMA, so the bad one is captured too.
    if req < REPLIES + 1 or rep < REPLIES:
        bad.append(f'capture: {req} ARP requests from {MAC}, {rep} replies from {GATEWAY}')
    return bad


def boot(case):
    build_fixtures()
    pcap = os.path.join(OUT, f'{case}.pcap')
    if os.path.exists(pcap):
        os.remove(pcap)
    build = {'KERNEL_IOMMU': 'qemu'} if case == 'control' else BUILD
    log = run_kernel.run(240, keys=None, image=image(), boot_profile=b'modern', ready=('modern', 1),
                         qemu_args=qemu(case, pcap), build_env=build)
    capture = frames(pcap)
    for l in log.splitlines():
        if l.startswith(('nic', 'iommu:', 'modern counts')) or ' device ' in l \
                or l.startswith(('@TOS-EVENT\t1\ttest\t', 'proc ')):
            print(' ', l.replace('\t', ' '))
    print('  capture: {} requests, {} replies, {} frames from our MAC'.format(*arps(capture)))
    bad = judge(case, log, capture)
    for b in bad:
        print('FAIL', case, b)
    print('test_ad24_nic', case, 'FAIL' if bad else 'ok', flush=True)
    return not bad


def arp_frame(op, src, dst, sha, tpa):
    b = lambda m: bytes(int(x, 16) for x in m.split(':'))  # noqa: E731
    return (b(dst) + b(src) + b'\x08\x06\x00\x01\x08\x00\x06\x04' + op + b(sha) + bytes([10, 0, 2, 15])
            + bytes(6) + bytes(tpa))


def host():
    """The oracle refuses logs and captures that miss any required observation."""
    with open(os.path.join(FIX, 'ad24', 'probe.evidence'), encoding='ascii') as f:
        ev = [l for l in f.read().split('\n') if l]
    request = arp_frame(b'\x00\x01', MAC, 'ff:ff:ff:ff:ff:ff', MAC, [10, 0, 2, 2])
    reply = arp_frame(b'\x00\x02', GATEWAY, MAC, GATEWAY, [10, 0, 2, 15])
    capture = [request] * 4 + [reply] * 3
    said = REQUIRED + ev + ev + [f'nic arp reply from {GATEWAY}'] * REPLIES
    full = ['nic grant: ready bar=0xc1000000 domain=1 tables=0x100000 sentinel=0x107000',
            'modern counts start: a heap 1', 'modern counts end: a heap 2',
            'modern: every process has ended',
            'iommu: fault sid=0038 reason=5 write page=0x107000 record=0x1/0x2',
            'proc 6 device fault reason 5 page 0x107000',
            'iommu: faulted page unchanged bytes=4096 page=0x107000']
    full += ['proc 3 device grant refused: no GRANT_DEVICE right or confined']
    full += [STOP] * (GRANTS + 1) + ['proc 3 device grant 00:07.0 token 1 bar 0x1'] * GRANTS
    full += ['proc 3 device grant released: 6 pages freed'] * GRANTS
    full += [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in FULL]
    full += [f'proc 4: {l}' for l in said]
    assert judge('whpx', '\n'.join(full), capture) == [], judge('whpx', '\n'.join(full), capture)
    for i in range(len(full)):
        if full[i] in full[:i]:
            continue
        cut = '\n'.join(l for l in full if l != full[i])
        assert judge('whpx', cut, capture), full[i]
    for extra in ['halted', 'proc 3 device grant refused: Held', 'proc 3 device grant quarantined: x; 6 pages kept',
                  'iommu: fault sid=0038 reason=5 write page=0x108000 record=0x1/0x2']:
        assert judge('whpx', '\n'.join(full + [extra]), capture), extra
    assert judge('whpx', '\n'.join(full), [request] * 4 + [reply] * 2)
    assert judge('whpx', '\n'.join(full), [request] * 3 + [reply] * 3)
    # A probe whose values differ from the known-good trace fails.
    wrong = '\n'.join(full).replace('r 0000 4 12005452', 'r 0000 4 12005453')
    assert judge('whpx', wrong, capture)
    for case in ('control', 'noiommu'):
        refused = ['modern counts start: a', 'modern counts end: a', 'modern: every process has ended',
                   'proc 4: nic grant refused fffffffffffffff7']
        if case == 'noiommu':
            refused.append('nic grant: refused absent DMAR')
        refused += [f'@TOS-EVENT\t1\ttest\t{t}\t{"fail" if t == "arp" else "pass"}' for t in REFUSED]
        assert judge(case, '\n'.join(refused), []) == [], judge(case, '\n'.join(refused), [])
        assert judge(case, '\n'.join(refused), None)  # no capture proves nothing
        # The baseline must fail the device-specific operation and stay off the network.
        assert judge(case, '\n'.join(refused).replace('arp\tfail', 'arp\tpass'), [])
        assert judge(case, '\n'.join(refused), [request])
        for i in range(len(refused)):
            assert judge(case, '\n'.join(refused[:i] + refused[i + 1:]), []), refused[i]
    assert frames_selftest()
    print('host oracle controls PASS')


def frames_selftest():
    """`frames` reads back what a pcap writer writes."""
    path = os.path.join(OUT, 'selftest.pcap')
    os.makedirs(OUT, exist_ok=True)
    header = struct.pack('<IHHiIII', 0xa1b2c3d4, 2, 4, 0, 0, 65536, 1)
    body = [b'\x01' * 60, b'\x02' * 64]
    records = b''.join(struct.pack('<IIII', 0, 0, len(p), len(p)) + p for p in body)
    good = header + records
    for data, expected in [(header, []), (good, body), (header[:-1], None),
                           (bytes.fromhex('4d3cb2a1') + header[4:], None),
                           (header[:20] + struct.pack('<I', 101) + records, None),
                           (header[:16] + struct.pack('<II', 63, 1) + records, None),
                           (header + records[:15], None), (good + b'\0', None), (good[:-1], None),
                           (header + struct.pack('<IIII', 0, 0, 60, 61) + body[0], None),
                           (header + struct.pack('<IIII', 0, 0, 13, 13) + bytes(13), None)]:
        with open(path, 'wb') as f:
            f.write(data)
        if frames(path) != expected:
            return False
    return frames(path + '.missing') is None


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return 0
    cases = sys.argv[1:] or ['whpx', 'control']
    for c in cases:
        if c not in CASES:
            raise SystemExit(f'unknown case {c}')
    return 0 if all([boot(c) for c in cases]) else 1


if __name__ == '__main__':
    sys.exit(main())
