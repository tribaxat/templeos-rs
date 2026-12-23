"""AD22.1 several IOMMU domains at once, issue #759 (docs/AD22-Driver-Agent.md).

Usage: py -I tools/scripts/test_ad22_domains.py [--host] [whpx] [cm] [regs] [tcg] [wait]
                                               [amd] [amdtcg] [amdwait] [amdnone]

Boots the AD22 driver scenario of test_ad22_driver.py (its fixtures, image and oracle) with a
second DMA function: QEMU's edu device at 00:08.0, built with KERNEL_IOMMU_EDU=qemu, which the
kernel puts in its own VT-d domain whose leaves are the sentinel page and a page of its own.
The HD Audio driver's bad DMA to the sentinel therefore aims at the other domain's page. The
kernel's edu engine reads the sentinel, writes its own page, writes a page the HD Audio holder
was granted while that holder runs, and after the holder's release writes its own page again.

whpx: queued invalidation. cm: the same with caching-mode=on. regs: register-based
invalidation (KERNEL_IOMMU_QI=off). tcg: TCG instead of WHPX. Each needs the driver oracle
(with the edu lines set aside), both domains, both own-page writes, and exactly one write
fault of 0040 on the granted page. wait: no edu; KERNEL_GRANT_FAULT=wait drops the queued
invalidation of every release that holds buffers, so the first such release quarantines its
pages and the device, as the quarantine case of test_ad22_driver.py requires for a stop
failure.
amd, amdtcg, amdwait (#855): the whpx, tcg and wait cases on a kernel built with KERNEL_IOMMU_UNIT=amd
and QEMU's amd-iommu. That unit reports no fault address and logs one bad transfer as hundreds of
events, so these cases require faults of the right requester, both drivers ended for them, and the
sentinel and the granted page unchanged; the stale case's page cannot be checked. amdnone omits the
unit: the grant must be refused for the absent IVRS.
--host checks the oracle against synthetic logs only. Exit 1 on failure.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402
import test_ad22_driver as drv  # noqa: E402

EDU = ' -device edu,addr=08.0,dma_mask=0xffffffff'
UNIT = 'intel-iommu,intremap=off,aw-bits=39'
# Without dma-remap=on the unit translates nothing.
AMD_UNIT = 'amd-iommu,dma-remap=on'
# case: (accelerator case of test_ad22_driver, edu, caching mode, queued invalidation, fault)
CASES = {'whpx': ('whpx', True, False, True, None), 'cm': ('whpx', True, True, True, None),
         'regs': ('whpx', True, False, False, None), 'tcg': ('tcg', True, False, True, None),
         'wait': ('whpx', False, False, True, 'wait'),
         'amd': ('whpx', True, False, True, None), 'amdtcg': ('tcg', True, False, True, None),
         'amdwait': ('whpx', False, False, True, 'wait'), 'amdnone': ('noiommu', False, False, True, None)}
WAIT_CLOSE = 'hda grant: closed stop=Ok(()) leaves=Ok(()) iotlb=Err("invalidation wait timeout")'


def edu_lines(l):
    return l.startswith('edu: ') or l.startswith('iommu: fault sid=0040 ') or ' sid=0040 ' in l


def amd_faults(lines):
    """The two bad transfers behind the AMD unit, whose QEMU model names no page."""
    bad = []
    faults = [l for l in lines if l.startswith('iommu: fault sid=')]
    if len(faults) < 2 or not all(l.startswith('iommu: fault sid=0030 reason=2 ') for l in faults):
        bad.append(f'expected faults of 0030 only: {faults}')
    if sum(' device fault reason 2 ' in l for l in lines) != 2:
        bad.append('expected two drivers ended for their device faults')
    checks = [l for l in lines if l.startswith('iommu: fault without an address, ')]
    if checks != ['iommu: fault without an address, sentinel intact=Ok(())'] * 2:
        bad.append(f'expected the sentinel intact after both faults: {checks}')
    return bad


def judge(case, log, sound):
    _, edu, cm, qi, _ = CASES[case]
    lines = [l.rstrip('\r') for l in log.splitlines()]
    bad = []
    unit = [l for l in lines if l.startswith('iommu: TE=1 root=')]
    amd = case.startswith('amd')
    if case == 'amdnone':
        refused = 'hda grant: refused absent '
        bad += [f'missing: {refused}IVRS'] if refused + 'IVRS' not in lines else []
        return bad + drv.judge('noiommu', log.replace(refused + 'IVRS', refused + 'DMAR'), sound)
    want = f'qi={qi} cm={cm} rwbf=False domains=0'.replace('True', 'true').replace('False', 'false')
    if amd:
        unit = [l for l in lines if l.startswith('iommu: TE=1 ')]
        want = ' ids=256 domains=0'
        if not all(l.startswith('iommu: TE=1 amd devices=') for l in unit):
            bad.append(f'another unit than the AMD one: {unit}')
    if len(unit) != 1 or not unit[0].endswith(want):
        bad.append(f'expected one root with {want}: {unit}')
    if case in ('wait', 'amdwait'):
        # The quarantine oracle, with the invalidation timeout in place of the stop failure.
        if not any(l.startswith(WAIT_CLOSE) for l in lines):
            bad.append(f'missing: {WAIT_CLOSE}')
        log = log.replace(WAIT_CLOSE, 'hda grant: closed stop=Err("injected stop failure")')
        log = log.replace(' quarantined: invalidation wait timeout;', ' quarantined: injected stop failure;')
        return bad + drv.judge('quarantine', log, sound)
    bad += drv.judge('whpx', '\n'.join(l for l in lines if not edu_lines(l)), sound,
                     amd_faults if amd else drv.vtd_faults)
    for w in ['iommu: domain=1 sid=0030 ', 'iommu: domain=2 sid=0040 ', 'edu: domain=2 sid=0040 ',
              'edu: own page written page=', 'edu: own page after release written page=']:
        if sum(l.startswith(w) for l in lines) != 1:
            bad.append(f'expected one line starting {w!r}')
    if any('differs' in l for l in lines if l.startswith('edu: ')):
        bad.append('an edu page differs from the sentinel')
    if not amd and any('fault overflow' in l for l in lines):
        bad.append('a fault overflow')
    cross = [m.group(1) for l in lines for m in [re.match(r'edu: write to granted page=(0x[0-9a-f]+)$', l)] if m]
    faults = [l for l in lines if l.startswith('iommu: fault sid=0040 ')]
    if amd:
        if len(cross) != 1 or not faults or \
                not all(l.startswith('iommu: fault sid=0040 reason=2 ') for l in faults):
            bad.append(f'expected one write to a granted page {cross} and faults of 0040: {faults}')
        elif f'edu: granted page kept page={cross[0]}' not in lines:
            bad.append(f'missing: edu: granted page kept page={cross[0]}')
    elif len(cross) != 1 or len(faults) != 1 or \
            not faults[0].startswith(f'iommu: fault sid=0040 reason=5 write page={cross[0]} '):
        bad.append(f'expected one write fault of 0040 on the granted page {cross}: {faults}')
    elif f'edu: granted page kept page={cross[0]}' not in lines:
        bad.append(f'missing: edu: granted page kept page={cross[0]}')
    return bad


def boot(case):
    accel, edu, cm, qi, fault = CASES[case]
    drv.build_fixtures()
    wav = os.path.join(drv.OUT, f'domains-{case}.wav')
    if os.path.exists(wav):
        os.remove(wav)
    args = drv.qemu(accel, wav)
    if cm:
        args = args.replace(UNIT, UNIT + ',caching-mode=on')
    if case.startswith('amd'):
        args = args.replace(UNIT, AMD_UNIT)
    if edu:
        args += EDU
    env = {**drv.BUILD, 'KERNEL_IOMMU_EDU': 'qemu' if edu else None,
           'KERNEL_IOMMU_UNIT': 'amd' if case.startswith('amd') else None,
           'KERNEL_IOMMU_QI': None if qi else 'off', 'KERNEL_GRANT_FAULT': fault}
    log = run_kernel.run(240, keys=None, image=drv.image(), boot_profile=b'modern', ready=('modern', 1),
                         qemu_args=args, build_env=env)
    sound = drv.tone(wav) if os.path.exists(wav) else (0, 0.0)
    for l in log.splitlines():
        if l.startswith(('hda grant', 'iommu:', 'edu:', 'modern counts')) or ' device ' in l \
                or l.startswith(('@TOS-EVENT\t1\ttest\t', 'proc ')):
            print(' ', l.replace('\t', ' '))
    print(f'  audio: {sound[0]} loud frames, {sound[1]:.0f} crossings a second')
    bad = judge(case, log, sound)
    for b in bad:
        print('FAIL', case, b)
    print('test_ad22_domains', case, 'FAIL' if bad else 'ok', flush=True)
    return not bad


def host():
    """The oracle refuses logs that miss any required observation."""
    base = ['hda grant: ready bar=0xfebf0000 domain=1 tables=0x102000 sentinel=0x107000',
            'modern counts start: a b c d heap 1 x',
            'iommu: fault sid=0030 reason=5 write page=0x107000 record=0x1/0x2',
            'proc 9 device fault reason 5 page 0x107000',
            'iommu: faulted page unchanged bytes=4096 page=0x107000',
            'proc 1: D stale page 0000000000109000',
            'iommu: fault sid=0030 reason=5 write page=0x109000 record=0x1/0x2',
            'proc 12 device fault reason 5 page 0x109000',
            'iommu: faulted page unchanged bytes=4096 page=0x109000',
            'modern counts end: a b c d heap 2 x', 'modern: every process has ended']
    base += [drv.STOP] * (drv.GRANTS + 1) + ['proc 3 device grant 00:06.0 token 1 bar 0x1'] * drv.GRANTS
    base += ['proc 3 device grant released: 17 pages freed'] * drv.GRANTS
    base += [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in drv.FULL]
    extra = ['iommu: TE=1 root=0x100000 qi=true cm=false rwbf=false domains=0',
             'iommu: domain=1 sid=0030 tables=0x102000 leaves=0',
             'iommu: domain=2 sid=0040 tables=0x108000 leaves=0',
             'edu: domain=2 sid=0040 sentinel=0x107000 own=0x10d000',
             'edu: own page written page=0x10d000',
             'edu: write to granted page=0x10e000',
             'iommu: fault sid=0040 reason=5 write page=0x10e000 record=0x1/0x2',
             'edu: granted page kept page=0x10e000',
             'edu: own page after release written page=0x10d000']
    good = (3 * 44_100, 880.0)
    full = extra[:4] + base + extra[4:]
    assert judge('whpx', '\n'.join(full), good) == [], judge('whpx', '\n'.join(full), good)
    for i, line in enumerate(extra):
        assert judge('whpx', '\n'.join(l for l in full if l != line), good), line
    # The control's own observations still count, and a second 0040 fault or a differing page fails.
    assert judge('whpx', '\n'.join(l for l in full if 'page=0x109000 record' not in l), good)
    assert judge('whpx', '\n'.join(full + [extra[6]]), good)
    assert judge('whpx', '\n'.join(full + ['edu: own page differs page=0x10d000']), good)
    assert judge('cm', '\n'.join(full), good), 'cm=false accepted for caching mode'
    cm = [l.replace('cm=false', 'cm=true') for l in full]
    assert judge('cm', '\n'.join(cm), good) == []
    regs = [l.replace('qi=true', 'qi=false') for l in full]
    assert judge('regs', '\n'.join(regs), good) == [] and judge('whpx', '\n'.join(regs), good)
    wait = ['iommu: TE=1 root=0x100000 qi=true cm=false rwbf=false domains=0',
            'modern counts start: a', 'modern counts end: a', 'modern: every process has ended',
            'proc 4 device grant 00:06.0 token 1 bar 0x1', 'proc 4 device grant released: 0 pages freed',
            'proc 5 device grant 00:06.0 token 2 bar 0x1', 'proc 5 device grant released: 0 pages freed',
            'proc 6 device grant 00:06.0 token 3 bar 0x1', WAIT_CLOSE + ' buffers=2',
            'proc 6 device grant quarantined: invalidation wait timeout; 17 pages kept',
            'proc 5 device grant refused: Unavailable']
    wait += [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in drv.TESTS['quarantine']]
    assert judge('wait', '\n'.join(wait), (0, 0)) == [], judge('wait', '\n'.join(wait), (0, 0))
    for i in (0, 9, 10, 11):
        assert judge('wait', '\n'.join(wait[:i] + wait[i + 1:]), (0, 0)), wait[i]
    # The AMD cases: the same run with that unit's lines.
    skip = ('iommu: fault', 'iommu: TE=1', 'proc 9 device', 'proc 12 device')
    amd = ['iommu: TE=1 amd devices=0x100000 ids=256 domains=0'] + [l for l in full if not l.startswith(skip)]
    for pid in (9, 12):
        amd += ['iommu: fault sid=0030 reason=2 read page=0x0 record=0x1/0x0',
                f'proc {pid} device fault reason 2 page 0x0',
                'iommu: fault without an address, sentinel intact=Ok(())']
    amd += ['iommu: fault sid=0040 reason=2 read page=0x0 record=0x1/0x0', 'iommu: fault overflow: records were lost']
    assert judge('amd', '\n'.join(amd), good) == [], judge('amd', '\n'.join(amd), good)
    for gone in ('iommu: TE=1', 'iommu: fault sid=0030', 'proc 9 device fault', 'iommu: fault without',
                 'iommu: fault sid=0040', 'edu: granted page kept'):
        assert judge('amd', '\n'.join(l for l in amd if not l.startswith(gone)), good), gone
    changed = [l.replace('Ok(())', 'Err("page changed")') for l in amd]
    assert judge('amd', '\n'.join(changed), good) and judge('amd', '\n'.join(full), good)
    assert judge('whpx', '\n'.join(amd), good)
    none = ['hda grant: refused absent IVRS', 'modern counts start: a', 'modern counts end: a',
            'modern: every process has ended'] + [f'@TOS-EVENT\t1\ttest\t{t}\tpass' for t in drv.TESTS['noiommu']]
    assert judge('amdnone', '\n'.join(none), (0, 0)) == [] and judge('amdnone', '\n'.join(none[1:]), (0, 0))
    print('host oracle controls PASS')


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return 0
    cases = sys.argv[1:] or ['whpx', 'cm', 'regs', 'wait', 'amd', 'amdwait', 'amdnone']
    for c in cases:
        if c not in CASES:
            raise SystemExit(f'unknown case {c}')
    return 0 if all([boot(c) for c in cases]) else 1


if __name__ == '__main__':
    sys.exit(main())
