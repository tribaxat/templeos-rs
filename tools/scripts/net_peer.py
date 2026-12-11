"""The host side of the AD13 DNS test (#54, docs/AD13-IP-Stack.md): a whole IPv4 network for
one guest, on QEMU's `-netdev dgram` (every Ethernet frame is one UDP datagram on loopback).

It answers ARP for the router 10.0.2.2 and the DNS server 10.0.2.3, leases 10.0.2.15 by DHCP
(router 10.0.2.2, DNS 10.0.2.3, mask /24, one hour), and answers A queries by name:
good.test two addresses; none.test NXDOMAIN; trunc.test a truncated (TC) response; loop.test
first a reply with the wrong id and one whose answer name is a compression pointer to itself,
both of which the guest must drop, then two addresses on the retry; slow.test and hold.test
never. `log`
records what it did. Standard library only; `py -I tools/scripts/net_peer.py --selftest`
checks the codecs.
"""
import socket
import struct
import sys
import threading

MAC = bytes.fromhex('525400130002')
ROUTER, DNS, GUEST = bytes([10, 0, 2, 2]), bytes([10, 0, 2, 3]), bytes([10, 0, 2, 15])
ANSWERS = {b'good.test': [bytes([10, 0, 2, 40]), bytes([10, 0, 2, 41])],
           b'loop.test': [bytes([10, 0, 2, 42])]}


def csum(b):
    if len(b) % 2:
        b += b'\0'
    s = sum(struct.unpack(f'!{len(b) // 2}H', b))
    while s >> 16:
        s = (s & 0xffff) + (s >> 16)
    return ~s & 0xffff


def ipv4(src, dst, payload, proto=17):
    h = struct.pack('!BBHHHBBH4s4s', 0x45, 0, 20 + len(payload), 0, 0, 64, proto, 0, src, dst)
    return h[:10] + struct.pack('!H', csum(h)) + h[12:] + payload


def udp(src, sport, dst, dport, payload):
    return ipv4(src, dst, struct.pack('!HHHH', sport, dport, 8 + len(payload), 0) + payload)


def qname(msg):
    """The question's name of a DNS query, lower case, and the offset after its class."""
    i, labels = 12, []
    while msg[i]:
        labels.append(msg[i + 1:i + 1 + msg[i]])
        i += 1 + msg[i]
    return b'.'.join(labels).lower(), i + 5


def dns_reply(query, ips=(), rcode=0, tc=False, loop=False, wrong_id=False):
    _, end = qname(query)
    qid = struct.unpack('!H', query[:2])[0] ^ (0xffff if wrong_id else 0)
    flags = 0x8180 | rcode | (0x0200 if tc else 0)
    n = 1 if loop else len(ips)
    msg = struct.pack('!HHHHHH', qid, flags, 1, n, 0, 0) + query[12:end]
    if loop:  # the answer's owner name points at itself
        return msg + struct.pack('!HHHIH4s', 0xc000 | len(msg), 1, 1, 60, 4, ROUTER)
    return msg + b''.join(struct.pack('!HHHIH4s', 0xc00c, 1, 1, 60, 4, ip) for ip in ips)


def dhcp_reply(req, kind):
    xid, chaddr = req[4:8], req[28:44]
    opts = (bytes([53, 1, kind, 54, 4]) + ROUTER + bytes([51, 4]) + struct.pack('!I', 3600)
            + bytes([1, 4, 255, 255, 255, 0, 3, 4]) + ROUTER + bytes([6, 4]) + DNS + b'\xff')
    return (bytes([2, 1, 6, 0]) + xid + bytes(8) + GUEST + bytes(8) + chaddr + bytes(192)
            + bytes([99, 130, 83, 99]) + opts)


def dhcp_kind(p):
    i = 240
    while i + 1 < len(p) and p[i] != 255:
        if p[i] == 0:
            i += 1
            continue
        if p[i] == 53:
            return p[i + 2]
        i += 2 + p[i + 1]
    return None


class Peer:
    """Serves one guest: `port` is where QEMU sends, `qemu_port` where QEMU listens."""

    def __init__(self, qemu_port):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(('127.0.0.1', 0))
        self.port = self.sock.getsockname()[1]
        self.qemu = ('127.0.0.1', qemu_port)
        self.log = []
        self.asked = {}
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        errors = 0
        while errors < 16:  # a socket that keeps failing ends the peer; the log shows why
            try:  # Windows reports an earlier send to a closed port as a reset here
                frame, _ = self.sock.recvfrom(2048)
                for out in self.handle(frame):
                    self.sock.sendto(out, self.qemu)
            except (IndexError, struct.error, OSError) as e:
                errors += 1
                self.log.append(('bad', repr(e)))

    def handle(self, f):
        dst, src, kind = f[:6], f[6:12], struct.unpack('!H', f[12:14])[0]
        p = f[14:]
        eth = lambda to, t, body: to + MAC + struct.pack('!H', t) + body
        if kind == 0x0806 and p[7] == 1 and p[24:28] in (ROUTER, DNS):
            self.log.append(('arp', '.'.join(map(str, p[24:28]))))
            return [eth(src, 0x0806, p[:6] + b'\0\2' + MAC + p[24:28] + p[8:14] + p[14:18])]
        if kind != 0x0800 or p[9] != 17:
            return []
        ihl = (p[0] & 15) * 4
        sport, dport = struct.unpack('!HH', p[ihl:ihl + 4])
        body = p[ihl + 8:]
        if (sport, dport) == (68, 67):
            k = dhcp_kind(body)
            reply = {1: 2, 3: 5}.get(k)  # DISCOVER gets an OFFER, REQUEST an ACK
            if reply is None:
                return []
            self.log.append(('dhcp', {2: 'offer', 5: 'ack'}[reply]))
            return [eth(b'\xff' * 6, 0x0800, udp(ROUTER, 67, b'\xff' * 4, 68, dhcp_reply(body, reply)))]
        if p[16:20] != DNS or dport != 53 or dst != MAC:
            return []
        name, _ = qname(body)
        n = self.asked[name] = self.asked.get(name, 0) + 1
        self.log.append(('dns', name.decode(), n))
        if name in (b'slow.test', b'hold.test'):
            return []
        if name == b'loop.test' and n == 1:
            msgs = [dns_reply(body, ANSWERS[name], wrong_id=True), dns_reply(body, loop=True)]
        elif name in ANSWERS:
            msgs = [dns_reply(body, ANSWERS[name])]
        elif name == b'trunc.test':
            msgs = [dns_reply(body, tc=True)]
        else:
            msgs = [dns_reply(body, rcode=3)]
        return [eth(src, 0x0800, udp(DNS, 53, p[12:16], sport, m)) for m in msgs]


def selftest():
    q = struct.pack('!HHHHHH', 7, 0x0100, 1, 0, 0, 0) + b'\4Good\4test\0\0\1\0\1'
    assert qname(q) == (b'good.test', len(q))
    r = dns_reply(q, ANSWERS[b'good.test'])
    assert r[:4] == b'\0\7\x81\x80' and r[6:8] == b'\0\2' and r.endswith(bytes([10, 0, 2, 41]))
    assert dns_reply(q, wrong_id=True)[:2] == b'\xff\xf8'
    loop = dns_reply(q, loop=True)
    assert struct.unpack('!H', loop[len(q):len(q) + 2])[0] == 0xc000 | len(q)
    assert dns_reply(q, rcode=3)[3] & 15 == 3 and dns_reply(q, tc=True)[2] & 2
    assert csum(ipv4(ROUTER, GUEST, b'')[:20]) == 0
    req = bytes(4) + b'abcd' + bytes(20) + MAC + bytes(10 + 192) + bytes([99, 130, 83, 99, 53, 1, 1, 255])
    assert dhcp_kind(req) == 1
    a = dhcp_reply(req, 5)
    assert a[4:8] == b'abcd' and a[16:20] == GUEST and dhcp_kind(a) == 5
    print('net_peer selftest: ok')


if __name__ == '__main__' and sys.argv[1:] == ['--selftest']:
    selftest()
