"""QEMU-only virtio-net transport acceptance (AD13, issue #53); WHPX, one VM at a time.

Usage: py -I tools/scripts/test_ad13_net.py [case ...]
Cases: ping badhead oversize transitional absent default (default: all).
Each boot builds with KERNEL_NET=qemu (except default) and KERNEL_NET_CASE, attaches QEMU's
modern virtio-net-pci to a restricted user-mode network (FIXTURE below, docs/AD13-Net-Device.md),
boots to the desktop and reboots. ping: DHCP lease, ICMP echo to the gateway 10.0.2.2, a
deliberate transport reset and the echo again. badhead/oversize: the driver corrupts one RX used
element (head 999, length 1527) as a faulty device would; it must refuse it, reset and recover.
transitional (1af4:1000) and absent are refused before any claim; default never touches the NIC.
Every case must still reach a healthy desktop. No host network setup, TAP or physical disk.
"""
import os
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run_kernel  # noqa: E402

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
}


def boot(case):
    qemu, needs = CASES[case]
    for name in ('KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(name, None)
    if case != 'default':
        os.environ['KERNEL_NET'] = 'qemu'
    if case in ('badhead', 'oversize'):
        os.environ['KERNEL_NET_CASE'] = case
    os.environ['TOS_QEMU_ARGS'] = qemu.format(legacy='on')
    log = run_kernel.run(timeout=120)
    if 'panic' in log.lower() or 'fault:0x' in log.lower() or 'prompt' not in log:
        raise AssertionError(f'{case}: no healthy desktop; tail={log[-3000:]}')
    for text in needs:
        if text.format(case) not in log:
            raise AssertionError(f'{case}: missing {text.format(case)!r}; tail={log[-3000:]}')
    if case == 'default' and ('net:' in log or 'netdev user,id=ad13net' not in qemu):
        raise AssertionError('default build touched the NIC, or ran without it')
    if case not in ('ping', 'default') and 'net: echo seq=2' in log:
        raise AssertionError(f'{case}: the corrupted element was accepted')
    print('ok', case, flush=True)


if __name__ == '__main__':
    for name in sys.argv[1:] or CASES:
        boot(name)
