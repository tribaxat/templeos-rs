"""AD13 address configuration and DNS acceptance in QEMU (#54, docs/AD13-IP-Stack.md); WHPX.

Usage: py -I tools/scripts/test_ad13_dns.py

1. Starts net_peer.Peer, a host-side network on loopback UDP: DHCP, ARP and a DNS server with
   good, NXDOMAIN, truncated, hostile-then-good and silent names. Builds the debug kernel with
   KERNEL_NET=qemu KERNEL_NET_CASE=https (the build that serves applications) and the
   application tools/fixtures/ad13/dns.rs.
2. Boots the modern profile with the application as the only process and QEMU's modern
   virtio-net on `-netdev dgram` to the peer, so no slirp and no host resolver take part.
   -cpu host passes RDRAND through for the stack's seed.
3. The oracle: the lease the peer gave (address, router, mask), one line per name with the
   addresses or the error of call 44, the culprit rows (E_FAULT for unmapped, kernel-half and
   read-only buffers, E_INVAL for empty and over-long names), the contention case (E_LIMIT while
   image 1 owns a query, success after it is cancelled), the kernel's counts equal at the start and the end,
   every process ended, the NIC stopped, and the peer's log (each query asked the expected
   number of times, the invalid name never sent).
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, and the x86_64-unknown-none target.
"""
import os
import re
import socket
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import net_peer  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad13_net as netcase  # noqa: E402
import test_ad6_memory as mem  # noqa: E402

# name on the Run.TXT line, then the line the application must log
CASES = [('good.test', 'ok 10.0.2.40 10.0.2.41'), ('Good.TEST.', 'ok 10.0.2.40 10.0.2.41'),
         ('loop.test', 'ok 10.0.2.42'), ('none.test', 'err -9'), ('trunc.test', 'err -10'),
         ('bad..name', 'err -8'), ('slow.test', 'err -10')]
# How often the peer saw each query: the retry of loop.test after the two dropped replies,
# and the three tries of slow.test (docs/AD13-IP-Stack.md, "DNS query").
# good.test also by the culprit's read-only name and after the contention case, hold.test by the
# cancelled second process.
ASKED = {'good.test': 4, 'loop.test': 2, 'none.test': 1, 'trunc.test': 1, 'slow.test': 3, 'hold.test': 1}
# The culprit rows of dns.rs: refused arguments, then a name in a read-only page.
BAD = {'name-unmapped': -2, 'name-kernel': -2, 'out-unmapped': -2, 'out-kernel': -2, 'out-readonly': -2,
       'name-empty': -8, 'name-long': -8, 'name-huge': -8, 'name-readonly': 2}
CONTEND = 'dns contend go=2 busy err -5 after ok 10.0.2.40 10.0.2.41'
LEASE = 'net: lease addr=[10, 0, 2, 15] router=[10, 0, 2, 2] mask=[255, 255, 255, 0]'


def qemu_args(peer, qemu_port):
    return ('-machine pc-i440fx-11.1 -accel whpx -cpu host -nic none -netdev dgram,id=ad13net,'
            f'local.type=inet,local.host=127.0.0.1,local.port={qemu_port},'
            f'remote.type=inet,remote.host=127.0.0.1,remote.port={peer.port} -device '
            + netcase.DEVICE.format(legacy='on'))


def judge(log, peer_log):
    lines = [l.split(': ', 1)[-1] for l in log.splitlines()]
    bad = []
    for name, want in CASES:
        if f'dns {name} {want}' not in lines:
            bad.append(f'{name}: want {want!r}, got {[l for l in lines if l.startswith(f"dns {name} ")]}')
    for row, code in BAD.items():
        if f'dns bad {row} {code}' not in lines:
            bad.append(f'{row}: want {code}, got {[l for l in lines if l.startswith(f"dns bad {row} ")]}')
    if CONTEND not in lines:
        bad.append(f'contention: want {CONTEND!r}, got {[l for l in lines if "dns contend" in l or "dns hold" in l]}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in log.splitlines()) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    for text in ('net: admitted QEMU 1af4:1041', LEASE, 'modern: every process has ended',
                 'net: stopped status=0', 'net: pass case=https'):
        if not any(l.startswith(text) for l in log.splitlines()):
            bad.append(f'missing: {text}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in log.splitlines()):
        bad.append('the kernel halted or dumped a fault')
    asked = {}
    for e in peer_log:
        if e[0] == 'dns':
            asked[e[1]] = e[2]
    if asked != ASKED:
        bad.append(f'peer queries: want {ASKED}, got {asked}')
    if ('dhcp', 'ack') not in peer_log or any(e[0] == 'bad' for e in peer_log):
        bad.append(f'peer log: {peer_log}')
    return bad


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def main():
    net_peer.selftest()
    qemu_port = free_port()
    peer = net_peer.Peer(qemu_port)
    os.environ['TOS_QEMU_ARGS'] = qemu_args(peer, qemu_port)
    os.environ['KERNEL_NET'] = 'qemu'
    os.environ['KERNEL_NET_CASE'] = 'https'
    mem.build_kernel()
    https.build_app(os.path.join('tools', 'fixtures', 'ad13', 'dns.rs'), 'Dns.ELF')
    img = https.image([('Dns.ELF ' + ' '.join(n for n, _ in CASES), None), ('Dns.ELF hold', None)], 'Dns.ELF')
    log = run_kernel.run(300, keys=None, image=img, boot_profile=b'modern', ready=('modern', 1))
    for l in log.splitlines():
        if 'dns ' in l or l.startswith(('net: ', 'modern counts')):
            print(' ', l)
    print('  peer:', peer.log)
    bad = judge(log, peer.log)
    for b in bad:
        print('FAIL', b)
    print('test_ad13_dns:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
