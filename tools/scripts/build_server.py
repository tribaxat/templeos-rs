"""The host-side remote-build fixture service of AD14 (#57, docs/AD14-Remote-Build.md): HTTPS
with the AD13 test PKI (tls/tests/certs), Python standard library plus the openssl and rustc
commands. It builds only the project's own way: rustc with the D15 flags on the uploaded files.

Usage: py -I tools/scripts/build_server.py --selftest

Each mode listens on its own loopback port and serves the protocol of klib/src/rbuild.rs over
keep-alive HTTP/1.1, every body with a Content-Length:
  POST   /v1/builds                     request text, then the files' bytes; 202 "job <id>"
  GET    /v1/builds/<job>               "state queued|running|succeeded|cancelled|failed <code>"
  GET    /v1/builds/<job>/result        signature hex, LF, then the signed manifest's bytes
  GET    /v1/builds/<job>/artifacts/<n> the output's raw bytes
  DELETE /v1/builds/<job>               cancels; "state cancelled" (or the terminal state)
Modes: good; large (as good, for the test's application over 64 KiB); badsig (the manifest signed by a second key); digest (App.ELF served with one byte
flipped); mismatch (the manifest names another request); cut (App.ELF cut halfway, then a TCP
close without close_notify); drip (App.ELF sent one byte a second, past the adapter's
deadline); slow (the job stays running until cancelled); deaf (as slow, but a cancel is never
answered: the adapter's cleanup stalls); rogue (the leaf signed by the untrusted root, so no request
ever arrives).
The signing key is a P-256 key made by openssl when the server starts, never stored in the
repository; `key_hex` is its public point, the service profile's pinned key. `toolchain()` is
the pinned toolchain line: rustc's release and the SHA-256 of `rustc -vV`.
Fixture only: the build is rustc on uploaded source with no sandbox, and `include_bytes!` or
`#[path]` could read host files into the artifact. It listens on loopback for the test's guest.
--selftest runs a good build, a cancel and a cut download with Python's own client.
"""
import hashlib
import http.client
import http.server
import os
import re
import shutil
import socket
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import https_server  # noqa: E402

SERVICE = 'fixture-builder'
TARGET = 'x86_64-unknown-none'
MODES = ['good', 'large', 'badsig', 'digest', 'mismatch', 'cut', 'drip', 'slow', 'deaf', 'rogue']
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
OPENSSL = shutil.which('openssl') or 'openssl'
# The DER prefix of a named-curve P-256 SubjectPublicKeyInfo; the 65-byte point follows it.
SPKI = bytes.fromhex('3059301306072a8648ce3d020106082a8648ce3d030107034200')
NAME = re.compile(r'[A-Za-z0-9_-][A-Za-z0-9_.-]{0,36}')
KEYS = ['rbuild', 'service', 'origin', 'request', 'toolchain', 'target', 'app', 'entry']


def toolchain():
    out = subprocess.run([RUSTC, '-vV'], capture_output=True, check=True).stdout
    release = re.search(rb'^release: (\S+)', out, re.M).group(1).decode()
    return f'rustc {release} {hashlib.sha256(out).hexdigest()}'


def openssl(*args, data=None):
    return subprocess.run([OPENSSL, *args], input=data, capture_output=True, check=True).stdout


def build(files, entry, app, version):
    """rustc on the snapshot in a fresh directory: (App.ELF, App.TXT) or None."""
    with tempfile.TemporaryDirectory() as d:
        for name, data in files.items():
            with open(os.path.join(d, name), 'wb') as f:
                f.write(data)
        cmd = [RUSTC, '--edition', '2024', '--target', TARGET, '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-o', os.path.join(d, 'App.ELF'), os.path.join(d, entry)]
        if subprocess.run(cmd, capture_output=True, timeout=120).returncode:
            return None
        elf = open(os.path.join(d, 'App.ELF'), 'rb').read()
    txt = f'name={app}\nabi=1\nversion={version}\nsize={len(elf)}\ncrc={zlib.crc32(elf):08x}\n'.encode()
    return elf, txt


def parse(body):
    """The request: (text, fields, files), or None when it is malformed or its files differ."""
    end = body.find(b'\n\n')
    if end < 0:
        return None
    text, rest = body[:end + 2], body[end + 2:]
    try:
        lines = text[:-2].decode('ascii').split('\n')
    except UnicodeDecodeError:
        return None
    pairs = [l.split(' ', 1) for l in lines]
    if any(len(p) != 2 for p in pairs) or [k for k, _ in pairs[:8]] != KEYS \
            or [p for p in pairs[-2:]] != [['output', 'App.ELF'], ['output', 'App.TXT']]:
        return None
    f = dict(pairs[:8])
    files, at = {}, 0
    for k, v in pairs[8:-2]:
        parts = v.split(' ')
        if k != 'file' or len(parts) != 3 or not NAME.fullmatch(parts[0]) or parts[0] in files \
                or not parts[1].isdigit():
            return None
        data = rest[at:at + int(parts[1])]
        at += int(parts[1])
        if hashlib.sha256(data).hexdigest() != parts[2]:
            return None
        files[parts[0]] = data
    app = f['app'].split(' ')
    if at != len(rest) or f['entry'] not in files or len(app) != 2 or not NAME.fullmatch(app[0]):
        return None
    return text, f, files


class Service:
    """All modes, one listening port each; `log` records (mode, event) in order."""

    def __init__(self, *, on_accept=None, after_poll=None):
        self.on_accept = on_accept
        self.after_poll = after_poll
        self.tmp = tempfile.TemporaryDirectory()
        self.log, self.jobs, self.ports = [], {}, {}
        self.lock = threading.Lock()
        self.tool = toolchain()
        self.keys = {}
        for k in ('sign', 'other'):
            path = os.path.join(self.tmp.name, k + '.pem')
            openssl('genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256', '-out', path)
            self.keys[k] = path
        spki = openssl('pkey', '-in', self.keys['sign'], '-pubout', '-outform', 'DER')
        assert spki.startswith(SPKI) and len(spki) == len(SPKI) + 65
        self.key_hex = spki[len(SPKI):].hex()
        for mode in MODES:
            ctx = https_server.context(self.tmp.name, 'rogue' if mode == 'rogue' else 'good')
            srv = Listener(('127.0.0.1', 0), Handler, ctx, self, mode)
            self.ports[mode] = srv.server_address[1]
            threading.Thread(target=srv.serve_forever, daemon=True).start()

    def note(self, mode, event):
        with self.lock:
            self.log.append((mode, event))

    def submit(self, mode, port, body):
        req = parse(body)
        if req is None:
            return None
        text, f, files = req
        with self.lock:
            job = f'job-{len(self.jobs) + 1}'
            self.jobs[job] = {'mode': mode, 'state': 'running', 'port': port, 'req': f,
                              'sha': hashlib.sha256(text).hexdigest()}
            if f['toolchain'] != self.tool or f['target'] != TARGET or f['service'] != SERVICE:
                self.jobs[job]['state'] = 'failed unsupported_toolchain'
        if self.jobs[job]['state'] == 'running' and mode not in ('slow', 'deaf'):
            threading.Thread(target=self.run, args=(job, files), daemon=True).start()
        return job

    def run(self, job, files):
        j = self.jobs[job]
        out = build(files, j['req']['entry'], *j['req']['app'].split(' '))
        with self.lock:
            if j['state'] != 'running':
                return  # cancelled meanwhile
            if out is None:
                j['state'] = 'failed build_failed'
                return
            j['out'] = dict(zip(('App.ELF', 'App.TXT'), out))
            j['state'] = 'succeeded'
            self.log.append((j['mode'], f'built {job}'))  # before any poll can see the state

    def result(self, job):
        """The signature line and the manifest of a succeeded job."""
        j, r = self.jobs[job], self.jobs[job]['req']
        request = r['request'][:-1] + ('0' if r['request'][-1] != '0' else '1') if j['mode'] == 'mismatch' \
            else r['request']
        m = (f'rbuild-result 1\nservice {SERVICE}\norigin https://tls.test:{j["port"]}\nrequest {request}\n'
             f'request_sha256 {j["sha"]}\njob {job}\ntoolchain {r["toolchain"]}\ntarget {r["target"]}\n'
             f'app {r["app"]}\n')
        m += ''.join(f'output {n} {len(d)} {hashlib.sha256(d).hexdigest()}\n' for n, d in j['out'].items())
        key = self.keys['other' if j['mode'] == 'badsig' else 'sign']
        sig = openssl('dgst', '-sha256', '-sign', key, data=m.encode())
        return sig.hex().encode() + b'\n' + m.encode()


class Listener(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, addr, handler, ctx, service, mode):
        self.ctx, self.service, self.mode = ctx, service, mode
        super().__init__(addr, handler)

    def get_request(self):
        sock, addr = super().get_request()
        if self.service.on_accept is not None:
            self.service.on_accept(self.mode)
        sock.settimeout(https_server.TIMEOUT)
        return self.ctx.wrap_socket(sock, server_side=True, do_handshake_on_connect=False), addr

    def service_actions(self):
        if self.service.after_poll is not None:
            self.service.after_poll(self.mode, self.socket)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *args):
        pass

    def handle(self):
        try:
            self.request.do_handshake()
        except (ssl.SSLError, OSError) as e:
            self.server.service.note(self.server.mode, f'handshake failed {type(e).__name__}')
            self.close_connection = True
            return
        try:
            super().handle()
        except (ssl.SSLError, OSError):
            pass  # the guest closed its end

    def reply(self, status, body, length=None):
        self.send_response(status)
        self.send_header('Content-Length', str(len(body) if length is None else length))
        self.end_headers()
        self.wfile.write(body)
        self.wfile.flush()

    def job(self):
        """(job, rest of the path) for a known job, else None after a 404."""
        m = re.fullmatch(r'/v1/builds/(job-\d+)(/.*)?', self.path)
        if not m or m.group(1) not in self.server.service.jobs:
            self.reply(404, b'')
            return None
        return m.group(1), m.group(2) or ''

    def do_POST(self):
        svc, mode = self.server.service, self.server.mode
        n = int(self.headers.get('Content-Length', '0'))
        body = self.rfile.read(n) if self.path == '/v1/builds' and n <= (4 << 20) else None
        job = svc.submit(mode, self.server.server_address[1], body) if body is not None else None
        svc.note(mode, f'submit {job}')
        if job is None:
            self.close_connection = True  # an unread body must not be taken for the next request
            self.reply(400, b'')
        else:
            self.reply(202, f'job {job}\n'.encode())

    def do_GET(self):
        svc, mode = self.server.service, self.server.mode
        found = self.job()
        if not found:
            return
        job, rest = found
        j = svc.jobs[job]
        if rest == '':
            self.reply(200, f'state {j["state"]}\n'.encode())
        elif rest == '/result' and j['state'] == 'succeeded':
            svc.note(mode, f'result {job}')
            self.reply(200, svc.result(job))
        elif rest.startswith('/artifacts/') and j['state'] == 'succeeded' and rest[11:] in j['out']:
            name, data = rest[11:], j['out'][rest[11:]]
            if mode == 'digest' and name == 'App.ELF':
                data = data[:-1] + bytes([data[-1] ^ 1])
            if mode == 'cut' and name == 'App.ELF':
                svc.note(mode, f'cut {name}')
                self.reply(200, data[:len(data) // 2], len(data))
                self.close_connection = True
                self.request.shutdown(socket.SHUT_RDWR)  # TCP close, no close_notify
                return
            if mode == 'drip' and name == 'App.ELF':
                svc.note(mode, f'drip {name}')
                self.send_response(200)
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                for i in range(len(data)):  # one TLS record a second, until the guest gives up
                    self.wfile.write(data[i:i + 1])
                    self.wfile.flush()
                    time.sleep(1)
                return
            svc.note(mode, f'artifact {name}')
            self.reply(200, data)
        else:
            self.reply(404, b'')

    def do_DELETE(self):
        svc, mode = self.server.service, self.server.mode
        found = self.job()
        if not found:
            return
        job, _ = found
        if mode == 'deaf':
            svc.note(mode, f'cancel unanswered {job}')
            time.sleep(https_server.TIMEOUT)  # the guest ends the adapter first
            self.close_connection = True
            return
        with svc.lock:
            j = svc.jobs[job]
            if j['state'] in ('queued', 'running'):
                j['state'] = 'cancelled'
        svc.note(mode, f'cancel {job}')
        self.reply(200, f'state {j["state"]}\n'.encode())


def selftest():
    """Python's own client: a good build verified with openssl, a cancel, a cut download."""
    svc = Service()
    src = os.path.join(HERE, '..', 'fixtures', 'ad14')
    files = {'main.rs': open(os.path.join(src, 'main.rs'), 'rb').read(),
             'tos.rs': open(os.path.join(HERE, '..', 'sdk', 'tos.rs'), 'rb').read()}
    ctx = ssl.create_default_context(cadata=open(os.path.join(https_server.CERTS, 'ca.der'), 'rb').read())

    class Conn(http.client.HTTPSConnection):
        def connect(self):
            raw = socket.create_connection((self.host, self.port), 60)
            self.sock = ctx.wrap_socket(raw, server_hostname='tls.test')

    def connect(mode):
        return Conn('127.0.0.1', svc.ports[mode])

    def call(c, method, path, body=None):
        c.request(method, path, body)
        r = c.getresponse()
        return r.status, r.read()

    def request(mode):
        text = (f'rbuild 1\nservice {SERVICE}\norigin https://tls.test:{svc.ports[mode]}\n'
                f'request {os.urandom(16).hex()}\ntoolchain {svc.tool}\ntarget {TARGET}\napp Remote 1\n'
                f'entry main.rs\n')
        text += ''.join(f'file {n} {len(d)} {hashlib.sha256(d).hexdigest()}\n' for n, d in sorted(files.items()))
        text += 'output App.ELF\noutput App.TXT\n\n'
        return text.encode(), text.encode() + b''.join(d for _, d in sorted(files.items()))

    bad = []
    c = connect('good')
    text, body = request('good')
    status, r = call(c, 'POST', '/v1/builds', body)
    job = r.decode().split()[1]
    while (state := call(c, 'GET', f'/v1/builds/{job}')[1]) == b'state running\n':
        pass
    if state != b'state succeeded\n':
        bad.append(f'good: {state}')
    else:
        sig, _, manifest = call(c, 'GET', f'/v1/builds/{job}/result')[1].partition(b'\n')
        pub = os.path.join(svc.tmp.name, 'pub.pem')
        openssl('pkey', '-in', svc.keys['sign'], '-pubout', '-out', pub)
        sigf = os.path.join(svc.tmp.name, 'sig.der')
        open(sigf, 'wb').write(bytes.fromhex(sig.decode()))
        openssl('dgst', '-sha256', '-verify', pub, '-signature', sigf, data=manifest)
        if f'request_sha256 {hashlib.sha256(text).hexdigest()}\n'.encode() not in manifest:
            bad.append('good: request digest')
        for line in manifest.decode().splitlines()[-2:]:
            _, name, size, digest = line.split(' ')
            data = call(c, 'GET', f'/v1/builds/{job}/artifacts/{name}')[1]
            if len(data) != int(size) or hashlib.sha256(data).hexdigest() != digest:
                bad.append(f'good: {name}')
    c = connect('slow')
    job = call(c, 'POST', '/v1/builds', request('slow')[1])[1].decode().split()[1]
    if call(c, 'DELETE', f'/v1/builds/{job}')[1] != b'state cancelled\n':
        bad.append('slow: not cancelled')
    c = connect('cut')
    job = call(c, 'POST', '/v1/builds', request('cut')[1])[1].decode().split()[1]
    while call(c, 'GET', f'/v1/builds/{job}')[1] == b'state running\n':
        pass
    try:
        call(c, 'GET', f'/v1/builds/{job}/artifacts/App.ELF')
        bad.append('cut: complete')
    except (http.client.IncompleteRead, ssl.SSLError, OSError):
        pass
    print('log:', svc.log)
    if bad:
        sys.exit(f'selftest failed: {bad}')
    print('build server selftest ok')


if __name__ == '__main__':
    if sys.argv[1:] != ['--selftest']:
        sys.exit(__doc__)
    selftest()
