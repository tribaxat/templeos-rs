"""The host-side HTTPS test server of AD13 (#55, docs/AD13-TLS.md), with the test PKI of
tls/tests/certs (regenerate with tls/tests/certs/gen.py). Python standard library only.

Usage: py -I tools/scripts/https_server.py --selftest
Each mode listens on its own loopback port: good (leaf good, answers GET / with BODY and
close_notify), expired (leaf expired), rogue (leaf signed by the untrusted other_ca) and cut
(leaf good, sends the response but only part of its last TLS record, then closes TCP without
close_notify). The guest reaches 127.0.0.1 as 10.0.2.2 through QEMU's user network.
--selftest checks every mode with Python's own TLS client and exits nonzero on a mismatch.
"""
import base64
import os
import socket
import ssl
import sys
import tempfile
import threading

CERTS = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'tls', 'tests', 'certs')
BODY = b'hello over tls\n'
RESPONSE = b'HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s' % (len(BODY), BODY)
LEAF = {'good': 'good', 'expired': 'expired', 'rogue': 'rogue', 'cut': 'good'}
TIMEOUT = 20


def pem(der, kind):
    b = base64.encodebytes(der).decode()
    return f'-----BEGIN {kind}-----\n{b}-----END {kind}-----\n'


def context(tmp, leaf):
    """A server context for `leaf`, from the DER files written out as PEM under `tmp`."""
    cert, key = os.path.join(tmp, leaf + '.pem'), os.path.join(tmp, leaf + '.key')
    for path, src, kind in ((cert, leaf + '.der', 'CERTIFICATE'), (key, leaf + '_key.der', 'PRIVATE KEY')):
        with open(os.path.join(CERTS, src), 'rb') as f, open(path, 'w', newline='\n') as out:
            out.write(pem(f.read(), kind))
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    return ctx


def pump(sock, obj, inb, outb, step):
    """Runs `step` on the TLS object, moving bytes through the socket until it completes."""
    while True:
        try:
            r = step()
            if outb.pending:
                sock.sendall(outb.read())
            return r
        except ssl.SSLWantReadError:
            if outb.pending:
                sock.sendall(outb.read())
            data = sock.recv(16384)
            if not data:
                raise ConnectionError('peer closed')
            inb.write(data)


class Server:
    """One listening socket per mode, each served by a thread; `log` records what happened."""

    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.log = []
        self.ports = {}
        for mode, leaf in LEAF.items():
            s = socket.socket()
            s.bind(('127.0.0.1', 0))
            s.listen(4)
            self.ports[mode] = s.getsockname()[1]
            threading.Thread(target=self.serve, args=(s, mode, context(self.tmp.name, leaf)), daemon=True).start()

    def serve(self, listener, mode, ctx):
        while True:
            conn, _ = listener.accept()
            conn.settimeout(TIMEOUT)
            try:
                self.log.append((mode, self.handle(conn, mode, ctx)))
            except Exception as e:  # the client's refusal is an expected outcome
                self.log.append((mode, f'error {type(e).__name__}: {e}'))
            finally:
                conn.close()

    def handle(self, sock, mode, ctx):
        inb, outb = ssl.MemoryBIO(), ssl.MemoryBIO()
        obj = ctx.wrap_bio(inb, outb, server_side=True)
        pump(sock, obj, inb, outb, obj.do_handshake)
        req = b''
        while b'\r\n\r\n' not in req:
            req += pump(sock, obj, inb, outb, lambda: obj.read(4096))
        obj.write(RESPONSE)
        out = outb.read()
        if mode == 'cut':
            sock.sendall(out[:-7])  # inside the last record, which holds the body's end
            return 'cut'
        sock.sendall(out)
        try:
            obj.unwrap()
        except ssl.SSLWantReadError:
            pass  # close_notify is out; the client's own is not awaited
        if outb.pending:
            sock.sendall(outb.read())
        return 'served'


def get(port, name='tls.test'):
    """Python's own client, trusting only the test root; the response or the error's name."""
    ctx = ssl.create_default_context(cadata=open(os.path.join(CERTS, 'ca.der'), 'rb').read())
    try:
        with socket.create_connection(('127.0.0.1', port), TIMEOUT) as raw:
            with ctx.wrap_socket(raw, server_hostname=name, suppress_ragged_eofs=False) as s:
                s.sendall(b'GET / HTTP/1.1\r\nHost: ' + name.encode() + b'\r\n\r\n')
                got = b''
                while True:
                    part = s.recv(4096)
                    if not part:
                        return got
                    got += part
    except (ssl.SSLError, OSError) as e:
        return type(e).__name__ + ': ' + str(e)


def selftest():
    srv = Server()
    p = srv.ports
    checks = [
        ('good', get(p['good']), lambda r: r == RESPONSE),
        ('wronghost', get(p['good'], 'other.test'), lambda r: "IP address mismatch" in str(r) or 'Hostname mismatch' in str(r)),
        ('expired', get(p['expired']), lambda r: 'certificate has expired' in str(r)),
        ('rogue', get(p['rogue']), lambda r: 'unable to get local issuer certificate' in str(r)),
        ('cut', get(p['cut']), lambda r: 'EOF' in str(r) or 'eof' in str(r)),
    ]
    bad = [(name, r) for name, r, ok in checks if not ok(r)]
    for name, r, _ in checks:
        print(f'{name}: {r!r}'[:200])
    if bad:
        sys.exit(f'selftest failed: {bad}')
    print('https server selftest ok')


if __name__ == '__main__':
    if sys.argv[1:] != ['--selftest']:
        sys.exit(__doc__)
    selftest()
