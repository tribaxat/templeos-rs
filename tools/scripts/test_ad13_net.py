"""QEMU-only virtio-net transport acceptance (AD13, issue #53); WHPX, one VM at a time.

Usage: py -I tools/scripts/test_ad13_net.py [case ...]
Cases: ping badhead oversize transitional absent default modern (default: all).
Each boot builds with KERNEL_NET=qemu (except default) and KERNEL_NET_CASE, attaches QEMU's
modern virtio-net-pci to a restricted user-mode network (FIXTURE below, docs/AD13-Net-Device.md),
boots to the desktop and reboots. ping: DHCP lease, ICMP echo to the gateway 10.0.2.2, a
deliberate transport reset and the echo again. badhead/oversize: the driver corrupts one RX used
element (head 999, length 1527) as a faulty device would; it must refuse it, reset and recover.
transitional (1af4:1000) and absent are refused before any claim; default never touches the NIC.
Every case must still reach a healthy desktop. modern boots the modern profile with one protected
process (tools/fixtures/ad13/spin.rs) that spins and logs `spin <n>`; the scheduler runs the
ping sequence between its slices, and the process must log progress between attach and reset,
between reset and recovery, and after the stop, in order, then exit 0.
No host network setup, TAP or physical disk.
"""
import os
import re
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run_kernel  # noqa: E402
import test_ad6_memory as mem  # noqa: E402

DEVICE = ('virtio-net-pci,id=ad13nic,netdev=ad13net,mac=52:54:00:13:00:01,disable-legacy={legacy},'
          'disable-modern=off,vectors=0,rx_queue_size=256,tx_queue_size=256,mq=off,packed=off,'
          'mrg_rxbuf=off,csum=off,guest_csum=off,gso=off,ctrl_vq=off,indirect_desc=off,event_idx=off,'
          'in_order=off,queue_reset=off,romfile=')
FIXTURE = ('-machine pc-i440fx-11.1 -accel whpx -nic none -netdev user,id=ad13net,net=10.0.2.0/24,'
           'dhcpstart=10.0.2.15,ipv6=off,restrict=on -device ' + DEVICE)
# restrict=on: slirp's DHCP omits the router and DNS options; 10.0.2.2 is reached on-link.
UP = ['net: admitted QEMU 1af4:1041', 'net: up mac=[52, 54, 00, 13, 00, 01] queues=32 pages=25',
      'net: lease addr=[10, 0, 2, 15] router=[0, 0, 0, 0]', 'net: echo seq=1 from 10.0.2.2',
      'net: reset status=0 outstanding=0', 'net: echo seq=3 from 10.0.2.2',
      'net: recovered after reset', 'net: stopped status=0 bme=0', 'net: pass case={} rx=', ' freed=25']
CASES = {
    'ping': (FIXTURE, UP + ['net: echo seq=2 from 10.0.2.2']),
    'badhead': (FIXTURE, UP + ['net: rejected RX element id=999 ', 'err=Invalid']),
    'oversize': (FIXTURE, UP + ['net: rejected RX element id=', ' len=1527 err=Invalid']),
    'transitional': (FIXTURE.replace('disable-legacy={legacy}', 'disable-legacy=off'),
                     ['net: found 1af4:1000', 'net: refused unsupported controller']),
    'absent': ('-machine pc-i440fx-11.1 -accel whpx -nic none', ['net: refused absent controller']),
    'default': (FIXTURE, []),
    'modern': (FIXTURE.replace('-accel whpx', '-accel whpx -cpu host'), UP + ['net: echo seq=2 from 10.0.2.2']),
}
SPIN = [('Spin.ELF', '../ad13/spin.rs')]


def modern_boot():
    """One modern-profile boot with the spin process; returns its log after checking progress."""
    mem.build_fixtures({}, SPIN)
    log = run_kernel.run(180, keys=None, image=mem.image(SPIN), boot_profile=b'modern',
                         ready=('modern', 1))
    lines = log.splitlines()
    spins = [(i, int(l.rsplit(' ', 1)[1])) for i, l in enumerate(lines)
             if re.fullmatch(r'proc \d+: spin \d+', l)]
    if [n for _, n in spins] != list(range(400)):
        raise AssertionError(f'modern: spin progress broken or incomplete; tail={log[-3000:]}')
    marks = []
    for text in ('net: up ', 'net: reset status=0', 'net: recovered after reset', 'net: stopped status=0'):
        at = [i for i, l in enumerate(lines) if l.startswith(text)]
        if len(at) < 1:
            raise AssertionError(f'modern: missing {text!r}; tail={log[-3000:]}')
        marks.append(at[-1] if text == 'net: up ' else at[0])
    # attach..reset, reset..recovery, stop..end; recovery and stop share one scheduler step.
    spans = [(marks[0], marks[1]), (marks[1], marks[2]), (marks[3], len(lines))]
    counts = [sum(a < i < b for i, _ in spins) for a, b in spans]
    if marks != sorted(marks) or 0 in counts:
        raise AssertionError(f'modern: process did not progress across the reset: marks={marks} counts={counts}')
    if 'modern: every process has ended' not in log or 'halted' in log:
        raise AssertionError(f'modern: process did not end cleanly; tail={log[-3000:]}')
    print('modern progress', counts, flush=True)
    return log


def boot(case):
    qemu, needs = CASES[case]
    for name in ('KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(name, None)
    if case != 'default':
        os.environ['KERNEL_NET'] = 'qemu'
    if case in ('badhead', 'oversize'):
        os.environ['KERNEL_NET_CASE'] = case
    os.environ['TOS_QEMU_ARGS'] = qemu.format(legacy='on')
    log = modern_boot() if case == 'modern' else run_kernel.run(timeout=120)
    if case != 'modern' and 'prompt' not in log or 'panic' in log.lower() or 'fault:0x' in log.lower():
        raise AssertionError(f'{case}: no healthy desktop; tail={log[-3000:]}')
    built = 'ping' if case == 'modern' else case  # the modern boot runs the ping sequence
    for text in needs:
        if text.format(built) not in log:
            raise AssertionError(f'{case}: missing {text.format(built)!r}; tail={log[-3000:]}')
    if case == 'default' and ('net:' in log or 'netdev user,id=ad13net' not in qemu):
        raise AssertionError('default build touched the NIC, or ran without it')
    if case in ('badhead', 'oversize') and 'net: echo seq=2' in log:
        raise AssertionError(f'{case}: the corrupted element was accepted')
    print('ok', case, flush=True)


if __name__ == '__main__':
    for name in sys.argv[1:] or CASES:
        boot(name)
