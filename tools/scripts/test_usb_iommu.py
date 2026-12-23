"""The xHCI driver behind its own IOMMU domain and the process that works out its keyboards' and mice's
reports, issue #761 (docs/P7-USB-Runtime.md, "Confinement" and "Input process").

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
  crash, hang, bad  KERNEL_USB_FAULT=input-crash, input-hang, input-bad: with Shift held, the input process
             fails at the next key. The kernel must end it and release Shift, and the keyboard must work
             through a second process while the controller runs on
  crashloop  input-loop: every such key crashes it; USB input must stay off after the fourth process
  stick      input-stick: the keyboard is unplugged and the process answers that with a Shift press; the desk
             must let go of it, and a new keyboard must work
  reach      input-reach: the process tries every other system call, and all must be refused
  adam       the USB desktop scenario of test_usb.py in the compatibility profile, confined

All run by default. --host checks the oracle against synthetic logs only. Exit 1 on failure.
"""
import os
import re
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
         'crash': ('whpx', VTD, 'qemu', None, 'input-crash'), 'hang': ('whpx', VTD, 'qemu', None, 'input-hang'),
         'bad': ('whpx', AMD, 'qemu', 'amd', 'input-bad'), 'crashloop': ('whpx', VTD, 'qemu', None, 'input-loop'),
         'stick': ('whpx', VTD, 'qemu', None, 'input-stick'), 'reach': ('whpx', VTD, 'qemu', None, 'input-reach'),
         'adam': ('whpx', VTD, 'qemu', None, None)}
# KERNEL_USB_FAULT: why the kernel loses the input process, and how often.
LOST = {'input-crash': ('it ended', 1), 'input-hang': ('no answer', 1), 'input-bad': ('malformed answer', 1),
        'input-loop': ('it ended', 4)}
SID = 'iommu: fault sid=0048 '
KEYBOARD = 'usb: hid Keyboard port=5'
INTACT, CHANGED = 'usb: sentinel intact=Ok(())', 'usb: sentinel intact=Err("page changed")'
RUNNING = 'usb: controller running'
INPUT_PID = 67108832   # the first input process's; each later one is one lower (proc::input::serving)
INPUT_OFF = 'usb input: not restarted: 4 starts'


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
    starts, faults = {None: (1, 0), 'dma': (2, 1), 'dma-stale': (2, 1), 'dma-loop': (4, 4)}.get(fault, (1, 0))
    if count(RUNNING) != starts:
        bad.append(f'{count(RUNNING)} controller starts, not {starts}')
    for l in (INTACT, 'usb: offline reason=DMA fault', 'usb: DMA revoked pages='):
        if count(l) != faults:
            bad.append(f'{count(l)} lines {l!r}, not {faults}')
    if count(SID) < faults or bool(count(SID)) != bool(faults) or count('iommu: fault sid=') != count(SID):
        bad.append(f'faults: {[l for l in lines if l.startswith("iommu: fault")]}')
    if count('usb: offline') != faults or 'quarantined' in log or count(CHANGED):
        bad.append('the controller stopped for another reason, or its pages were not revoked')
    bad += judge_input(fault, lines)
    if fault == 'input-loop':
        if not count(INPUT_OFF) or 'win focus 8' in log.partition(INPUT_OFF)[2]:
            bad.append('USB input did not stay off after the fourth process')
    elif fault == 'dma-loop':
        if not count('usb: not restarted: 4 starts') or count(KEYBOARD):
            bad.append('USB did not stay off after the fourth start')
    elif not count(KEYBOARD) or 'win focus 8' not in log.partition('win minimised 8')[2]:
        bad.append('the USB keyboard did not switch windows')
    return bad


def judge_input(fault, lines):
    """What is wrong with the input processes of a boot: their starts, ends and system calls."""
    why, times = LOST.get(fault, (None, 0))
    serves = [l for l in lines if re.match(r'usb input: proc [0-9]+ serves', l)]
    # The end of the session, if the log reaches it, is no failure.
    lost = [l for l in lines if re.match('usb input: proc [0-9]+ lost', l) and 'the session ended' not in l]
    want = {'dma-loop': 0, 'input-loop': 4}.get(fault, times + 1)
    bad = []
    if len(serves) != want or [l.rpartition(' ')[2] for l in serves] != [str(i + 1) for i in range(want)]:
        bad.append(f'input processes started: {serves}, not {want}')
    # Released: the Shift that was held, and nothing else.
    if len(lost) != times or not all(l.endswith(f' lost: {why}; released 1') for l in lost):
        bad.append(f'input processes lost: {lost}, not {times} for {why!r} with one key released')
    # The desk's own account: it held Shift (1) and no modifier once the process was lost.
    freed = [l for l in lines if l.startswith('usb detach: modifiers ')]
    if len(freed) != times + (fault == 'input-stick') or any(l != 'usb detach: modifiers 0x1 to 0x0' for l in freed):
        bad.append(f'the desk did not let go of Shift: {freed}')
    closed = any(l.endswith('usb input: 0 foreign calls open') for l in lines)
    if closed != (fault == 'input-reach') or any('foreign calls open' in l for l in lines) != closed:
        bad.append('the input process has other system calls than its own')
    return bad


def wait(line):
    return '\x05' + line + '\n'


def eve(case, image):
    accel, iommu, build, unit, fault = CASES[case]
    # USB starts before the desktop does.
    keys = wait({'loop': 'usb: not restarted: 4 starts', 'open': 'usb: sentinel intact=',
                 'noiommu': 'usb: refused without its IOMMU domain'}.get(case, KEYBOARD))
    keys += wait('proc 1: ready windows')
    if fault in LOST:
        for n in range(LOST[fault][1]):
            keys += ad11.mon('sendkey shift-a') + wait(f'usb input: proc {INPUT_PID - n} lost')
    if case == 'stick':
        keys += ad11.mon('device_del usbkbd') + wait('usb: removed port=5')
        keys += ad11.mon('device_add usb-kbd,id=usbkbd2,bus=xhci.0,port=1,usb_version=2,msos-desc=off') + wait(KEYBOARD)
    if case == 'crashloop':
        keys += wait(INPUT_OFF) + ad11.mon('sendkey alt-tab') + '\x01\x01'
    elif case not in ('loop', 'open', 'noiommu'):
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
    good = ['iommu: domain=1 sid=0048 tables=0x1 leaves=0', RUNNING + ' slots=4 pages=45',
            'usb input: proc 99 serves, start 1', KEYBOARD + ' dci=3', 'win minimised 8', 'win focus 8']

    def lose(why, n):
        return f'usb detach: modifiers 0x1 to 0x0\nusb input: proc {100 - n} lost: {why}; released 1'

    def serve(n):
        return f'usb input: proc {100 - n} serves, start {n}'
    hit = [SID + 'reason=5 write page=0x1 record=0x0/0x0', INTACT, 'usb: offline reason=DMA fault; quarantine=45 pages',
           'usb: DMA revoked pages=45']
    logs = {'vtd': good, 'dma': good[:2] + hit + good[1:], 'open': ['usb: DMA unconfined: x', CHANGED],
            'loop': good[:1] + (good[1:2] + hit) * 4 + ['usb: not restarted: 4 starts'],
            'noiommu': ['usb: refused without its IOMMU domain: absent DMAR'],
            'crash': good[:4] + [lose('it ended', 1), serve(2)] + good[4:],
            'hang': good[:4] + [lose('no answer', 1), serve(2)] + good[4:],
            'bad': good[:4] + [lose('malformed answer', 1), serve(2)] + good[4:],
            'crashloop': good[:2] + [l for n in range(1, 5) for l in (serve(n), lose('it ended', n))] + [INPUT_OFF],
            'stick': good[:4] + ['usb detach: modifiers 0x1 to 0x0'] + good[4:],
            'reach': good[:3] + ['proc 99: usb input: 0 foreign calls open'] + good[3:]}
    for case, lines in logs.items():
        assert judge(case, '\n'.join(lines)) == [], (case, judge(case, '\n'.join(lines)))
        for i in range(len(lines)):
            assert judge(case, '\n'.join(lines[:i] + lines[i + 1:])), (case, lines[i])
    assert judge('vtd', '\n'.join(logs['dma'])) and judge('dma', '\n'.join(good))
    assert judge('dma', '\n'.join(logs['dma']).replace(INTACT, CHANGED))
    assert judge('crash', '\n'.join(logs['crash']).replace('released 1', 'released 0'))
    assert judge('crash', '\n'.join(logs['crash']).replace('0x1 to 0x0', '0x1 to 0x1'))
    assert judge('reach', '\n'.join(logs['reach']).replace(' 0 foreign', ' 3 foreign'))
    assert judge('crashloop', '\n'.join(logs['crashloop'] + ['win focus 8']))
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
