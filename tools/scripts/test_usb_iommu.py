"""The xHCI driver behind its own IOMMU domain and the process that works out its keyboards' and mice's
reports, issue #761 (docs/P7-USB-Runtime.md, "Confinement" and "Input process"), and the admission of a
controller by its PCI identity, issue #809 ("Admission and take-over").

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
  nec        a nec-usb-xhci behind a PCI Express port, at 01:00.0, that KERNEL_USB_ALLOW approves, behind
             amd-iommu: it runs in its own domain
  necdma     the same with the dma fault: the page must keep its pattern. QEMU's amd-iommu logs such a fault
             under the device and function alone, 0000 here, so the kernel only refuses the keyboard
  refuse     the same model with another revision approved: refused, and QEMU's trace shows no register or configuration write
  two        a nec-usb-xhci beside the approved qemu-xhci: only the approved one is used, and the trace shows no
             write to the other's configuration space
  foreign    KERNEL_USB_FAULT=vendor with a second mouse, a storage device and a tablet: the kernel's vendor
             request to the mouse is refused, and none of the three is ever configured
  mute       KERNEL_USB_FAULT=mute: a second mouse on port 7 never answers. It takes the controller offline
             twice; the third start skips its port, and the keyboard works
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
from tos_ref import ROOT  # noqa: E402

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
         'nec': ('whpx', AMD, 'qemu', 'amd', None), 'necdma': ('whpx', AMD, 'qemu', 'amd', 'dma'),
         'refuse': ('whpx', AMD, 'qemu', 'amd', None),
         'two': ('whpx', AMD, 'qemu', 'amd', None), 'foreign': ('whpx', VTD, 'qemu', None, 'vendor'),
         'mute': ('whpx', AMD, 'qemu', 'amd', 'mute'),
         'adam': ('whpx', VTD, 'qemu', None, None)}
ALLOW = {'nec': '1033:0194:03', 'necdma': '1033:0194:03', 'refuse': '1033:0194:04'}   # KERNEL_USB_ALLOW; else QEMU's qemu-xhci
NEC = 'usb: refused, not approved: 1033:0194:03 sid='
SKIPPED = 'usb: skipped port=7'
OTHER = ' -device usb-mouse,id=other,bus=xhci.0,port=3,usb_version=2,msos-desc=off'   # port 7
# The devices of `foreign`, and how the kernel refuses each.
FOREIGN = (OTHER + ' -drive if=none,id=stick,format=raw,file.driver=null-co,file.size=1M,file.read-zeroes=on'
           ' -device usb-storage,drive=stick,bus=xhci.0,port=5'
           ' -device usb-tablet,id=tablet,bus=xhci.0,port=4,usb_version=2,msos-desc=off')
REJECTED = ['usb: rejected port=7 reason=request not allowed', 'usb: rejected port=8 reason=no boot keyboard or mouse',
            'usb: rejected port=9 reason=configuration rejected']   # port 5 has no SuperSpeed twin
# QEMU's trace of a boot: the serial port's bytes, which place the kernel's log lines in it, every write to an
# xHCI register or to PCI configuration space, and every SET_CONFIGURATION a device got.
TRACED = {'refuse', 'two', 'foreign'}
TRACE = ''.join(f'-trace {e} ' for e in ('serial_write', 'usb_xhci_*_write', 'usb_set_config', 'pci_cfg_write'))
SCANNED = 'usb: approved controllers '   # logged after the PCI scan, before a controller is touched
# KERNEL_USB_FAULT: why the kernel loses the input process, and how often.
LOST = {'input-crash': ('it ended', 1), 'input-hang': ('no answer', 1), 'input-bad': ('malformed answer', 1),
        'input-loop': ('it ended', 4)}
KEYBOARD = 'usb: hid Keyboard port=5'
INTACT, CHANGED = 'usb: sentinel intact=Ok(())', 'usb: sentinel intact=Err("page changed")'
RUNNING = 'usb: controller running'
INPUT_PID = 67108832   # the first input process's; each later one is one lower (proc::input::serving)
INPUT_OFF = 'usb input: not restarted: 4 starts'


def after_scan(trace):
    """The USB events and the configuration writes to a nec-usb-xhci that QEMU traced after the kernel logged
    SCANNED; None when it never did."""
    text, events, found = '', [], False
    for line in trace.splitlines():
        m = re.search(r'(usb_\w+|serial_write|pci_cfg_write) (.*)', line)
        if not m:
            continue
        if m[1] == 'pci_cfg_write':
            events += [m[1]] * (found and 'nec-usb-xhci' in m[2])
        elif m[1] != 'serial_write':
            events += [m[1]] * found
        elif not found:
            at, value = (int(v, 16) for v in re.findall(r'0x([0-9a-fA-F]+)', m[2])[:2])
            text = (text + chr(value))[-len(SCANNED):] if at == 0 else text
            found = text == SCANNED
    return events if found else None


def judge(case, log, trace=''):
    """What is wrong with a modern profile boot of `case`."""
    fault = CASES[case][4]
    sid = '0100' if case in ('nec', 'necdma') else '0048'
    faulted = f'iommu: fault sid={sid} '
    lines = [l.rstrip('\r') for l in log.splitlines()]

    def count(start):
        return sum(l.startswith(start) for l in lines)
    bad = ['a panic'] if 'panic' in log.lower() else []
    if case == 'noiommu':
        if not count('usb: refused without its IOMMU domain: absent DMAR'):
            bad.append('USB was not refused for the absent DMAR')
        return bad + [f'{l!r} without a domain' for l in (RUNNING, KEYBOARD) if count(l)]
    if case in TRACED:
        events = after_scan(trace)
        configured = 0 if case == 'refuse' else 2   # the keyboard and the mouse
        if events is None or events.count('usb_set_config') != configured:
            bad.append(f'{events and events.count("usb_set_config")} devices configured, not {configured}')
        written = [e for e in events or [] if case == 'refuse' or e == 'pci_cfg_write']
        if written:
            bad.append(f'the refused controller was written to: {written[:5]}')
    if case == 'refuse':
        return bad + [f'missing {l!r}' for l in (SCANNED + ALLOW[case], NEC + '0048') if not count(l)] + [
            f'{l!r} for a refused controller' for l in ('usb: admitted', RUNNING, KEYBOARD, 'iommu: domain=') if count(l)]
    if count(NEC + '0040') != (case == 'two') or count('usb: admitted') != 1:
        bad.append('not exactly the approved controller was admitted')
    if case == 'foreign':
        bad += [f'missing {l!r}' for l in REJECTED if count(l) != 1]
    if case == 'open':
        return bad + [f'missing {l!r}' for l in (CHANGED, 'usb: DMA unconfined: ') if not count(l)]
    if count(f'iommu: domain=1 sid={sid} ') != 1 or count('iommu: domain=') != 1:
        bad.append(f'not exactly one domain, of {sid}')
    if case == 'necdma':
        return bad + [f'missing {l!r}' for l in (RUNNING, INTACT, 'iommu: fault sid=0000 ', 'usb: hid Mouse port=6',
                                                 'usb: rejected port=5 reason=initial device descriptor')
                      if count(l) != 1] + [f'{l!r}' for l in (CHANGED, 'usb: offline', KEYBOARD) if count(l)]
    # `starts` counts the controller's starts; each but the last ends in an injected fault.
    starts, faults = {None: (1, 0), 'dma': (2, 1), 'dma-stale': (2, 1), 'dma-loop': (4, 4), 'mute': (3, 0)}.get(fault, (1, 0))
    stops = 2 if fault == 'mute' else faults
    if count(RUNNING) != starts:
        bad.append(f'{count(RUNNING)} controller starts, not {starts}')
    for l, n in ((INTACT, faults), ('usb: offline reason=DMA fault', faults), ('usb: DMA revoked pages=', stops),
                 ('usb: offline reason=timeout', stops - faults), (SKIPPED, int(fault == 'mute'))):
        if count(l) != n:
            bad.append(f'{count(l)} lines {l!r}, not {n}')
    if count(faulted) < faults or bool(count(faulted)) != bool(faults) or count('iommu: fault sid=') != count(faulted):
        bad.append(f'faults: {[l for l in lines if l.startswith("iommu: fault")]}')
    if count('usb: offline') != stops or 'quarantined' in log or count(CHANGED):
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
    # A keyboard lost with nothing held says 0x0 to 0x0.
    freed = [l for l in lines if l.startswith('usb detach: modifiers ') and not l.endswith(' 0x0 to 0x0')]
    if len(freed) != times + (fault == 'input-stick') or any(l != 'usb detach: modifiers 0x1 to 0x0' for l in freed):
        bad.append(f'the desk did not let go of Shift: {freed}')
    closed = any(l.endswith('usb input: 0 foreign calls open') for l in lines)
    if closed != (fault == 'input-reach') or any('foreign calls open' in l for l in lines) != closed:
        bad.append('the input process has other system calls than its own')
    return bad


def wait(line):
    return '\x05' + line + '\n'


def machine(case, iommu):
    """The QEMU devices of `case`."""
    devices = gui.DEVICES
    if case in ('nec', 'necdma'):
        return (iommu + '-device pcie-root-port,id=rp,addr=09.0,chassis=1 '
                + devices.replace('qemu-xhci,', 'nec-usb-xhci,bus=rp,'))
    if case == 'refuse':
        devices = devices.replace('qemu-xhci,', 'nec-usb-xhci,')
    if case == 'two':
        iommu += '-device nec-usb-xhci,id=other,addr=08.0 '
    if case == 'foreign':
        devices = devices.replace('p2=4', 'p2=5') + FOREIGN
    if case == 'mute':
        devices += OTHER
    return iommu + devices.replace('usb-xhci,' if case == 'refuse' else 'qemu-xhci,',
                                   'usb-xhci,addr=09.0,' if case == 'refuse' else 'qemu-xhci,addr=09.0,')


def eve(case, image):
    accel, iommu, build, unit, fault = CASES[case]
    # USB starts before the desktop does.
    keys = wait({'loop': 'usb: not restarted: 4 starts', 'open': 'usb: sentinel intact=',
                 'noiommu': 'usb: refused without its IOMMU domain', 'refuse': NEC, 'necdma': 'usb: hid Mouse port=6',
                 'foreign': REJECTED[-1], 'mute': SKIPPED}.get(case, KEYBOARD))
    keys += wait('proc 1: ready windows')
    if fault in LOST:
        for n in range(LOST[fault][1]):
            keys += ad11.mon('sendkey shift-a') + wait(f'usb input: proc {INPUT_PID - n} lost')
    if case == 'stick':
        keys += ad11.mon('device_del usbkbd') + wait('usb: removed port=5')
        keys += ad11.mon('device_add usb-kbd,id=usbkbd2,bus=xhci.0,port=1,usb_version=2,msos-desc=off') + wait(KEYBOARD)
    if case == 'crashloop':
        keys += wait(INPUT_OFF) + ad11.mon('sendkey alt-tab') + '\x01\x01'
    elif case not in ('loop', 'open', 'noiommu', 'refuse', 'necdma'):
        keys += ad11.mon('sendkey meta_l-down') + wait('win minimised 8') + wait('win focus 2')
        keys += ad11.mon('sendkey alt-tab') + wait('win focus 8')
    keys += ad11.mon('quit')
    devices, trace = machine(case, iommu), None
    if case in TRACED:
        trace = os.path.join(ROOT, 'target', f'usbiommu-{case}.trace')
        if os.path.exists(trace):
            os.remove(trace)
        devices = f'{TRACE}-D target/usbiommu-{case}.trace {devices}'
    cpu = 'tcg -cpu max' if accel == 'tcg' else 'whpx -cpu host'
    env = {'KERNEL_USB': 'qemu', 'KERNEL_USB_ALLOW': ALLOW.get(case), 'KERNEL_IOMMU': build, 'KERNEL_IOMMU_UNIT': unit, 'KERNEL_USB_FAULT': fault,
           'KERNEL_NVME': None, 'KERNEL_AHCI': None, 'KERNEL_HDA': None, 'KERNEL_NET': None, 'KERNEL_AD5': None}
    log = run_kernel.run(timeout=140, keys=keys, ready=('windows', 1), image=image, boot_profile=b'modern\n',
                         qemu_args=f'-machine q35,usb=off,i8042=off -accel {cpu} -smp 1 -nic none {devices}',
                         build_env=env)
    if trace is None:
        return log, ''
    with open(trace, encoding='latin-1') as f:
        return log, f.read()


def adam():
    """The compatibility profile's USB desktop scenario, which judges its own input."""
    log = usb.hid(iommu=VTD)
    bad = [] if 'iommu: domain=1 sid=0048 ' in log else ['no domain of 00:09.0']
    return bad + [f'the log has {b!r}' for b in ('iommu: fault', 'usb: offline') if b in log]


def host():
    sid = 'iommu: fault sid=0048 '
    good = ['usb: admitted 1b36:000d:01 sid=0048', 'iommu: domain=1 sid=0048 tables=0x1 leaves=0', RUNNING + ' slots=4 pages=45',
            'usb input: proc 99 serves, start 1', KEYBOARD + ' dci=3', 'win minimised 8', 'win focus 8']

    def lose(why, n):
        return f'usb detach: modifiers 0x1 to 0x0\nusb input: proc {100 - n} lost: {why}; released 1'

    def serve(n):
        return f'usb input: proc {100 - n} serves, start {n}'
    hit = [sid + 'reason=5 write page=0x1 record=0x0/0x0', INTACT, 'usb: offline reason=DMA fault; quarantine=45 pages',
           'usb: DMA revoked pages=45']
    mute = ['usb: offline reason=timeout; quarantine=45 pages', 'usb: DMA revoked pages=45']
    logs = {'vtd': good, 'mute': good[:2] + (good[2:3] + mute) * 2 + good[2:5] + [SKIPPED + ', it'] + good[5:], 'dma': good[:3] + hit + good[2:],
            'open': good[:1] + ['usb: DMA unconfined: x', CHANGED],
            'loop': good[:2] + (good[2:3] + hit) * 4 + ['usb: not restarted: 4 starts'],
            'noiommu': ['usb: refused without its IOMMU domain: absent DMAR'],
            'crash': good[:5] + [lose('it ended', 1), serve(2)] + good[5:],
            'hang': good[:5] + [lose('no answer', 1), serve(2)] + good[5:],
            'bad': good[:5] + [lose('malformed answer', 1), serve(2)] + good[5:],
            'crashloop': good[:3] + [l for n in range(1, 5) for l in (serve(n), lose('it ended', n))] + [INPUT_OFF],
            'stick': good[:5] + ['usb detach: modifiers 0x1 to 0x0'] + good[5:],
            'reach': good[:4] + ['proc 99: usb input: 0 foreign calls open'] + good[4:],
            'nec': [l.replace('sid=0048', 'sid=0100') for l in good],
            'necdma': [l.replace('sid=0048', 'sid=0100') for l in good[:3]] + [
                INTACT, 'usb: rejected port=5 reason=initial device descriptor', 'usb: hid Mouse port=6 dci=3',
                'iommu: fault sid=0000 reason=2 read page=0x0 record=0x0/0x0'],
            'refuse': [SCANNED + ALLOW['refuse'], NEC + '0048'], 'two': [NEC + '0040'] + good, 'foreign': REJECTED + good}
    said = ''.join(f'1@2.3:serial_write write addr 0x00 val 0x{ord(c):02x}\n' for c in SCANNED)
    write, configure = '1@2.3:usb_xhci_oper_write off 0x0000, val 0x00000002\n', '1@2.3:usb_set_config dev 2, config 1, ret 0\n'
    config = '1@2.3:pci_cfg_write nec-usb-xhci 00:08.0 @0x4 <- 0x2\n'
    traces = {'refuse': config + write + configure + said, 'foreign': configure + said + write + configure * 2}
    traces['two'] = config + traces['foreign'] + config.replace('nec-', 'qemu-')
    for case, lines in logs.items():
        trace = traces.get(case, '')
        assert judge(case, '\n'.join(lines), trace) == [], (case, judge(case, '\n'.join(lines), trace))
        for i in range(len(lines)):
            assert judge(case, '\n'.join(lines[:i] + lines[i + 1:]), trace), (case, lines[i])
    for case, wrong in (('refuse', said + write), ('refuse', write), ('foreign', said + configure * 3), ('foreign', ''),
                        ('refuse', said + config), ('two', traces['two'] + config)):
        assert judge(case, '\n'.join(logs[case]), wrong), (case, wrong[-60:])
    assert judge('two', '\n'.join(logs['two'] + ['usb: admitted 1033:0194:03 sid=0040']))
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
            bad = judge(c, *eve(c, image))
        for b in bad:
            print('FAIL', c, b)
        print('test_usb_iommu', c, 'FAIL' if bad else 'ok', flush=True)
        failed |= bool(bad)
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
