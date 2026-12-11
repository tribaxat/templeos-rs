"""The AD19 update server of test_ad19_update.py (U6, docs/AD19-Update.md "Signature and key"): serves a
candidate's files over plain TCP on the host's loopback, which a QEMU user network with restrict=off shows
the guest as 10.0.2.2. The transport is not trusted; the signature and the digests are.

Protocol: the client sends one name and a line feed; the server answers with the file's bytes and closes.
The name `plan` answers with the fixture's plan (Server.plan), one word the supervisor fixture
tools/fixtures/ad19/sup.rs acts on. An unknown name is answered with nothing. `log` records each request.

Usage (self-check): py -I tools/scripts/update_server.py
"""
import os
import socket
import threading

TIMEOUT = 60


class Server:
    """Serves `files` (a dict of name to path) from a listening thread; `port` is where."""

    def __init__(self, files):
        self.files = files
        self.plan = 'check'
        self.log = []
        s = socket.socket()
        s.bind(('127.0.0.1', 0))
        s.listen(4)
        self.port = s.getsockname()[1]
        threading.Thread(target=self.serve, args=(s,), daemon=True).start()

    def serve(self, listener):
        while True:
            conn, _ = listener.accept()
            conn.settimeout(TIMEOUT)
            try:
                self.log.append(self.handle(conn))
            except OSError as e:
                self.log.append(f'error {type(e).__name__}: {e}')
            finally:
                conn.close()

    def handle(self, conn):
        req = b''
        while b'\n' not in req and len(req) < 128:
            b = conn.recv(128)
            if not b:
                break
            req += b
        name = req.split(b'\n')[0].decode('ascii', 'replace')
        if name == 'plan':
            data = self.plan.encode()
        elif name in self.files:
            with open(self.files[name], 'rb') as f:
                data = f.read()
        else:
            data = b''
        conn.sendall(data)
        return f'{name} {len(data)}'


def selftest():
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, 'X.BIN')
        with open(path, 'wb') as f:
            f.write(bytes(range(256)) * 300)
        srv = Server({'X.BIN': path})
        srv.plan = 'good'
        for name, want in (('X.BIN', bytes(range(256)) * 300), ('plan', b'good'), ('nothing', b'')):
            with socket.create_connection(('127.0.0.1', srv.port)) as c:
                c.sendall(name.encode() + b'\n')
                got = b''
                while b := c.recv(65536):
                    got += b
            assert got == want, name
    print('update_server selftest: ok')


if __name__ == '__main__':
    selftest()
