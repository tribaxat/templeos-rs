"""A loopback browser callback for the current Eve guest, never a token endpoint.

The companion sees a public PKCE challenge and the one-time callback. The verifier,
account tokens, prompt and response never go through the live companion.
"""
from contextlib import contextmanager
import hashlib
import hmac
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import re
import secrets
import socket
import ssl
import subprocess
import tempfile
import threading
import time
from urllib.parse import parse_qsl, urlencode, urlsplit

LOOP = '127.0.0.1'
SCOPE = 'openid profile email offline_access resource.invoke chatgpt.tokens.use.direct'
AGENT = 'TempleOS Eve'


def fields(text):
    pairs = parse_qsl(text, keep_blank_values=True, strict_parsing=True, max_num_fields=20, errors='strict')
    if len(dict(pairs)) != len(pairs):
        raise ValueError('duplicate field')
    return dict(pairs)


def endpoints(live):
    return ('https://auth.openai.com', 'https://api.openai.com/v1') if live else (
        'https://auth.eve.test', 'https://api.eve.test/v1')


def authorization(body, redirect, live):
    data = fields(body.decode('ascii'))
    issuer, resource = endpoints(live)
    fixed = dict(client_id='dynamic_agent_client', agent_name_hint=AGENT,
                 response_type='code', redirect_uri=redirect, resource=resource,
                 scope=SCOPE, code_challenge_method='S256')
    if data.keys() != fixed.keys() | {'state', 'nonce', 'code_challenge', 'ext_agent_host_id'}:
        raise ValueError('unexpected fields')
    if any(data[k] != v for k, v in fixed.items()):
        raise ValueError('unexpected OAuth configuration')
    if not re.fullmatch(r'urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}',
                        data['ext_agent_host_id']):
        raise ValueError('invalid host ID')
    if not all(re.fullmatch(r'[A-Za-z0-9_-]{43}', data[k]) for k in ('state', 'nonce', 'code_challenge')):
        raise ValueError('invalid challenge')
    return data, issuer + '/api/accounts/authorize?' + urlencode(data)


def callback(query, state, live):
    data = fields(query)
    if not hmac.compare_digest(data.get('state', '').encode(), state.encode()):
        raise ValueError('wrong state')
    if data.get('iss', endpoints(live)[0]) != endpoints(live)[0]:
        raise ValueError('unexpected issuer')
    if 'error' in data:
        return dict(state=state, error='access_denied')
    if not 0 < len(data.get('code', '')) <= 4096 or not re.fullmatch(r'[\w.-]{1,256}', data.get('client_id', ''), re.ASCII):
        raise ValueError('incomplete callback')
    if data['client_id'] == 'dynamic_agent_client':
        raise ValueError('missing issued ID')
    return {k: data[k] for k in ('state', 'client_id', 'code')}


def page(heading, message, csrf=''):
    actions = ''
    if csrf:
        actions = f'''<form method="post" action="/continue">
        <input type="hidden" name="csrf" value="{csrf}">
        <button type="submit">Continue with ChatGPT</button>
        <button type="submit" formaction="/cancel">Cancel test</button></form>'''
    return f"""<!doctype html><html lang="en"><meta charset="utf-8">
    <meta name="viewport" content="width=device-width,initial-scale=1">
    <title>TempleOS Eve · ChatGPT sign-in</title>
    <style>*{{box-sizing:border-box}}body{{margin:0;background:#edf3fa;color:#15304a;font:16px/1.55 system-ui}}
    main{{max-width:32rem;margin:12vh auto;background:white;padding:32px;border-radius:16px;box-shadow:0 8px 36px #193e6012}}
    small{{font-size:12px;color:#205f9c;font-weight:650;letter-spacing:1px}}h1{{font-size:25px;line-height:1.2}}
    p{{color:#425973}}button{{border:0;background:#172c42;font:inherit;padding:12px 20px;color:white;cursor:pointer;
    width:100%;border-radius:9px;font-weight:600}}button+button{{background:white;color:#40566a;margin-top:6px}}
    button:focus-visible{{outline:3px solid #0b87db;outline-offset:2px}}</style>
    <main><small>TEMPLEOS &nbsp; / &nbsp; EVE</small><h1>{heading}</h1>
    <p>{message}</p>{actions}</main></html>""".encode()


class Loopback(HTTPServer):
    """One browser, one callback. Do not include HTTP request lines in errors."""
    allow_reuse_address = False

    def handle_error(self, request, client_address):
        pass


class Browser(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def setup(self):
        self.request.settimeout(5)
        super().setup()

    def respond(self, status, body=b'', location=None):
        self.send_response(status)
        self.send_header('Cache-Control', 'no-store')
        # Navigation POSTs need an Origin for the same-site consent check.
        # Never forward a callback URL or refer the browser across origins.
        self.send_header('Referrer-Policy', 'same-origin' if self.path == '/' else 'no-referrer')
        self.send_header('X-Content-Type-Options', 'nosniff')
        self.send_header('Content-Security-Policy', "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'")
        if location:
            self.send_header('Location', location)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        if body:
            self.wfile.write(body)

    def send_error(self, code, *args):
        self.respond(code)

    def checked(self):
        return self.headers.get_all('Host') == [self.server.authority] and not self.server.expired()

    def do_GET(self):
        s = self.server
        if not self.checked():
            return self.respond(403)
        if self.path == '/':
            if s.started:
                return self.respond(409, page('Already started', 'Finish in the tab where you began.'))
            return self.respond(200, page('Check a single reply in Eve',
                'Sign in on OpenAI’s site and allow plan usage for TempleOS Eve. '
                'Eve will ask GPT-6.2 Sol to reply EVE_OK once, then sign out. '
                'This uses your plan allowance or eligible credits under your current settings. '
                'No files or API keys are sent. The app registration may remain in ChatGPT settings.', s.csrf))
        if self.path.startswith('/auth/callback?') and s.started and s.result is None:
            try:
                result = callback(urlsplit(self.path).query, s.fields['state'], s.live)
            except (ValueError, UnicodeError):
                return self.respond(400, page('Sign-in could not be matched', 'Return to the original sign-in window.'))
            s.result = result
            # Clear the callback from the address bar. Only the guest can
            # verify identity or report completion of the actual request.
            return self.respond(303, location='/auth/complete')
        if self.path == '/auth/complete' and s.result is not None:
            denied = 'error' in s.result
            self.respond(200, page('Sign-in cancelled' if denied else 'Approval returned to Eve',
                'You can close this tab. Return to Eve for the result.'))
            s.complete = True
            return
        self.respond(404)

    def do_POST(self):
        s = self.server
        if (not self.checked() or self.headers.get_all('Origin') != ['http://' + s.authority]
                or self.path not in ('/continue', '/cancel') or s.started or s.result is not None):
            return self.respond(403)
        try:
            length = int(self.headers.get('Content-Length', '0'))
            if not 0 < length <= 256 or fields(self.rfile.read(length).decode('ascii')) != {'csrf': s.csrf}:
                return self.respond(403)
        except (UnicodeError, ValueError):
            return self.respond(400)
        s.started = True
        if self.path == '/cancel':
            s.result = dict(state=s.fields['state'], error='access_denied')
            return self.respond(303, location='/auth/complete')
        self.respond(303, location=s.authorize)


def certificate(folder, live):
    """Fresh certificate for the local channel. Never install it in any trust store."""
    hosts = 'DNS:callback.eve.test'
    if not live:
        hosts += ',DNS:auth.eve.test,DNS:api.eve.test'
    def run(*args):
        subprocess.run(['openssl', *args], cwd=folder, check=True, timeout=15,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    run('req', '-new', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
        '-noenc', '-keyout', 'local.key', '-out', 'local.pem', '-subj', '/CN=Eve callback',
        '-days', '1', '-not_before', time.strftime('%Y%m%d%H%M%SZ', time.gmtime(time.time()-86400)),
        '-addext', 'basicConstraints=critical,CA:FALSE', '-addext', 'subjectAltName=' + hosts)
    run('x509', '-in', 'local.pem', '-outform', 'DER', '-out', 'local.der')
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(folder / 'local.pem', folder / 'local.key')
    return ctx


def request(conn):
    with conn.makefile('rb') as stream:
        first = stream.readline(256).decode('ascii').rstrip().split()
        if len(first) != 3 or first[2] != 'HTTP/1.1':
            raise ValueError('bad request')
        headers = {}
        for _ in range(18):
            line = stream.readline(4096)
            if line == b'\r\n':
                break
            k, v = line.decode('ascii').strip().split(':', 1)
            if k.lower() in headers:
                raise ValueError('duplicate header')
            headers[k.lower()] = v.strip()
        else:
            raise ValueError('too many headers')
        length = int(headers.get('content-length', '0'))
        if not 0 <= length <= 8192:
            raise ValueError('too large')
        body = stream.read(length)
        if len(body) != length:
            raise ValueError('cut body')
        return first[0], first[1], headers, body


def response(data, status=200):
    body = json.dumps(data, separators=(',', ':')).encode() if data is not None else b''
    return (f'HTTP/1.1 {status} Reply\r\nConnection: close\r\nContent-Type: application/json\r\n'
            f'Content-Length: {len(body)}\r\n\r\n').encode() + body


class Companion:
    def __init__(self, mode, folder, record, root, browser, listener):
        self.mode, self.live = mode, mode == 'live'
        self.record, self.root = record, root
        self.ctx = certificate(folder, self.live)
        self.ca = folder / 'local.der'
        self.stop = threading.Event()
        self.listener = listener
        self.port = listener.getsockname()[1]
        self.browser = browser
        self.redirect = browser.server_port
        browser.authority = f'{LOOP}:{self.redirect}'
        browser.live = self.live
        browser.timeout = 0.25
        browser.csrf = secrets.token_urlsafe()
        browser.result = None
        browser.started = browser.complete = False
        self.used = self.failed = False
        if not self.live:
            from fixture import Provider
            self.fixture = Provider(mode, folder)

    def approve(self, body):
        s = self.browser
        s.fields, s.authorize = authorization(body, 'http://' + s.authority + '/auth/callback', self.live)
        serial = self.root / self.record['run'] / 'serial.log'
        marker = b'proc 1: siwc fingerprint ' + hashlib.sha256(body).hexdigest().encode()
        if self.used or marker not in serial.read_bytes().splitlines():
            raise ValueError('not the pending guest')
        self.used = True
        start = time.monotonic()
        s.expired = lambda: self.stop.is_set() or time.monotonic()-start > (560 if self.live else 25)
        if self.live:
            print('Browser ready at http://' + s.authority + '/', flush=True)
        else:
            threading.Thread(target=self.fixture.consent, args=(s,), daemon=True).start()
        while not s.expired() and not s.complete:
            s.handle_request()
            if s.result is not None and not s.complete:
                # Some browsers complete a callback without loading the final page.
                if not hasattr(s, 'received'):
                    s.received = time.monotonic()
                if time.monotonic()-s.received > 2:
                    break
        if not s.result or s.expired():
            return response({}, 408)
        return response(s.result)

    def handle(self, conn):
        method, path, headers, body = request(conn)
        if (method == 'POST' and path == '/start' and headers.get('host') == 'callback.eve.test'
                and 'authorization' not in headers):
            return self.approve(body)
        if self.live:
            raise ValueError('unexpected live route')
        return self.fixture.handle(method, path, headers, body)

    def serve(self):
        while not self.stop.is_set():
            try:
                conn, _ = self.listener.accept()
            except TimeoutError:
                continue
            except OSError:
                break
            negotiated = False
            try:
                with conn:
                    conn.settimeout(120)
                    with self.ctx.wrap_socket(conn, server_side=True) as secured:
                        negotiated = True
                        payload = self.handle(secured)
                        secured.sendall(payload)
                        secured.settimeout(1)
                        try:
                            secured.unwrap().close()
                        except OSError:
                            pass
            except (ValueError, OSError, KeyError, AssertionError) as exc:
                # The restricted QEMU chardev reconnects eagerly, even when
                # the guest has finished. Its idle socket resets at VM exit.
                if not self.live and not negotiated and isinstance(exc, (ConnectionResetError, ssl.SSLEOFError)):
                    continue
                if not self.stop.is_set():
                    self.failed = True
                    print('Local channel stopped:', type(exc).__name__, flush=True)
            if self.live and self.used:
                # The listener has no role in login completion, inference or revocation.
                self.browser.server_close()
                self.listener.close()
                return

    def verify(self, steps):
        if self.failed:
            raise SystemExit('Companion failed')
        if self.mode in ('offline','live'):
            verify_success(steps, self.live)
        if not self.live:
            self.fixture.verify(steps)
            self.fixture.check_artifacts(self.root / self.record['run'])
        print('Passed:', self.mode, flush=True)


def verify_success(steps, live):
    expected = ['start', 'issuer verified', 'key set received', 'ready', 'waiting',
                'callback matched', 'identity verified', 'plan authorized']
    if not live:
        expected.append('synthetic refresh rotated')
    expected += ['dispatch once', 'completed EVE_OK', 'local session cleared',
                 'revocation confirmed', 'finished']
    if steps != expected:
        raise SystemExit('Expected exactly one complete sign-in, reply and sign-out')


@contextmanager
def serve(mode, record, root):
    with tempfile.TemporaryDirectory(prefix='eve-siwc-') as tmp, socket.socket() as listener, \
            Loopback((LOOP, 0), Browser) as browser:
        listener.bind((LOOP, 0))
        listener.listen(2)
        listener.settimeout(0.25)
        channel = Companion(mode, Path(tmp), record, root, browser, listener)
        thread = threading.Thread(target=channel.serve, daemon=True)
        thread.start()
        try:
            yield channel
        finally:
            channel.stop.set()
            thread.join(timeout=3)
