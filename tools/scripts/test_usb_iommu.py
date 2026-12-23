"""The xHCI driver behind its own IOMMU domain, issue #761 (docs/P7-USB-Runtime.md, "Confinement").

Usage: py -I tools/scripts/test_usb_iommu.py [--host] [case ...]

Boots the AD11 windows image on a machine without an i8042 whose keyboard and mouse are QEMU's USB
devices on a qemu-xhci at 00:09.0, with a debug kernel built with KERNEL_USB=qemu KERNEL_IOMMU=qemu.
Keys typed through the QEMU monitor switch windows, which shows that USB input reaches the desk.

  vtd, tcg   behind intel-iommu under WHPX and TCG: the controller runs in domain 1 and never faults
  amd        the same behind amd-iommu, with KERNEL_IOMMU_UNIT=amd
  dma        KERNEL_USB_FAULT=dma: the first control transfer names a page outside the domain. It must
             fault, the page must keep its pattern, and the keyboard must work after one restart
  stale      KERNEL_USB_FAULT=dma-stale: a transfer names the control buffer after it was unmapped, which
             must end as dma does
  amddma, amdstale  the same two behind amd-iommu
  loop       KERNEL_USB_FAULT=dma-loop: every start faults; USB must stay off after the fourth
  open       dma without an IOMMU build: the page must change, which shows that the fixture writes
  noiommu    no IOMMU device: the modern profile must refuse USB
  adam       the USB desktop scenario of test_usb.py in the compatibility profile, confined

All run by default. --host checks the oracle against synthetic logs only. Exit 1 on failure.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402
import test_ad11_windows as ad11  # noqa: E402
import test_gui41_usb as gui  # noqa: E402
import test_usb as usb  # noqa: E402

VTD = '-device intel-iommu,intremap=off,aw-bits=39 '
AMD = '-device amd-iommu,dma-remap=on '
# Case: accelerator, IOMMU device, KERNEL_IOMMU, KERNEL_IOMMU_UNIT, KERNEL_USB_FAULT.
CASES = {'vtd': ('whpx', VTD, 'qemu', None, None), 'tcg': ('tcg', VTD, 'qemu', None, None),
         'amd': ('whpx', AMD, 'qemu', 'amd', None), 'dma': ('whpx', VTD, 'qemu', None, 'dma'),
         'amddma': ('whpx', AMD, 'qemu', 'amd', 'dma'), 'loop': ('whpx', VTD, 'qemu', None, 'dma-loop'),
         'stale': ('whpx', VTD, 'qemu', None, 'dma-stale'), 'amdstale': ('whpx', AMD, 'qemu', 'amd', 'dma-stale'),
         'open': ('whpx', '', None, None, 'dma'), 'noiommu': ('whpx', '', 'qemu', None, None),
         'adam': ('whpx', VTD, 'qemu', None, None)}
SID = 'iommu: fault sid=0048 '
KEYBOARD = 'usb: hid Keyboard port=5'
INTACT, CHANGED = 'usb: sentinel intact=Ok(())', 'usb: sentinel intact=Err("page changed")'
RUNNING = 'usb: controller running'


def judge(case, log):
    """What is wrong with a modern profile boot of `case`."""
    fault = CASES[case][4]
    lines = [l.rstrip('\r') for l in log.splitlines()]

    def count(start):
        return sum(l.startswith(start) for l in lines)
    bad = ['a panic'] if 'panic' in log.lower() else []
    if case == 'noiommu':
        if not count('usb: refused without its IOMMU domain: absent DMAR'):
            bad.append('USB was not refused for the absent DMAR')
        return bad + [f'{l!r} without a domain' for l in (RUNNING, KEYBOARD) if count(l)]
    if case == 'open':
        return bad + [f'missing {l!r}' for l in (CHANGED, 'usb: DMA unconfined: ') if not count(l)]
    if count('iommu: domain=1 sid=0048 ') != 1 or count('iommu: domain=') != 1:
        bad.append('not exactly one domain, of 00:09.0')
    # `starts` counts the controller's starts; each but the last ends in an injected fault.
    starts, faults = {None: (1, 0), 'dma': (2, 1), 'dma-stale': (2, 1), 'dma-loop': (4, 4)}[fault]
    if count(RUNNING) != starts:
        bad.append(f'{count(RUNNING)} controller starts, not {starts}')
    for l in (INTACT, 'usb: offline reason=DMA fault', 'usb: DMA revoked pages='):
        if count(l) != faults:
            bad.append(f'{count(l)} lines {l!r}, not {faults}')
    if count(SID) < faults or bool(count(SID)) != bool(faults) or count('iommu: fault sid=') != count(SID):
        bad.append(f'faults: {[l for l in lines if l.startswith("iommu: fault")]}')
    if count('usb: offline') != faults or 'quarantined' in log or count(CHANGED):
        bad.append('the controller stopped for another reason, or its pages were not revoked')
    if fault == 'dma-loop':
        if not count('usb: not restarted: 4 starts') or count(KEYBOARD):
            bad.append('USB did not stay off after the fourth start')
    elif not count(KEYBOARD) or 'win focus 8' not in log.partition('win minimised 8')[2]:
        bad.append('the USB keyboard did not switch windows')
    return bad


def wait(line):
    return '\x05' + line + '\n'


def eve(case, image):
    accel, iommu, build, unit, fault = CASES[case]
    # USB starts before the desktop does.
    keys = wait({'loop': 'usb: not restarted: 4 starts', 'open': 'usb: sentinel intact=',
                 'noiommu': 'usb: refused without its IOMMU domain'}.get(case, KEYBOARD))
    keys += wait('proc 1: ready windows')
    if case not in ('loop', 'open', 'noiommu'):
        keys += ad11.mon('sendkey meta_l-down') + wait('win minimised 8') + wait('win focus 2')
        keys += ad11.mon('sendkey alt-tab') + wait('win focus 8')
    keys += ad11.mon('quit')
    devices = iommu + gui.DEVICES.replace('qemu-xhci,', 'qemu-xhci,addr=09.0,')
    cpu = 'tcg -cpu max' if accel == 'tcg' else 'whpx -cpu host'
    env = {'KERNEL_USB': 'qemu', 'KERNEL_IOMMU': build, 'KERNEL_IOMMU_UNIT': unit, 'KERNEL_USB_FAULT': fault,
           'KERNEL_NVME': None, 'KERNEL_AHCI': None, 'KERNEL_HDA': None, 'KERNEL_NET': None, 'KERNEL_AD5': None}
    return run_kernel.run(timeout=140, keys=keys, ready=('windows', 1), image=image, boot_profile=b'modern\n',
                          qemu_args=f'-machine q35,usb=off,i8042=off -accel {cpu} -smp 1 -nic none {devices}',
                          build_env=env)


def adam():
    """The compatibility profile's USB desktop scenario, which judges its own input."""
    log = usb.hid(iommu=VTD)
    bad = [] if 'iommu: domain=1 sid=0048 ' in log else ['no domain of 00:09.0']
    return bad + [f'the log has {b!r}' for b in ('iommu: fault', 'usb: offline') if b in log]


def host():
    good = ['iommu: domain=1 sid=0048 tables=0x1 leaves=0', RUNNING + ' slots=4 pages=45', KEYBOARD + ' dci=3',
            'win minimised 8', 'win focus 8']
    hit = [SID + 'reason=5 write page=0x1 record=0x0/0x0', INTACT, 'usb: offline reason=DMA fault; quarantine=45 pages',
           'usb: DMA revoked pages=45']
    logs = {'vtd': good, 'dma': good[:2] + hit + good[1:], 'open': ['usb: DMA unconfined: x', CHANGED],
            'loop': good[:1] + (good[1:2] + hit) * 4 + ['usb: not restarted: 4 starts'],
            'noiommu': ['usb: refused without its IOMMU domain: absent DMAR']}
    for case, lines in logs.items():
        assert judge(case, '\n'.join(lines)) == [], (case, judge(case, '\n'.join(lines)))
        for i in range(len(lines)):
            assert judge(case, '\n'.join(lines[:i] + lines[i + 1:])), (case, lines[i])
    assert judge('vtd', '\n'.join(logs['dma'])) and judge('dma', '\n'.join(good))
    assert judge('dma', '\n'.join(logs['dma']).replace(INTACT, CHANGED))
    assert judge('noiommu', '\n'.join(logs['noiommu'] + [RUNNING]))
    print('host oracle controls PASS')


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return 0
    cases = sys.argv[1:] or list(CASES)
    for c in cases:
        if c not in CASES:
            raise SystemExit(f'unknown case {c}')
    image, failed = None, False
    for c in cases:
        if c == 'adam':
            bad = adam()
        else:
            if image is None:
                ad11.build()
                image = ad11.image()
            bad = judge(c, eve(c, image))
        for b in bad:
            print('FAIL', c, b)
        print('test_usb_iommu', c, 'FAIL' if bad else 'ok', flush=True)
        failed |= bool(bad)
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
