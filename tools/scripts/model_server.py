"""The host-side model fixture server of AD14 (#56, docs/AD14-Model.md): a stand-in for Anthropic's
Messages API (POST /v1/messages, streamed server-sent events) over HTTPS with the test PKI of
tls/tests/certs, reusing https_server.py's TLS plumbing. Python standard library only.

Usage: py -I tools/scripts/model_server.py --selftest
Each mode listens on its own loopback port and first checks the request (method, path, x-api-key
equal to KEY, anthropic-version, content-type, a JSON body with "stream": true, a model and a user
message); a request that fails a check gets 400 invalid_request_error naming the check.
  good      200, chunked in 5-byte chunks: thinking block, ping, an unknown event, text with
            multi-byte characters, end_turn, message_stop, close_notify
  auth      401 authentication_error (Content-Length)
  overload  529 overloaded_error (chunked)
  midstream 200, text, then an error event (overloaded_error)
  drop      200, text, then a TCP close without close_notify (a cut connection)
  early     200, text, then close_notify before message_stop and before the last chunk
  garbage   200, an event whose data is not JSON
  slow      200, up to 400 text deltas 50 ms apart, for a client that cancels; the log records
            "cancelled" when the client goes away before the end, "completed" otherwise
  silent    reads the request, then sends nothing until the client goes away ("silent") or
            TIMEOUT passes ("timeout")
  agent     (only with a script, AD15's test) 200 with the text the script returns for the request,
            or 200, part of a reply and a TCP close when it returns None, or for ('late', text)
            the text one line every 0.25 s, logging "cancelled" when the client goes away
The guest reaches 127.0.0.1 as 10.0.2.2 through QEMU's user network. The server never logs the
x-api-key it receives, only whether it matched. --selftest checks every mode with a small client.
"""
import json
import os
import socket
import ssl
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory
import https_server  # noqa: E402

# A fixture credential, not a real one: the QEMU test stores it on drive C and checks that it
# reaches the server and never the serial log.
KEY = 'sk-fixture-ad14-0f3c9a27d1e84b56'
# The anthropic-version the adapter sends (klib::model::anthropic::VERSION), from the API's
# versioning page (platform.claude.com/docs/en/api/versioning); keep the two equal.
VERSION = '2026-10-21'
TEXT = 'Hello é\U0001f600 from the fixture.\n'
MODES = ['good', 'auth', 'overload', 'midstream', 'drop', 'early', 'garbage', 'slow', 'silent']


def sse(obj):
    return f'event: {obj["type"]}\ndata: {json.dumps(obj)}\n\n'.encode()


def text_events(text, parts=3):
    step = max(1, len(text) // parts)
    return [sse({'type': 'content_block_delta', 'index': 1, 'delta': {'type': 'text_delta', 'text': text[i:i + step]}})
            for i in range(0, len(text), step)]


START = [sse({'type': 'message_start', 'message': {'id': 'msg_fixture', 'type': 'message', 'role': 'assistant',
                                                    'content': [], 'usage': {'input_tokens': 3, 'output_tokens': 1}}}),
         sse({'type': 'content_block_start', 'index': 0, 'content_block': {'type': 'thinking', 'thinking': '',
                                                                           'signature': ''}}),
         sse({'type': 'content_block_delta', 'index': 0, 'delta': {'type': 'signature_delta', 'signature': 'c2ln'}}),
         sse({'type': 'content_block_stop', 'index': 0}),
         b': keep-alive comment\n\n',
         sse({'type': 'ping'}),
         sse({'type': 'content_block_start', 'index': 1, 'content_block': {'type': 'text', 'text': ''}})]
END = [sse({'type': 'content_block_stop', 'index': 1}),
       sse({'type': 'a_future_event', 'n': [1, 2.5]}),
       sse({'type': 'message_delta', 'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
            'usage': {'output_tokens': 9}}),
       sse({'type': 'message_stop'})]
OVERLOAD = {'type': 'error', 'error': {'type': 'overloaded_error', 'message': 'Overloaded'}}
STREAM_HEAD = (b'HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\n'
               b'transfer-encoding: chunked\r\nrequest-id: req_fixture\r\n\r\n')


def chunk(data, size=5):
    return b''.join(b'%x\r\n%s\r\n' % (len(data[i:i + size]), data[i:i + size]) for i in range(0, len(data), size))


def error_response(status, reason, kind, message, chunked=False):
    body = json.dumps({'type': 'error', 'error': {'type': kind, 'message': message},
                       'request_id': 'req_fixture'}).encode()
    if chunked:
        return (b'HTTP/1.1 %d %s\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n'
                % (status, reason) + chunk(body, 17) + b'0\r\n\r\n')
    return (b'HTTP/1.1 %d %s\r\ncontent-type: application/json\r\ncontent-length: %d\r\n\r\n'
            % (status, reason, len(body)) + body)


def check(head, body):
    """The first failed check of the request, or None."""
    lines = head.decode('latin-1').split('\r\n')
    if lines[0] != 'POST /v1/messages HTTP/1.1':
        return 'request line'
    h = {}
    for line in lines[1:]:
        name, _, value = line.partition(':')
        h[name.strip().lower()] = value.strip()
    if h.get('x-api-key') != KEY:
        return 'x-api-key'
    if h.get('anthropic-version') != VERSION:
        return 'anthropic-version'
    if h.get('content-type') != 'application/json':
        return 'content-type'
    try:
        req = json.loads(body)
    except ValueError:
        return 'json body'
    msgs = req.get('messages')
    if req.get('stream') is not True or not req.get('model') or not isinstance(req.get('max_tokens'), int):
        return 'stream, model or max_tokens'
    if not msgs or msgs[0].get('role') != 'user' or not isinstance(msgs[0].get('content'), str):
        return 'messages'
    return None


def bounded_request(read):
    """One fixed-length AD24 request. No chunking, folding or pipelining."""
    data = bytearray()
    while b'\r\n\r\n' not in data:
        if len(data) >= 8192:
            raise ValueError('oversized headers')
        part = read(min(4096, 8192 - len(data)))
        if not part:
            raise ValueError('missing or oversized headers')
        data.extend(part)
    head, _, body = bytes(data).partition(b'\r\n\r\n')
    if len(head) + 4 > 8192:
        raise ValueError('oversized headers')
    length = None
    for line in head.split(b'\r\n')[1:]:
        name, sep, value = line.partition(b':')
        if not sep or not name.replace(b'-', b'').isalnum() or b'\r' in value or b'\n' in value:
            raise ValueError('invalid header')
        if name.lower() == b'transfer-encoding':
            raise ValueError('unsupported transfer encoding')
        if name.lower() == b'content-length':
            value = value.strip(b' \t')
            if length is not None or not value.isdigit() or len(value) > 6:
                raise ValueError('invalid length')
            length = int(value)
    if not length or length > 128 * 1024:
        raise ValueError('missing or oversized body')
    payload = bytearray(body)
    while len(payload) < length:
        part = read(min(4096, length - len(payload)))
        if not part:
            raise ValueError('short body')
        payload.extend(part)
    if len(payload) != length:
        raise ValueError('trailing body')
    return head, bytes(payload)


class Server:
    """One listening socket per mode, each served by a thread; `log` records (mode, outcome)."""

    def __init__(self, script=None, agent_port=0):
        """`agent_port` fixes the `agent` mode's port, for a guest whose Agent.CFG outlives this server."""
        self.script = script
        self.tmp = https_server.tempfile.TemporaryDirectory()
        self.ctx = https_server.context(self.tmp.name, 'good')
        self.log = []
        self.ports = {}
        for mode in MODES + (['agent'] if script else []):
            s = socket.socket()
            s.bind(('127.0.0.1', agent_port if mode == 'agent' else 0))
            s.listen(4)
            self.ports[mode] = s.getsockname()[1]
            threading.Thread(target=self.serve, args=(s, mode), daemon=True).start()

    def serve(self, listener, mode):
        while True:
            conn, _ = listener.accept()
            conn.settimeout(https_server.TIMEOUT)
            try:
                self.log.append((mode, self.handle(conn, mode)))
            except Exception as e:  # a client that goes away is an expected outcome
                self.log.append((mode, f'error {type(e).__name__}'))
            finally:
                conn.close()

    def handle(self, sock, mode, *, strict=False):
        inb, outb = ssl.MemoryBIO(), ssl.MemoryBIO()
        obj = self.ctx.wrap_bio(inb, outb, server_side=True)
        pump = https_server.pump

        def read(size=4096):
            return pump(sock, obj, inb, outb, lambda: obj.read(size))

        if strict:
            # guestfwd reconnects while the guest is building. Bound idle time by
            # the socket timeout, then cover the first TLS byte through the body.
            import select
            if not select.select([sock], [], [], sock.gettimeout())[0]:
                raise ValueError('idle connection')
            deadline = time.monotonic() + 30
            timer = threading.Timer(30, sock.shutdown, (socket.SHUT_RDWR,))
            timer.start()
            try:
                pump(sock, obj, inb, outb, obj.do_handshake)
                head, body = bounded_request(read)
                if time.monotonic() >= deadline:
                    raise ValueError('request deadline expired')
                if obj.pending() or inb.pending:
                    raise ValueError('trailing request data')
            finally:
                timer.cancel()
        else:
            pump(sock, obj, inb, outb, obj.do_handshake)
            req = b''
            while b'\r\n\r\n' not in req:
                req += read()
            head, _, body = req.partition(b'\r\n\r\n')
            length = next((int(l.split(b':', 1)[1]) for l in head.split(b'\r\n')
                           if l.lower().startswith(b'content-length:')), 0)
            while len(body) < length:
                body += read()

        def send(data):
            obj.write(data)
            sock.sendall(outb.read())

        def close_notify():
            try:
                obj.unwrap()
            except ssl.SSLWantReadError:
                pass  # close_notify is out; the client's own is not awaited
            if outb.pending:
                sock.sendall(outb.read())

        bad = check(head, body)
        if bad:
            send(error_response(400, b'Bad Request', 'invalid_request_error', f'fixture check failed: {bad}'))
            close_notify()
            return f'rejected {bad}'
        if mode == 'agent':
            text, note = self.script(json.loads(body))
            if text is None:
                send(STREAM_HEAD + chunk(b''.join(START + text_events('cut short '))))
                return f'dropped {note}'
            if isinstance(text, tuple):  # ('late', text): one line every 0.25 s, for a cancel
                send(STREAM_HEAD + chunk(b''.join(START)))
                lines = text[1].splitlines(keepends=True)
                try:
                    for i, line in enumerate(lines):
                        time.sleep(0.25)
                        send(chunk(text_events(line, 1)[0], 4096))
                except OSError:
                    return f'cancelled {note} at line {i} of {len(lines)}'
                send(chunk(b''.join(END), 4096) + b'0\r\n\r\n')
                close_notify()
                return f'served late {note}'
            send(STREAM_HEAD + chunk(b''.join(START + text_events(text, 4) + END), 512) + b'0\r\n\r\n')
            close_notify()
            return f'served {note}'
        if mode == 'auth':
            send(error_response(401, b'Unauthorized', 'authentication_error', 'invalid x-api-key'))
        elif mode == 'overload':
            send(error_response(529, b'Overloaded', 'overloaded_error', 'Overloaded', chunked=True))
        elif mode == 'good':
            send(STREAM_HEAD + chunk(b''.join(START + text_events(TEXT) + END)) + b'0\r\n\r\n')
        elif mode == 'midstream':
            send(STREAM_HEAD + chunk(b''.join(START + text_events('partial ') + [sse(OVERLOAD)])) + b'0\r\n\r\n')
        elif mode == 'drop':
            send(STREAM_HEAD + chunk(b''.join(START + text_events('cut short '))))
            return 'dropped'  # the TCP close without close_notify follows
        elif mode == 'early':
            send(STREAM_HEAD + chunk(b''.join(START + text_events('ends early '))))
        elif mode == 'garbage':
            send(STREAM_HEAD + chunk(b''.join(START) + b'data: {not json}\n\n') + b'0\r\n\r\n')
        elif mode == 'silent':
            try:
                sock.recv(1)  # the client's close or reset ends the wait
            except socket.timeout:
                return 'timeout'
            except OSError:
                pass
            return 'silent'
        elif mode == 'slow':
            send(STREAM_HEAD + chunk(b''.join(START)))
            try:
                for i in range(400):
                    send(chunk(text_events(f'tick {i} ', 1)[0], 4096))
                    time.sleep(0.05)
            except OSError:
                return 'cancelled'
            send(chunk(b''.join(END), 4096) + b'0\r\n\r\n')
            close_notify()
            return 'completed'
        close_notify()
        return 'served'


def get(port, key=KEY, cancel_after=None, timeout=https_server.TIMEOUT):
    """A small client trusting only the test root: (status, events or error text, end)."""
    ctx = ssl.create_default_context(cadata=open(os.path.join(https_server.CERTS, 'ca.der'), 'rb').read())
    body = json.dumps({'model': 'fixture', 'max_tokens': 64, 'stream': True,
                       'messages': [{'role': 'user', 'content': 'hi'}]}).encode()
    req = (b'POST /v1/messages HTTP/1.1\r\nHost: tls.test\r\nx-api-key: ' + key.encode() +
           b'\r\nanthropic-version: ' + VERSION.encode() + b'\r\ncontent-type: application/json\r\n'
           b'content-length: %d\r\nconnection: close\r\n\r\n' % len(body) + body)
    got = b''
    try:
        with socket.create_connection(('127.0.0.1', port), timeout) as raw:
            with ctx.wrap_socket(raw, server_hostname='tls.test', suppress_ragged_eofs=False) as s:
                s.sendall(req)
                while True:
                    part = s.recv(4096)
                    if not part:
                        return dechunk(got), 'eof'
                    got += part
                    if cancel_after is not None and got.count(b'text_delta') >= cancel_after:
                        return dechunk(got), 'cancelled'
    except (ssl.SSLError, OSError) as e:
        return dechunk(got), type(e).__name__


def dechunk(r):
    """`r` with its chunked body decoded, as far as it goes."""
    head, _, rest = r.partition(b'\r\n\r\n')
    if b'transfer-encoding: chunked' not in head:
        return r
    out = b''
    while b'\r\n' in rest:
        size, _, rest = rest.partition(b'\r\n')
        n = int(size, 16)
        out, rest = out + rest[:n], rest[n + 2:]
        if n == 0:
            break
    return head + b'\r\n\r\n' + out


def selftest():
    srv = Server()
    p = srv.ports
    checks = [
        ('good', get(p['good']), lambda r: r[1] == 'eof' and b'message_stop' in r[0]),
        ('badkey', get(p['good'], key='sk-wrong'), lambda r: b'x-api-key' in r[0] and b' 400 ' in r[0]),
        ('auth', get(p['auth']), lambda r: b' 401 ' in r[0]),
        ('overload', get(p['overload']), lambda r: b' 529 ' in r[0] and b'overloaded_error' in r[0]),
        ('midstream', get(p['midstream']), lambda r: b'"type": "error"' in r[0]),
        ('drop', get(p['drop']), lambda r: r[1] != 'eof' and b'message_stop' not in r[0]),
        ('early', get(p['early']), lambda r: r[1] == 'eof' and b'message_stop' not in r[0]),
        ('garbage', get(p['garbage']), lambda r: b'{not json}' in r[0]),
        ('slow', get(p['slow'], cancel_after=3), lambda r: r[1] == 'cancelled'),
        ('silent', get(p['silent'], timeout=2), lambda r: r[1] in ('TimeoutError', 'timeout') and not r[0]),
    ]
    time.sleep(1)  # the slow server notices the cancel at its next write
    bad = [name for name, r, ok in checks if not ok(r)]
    for name, r, _ in checks:
        print(f'{name}: {r[1]} {r[0][:90]!r}')
    print('server:', srv.log)
    if ('silent', 'silent') not in srv.log:
        bad.append('silent did not see the close')
    if ('slow', 'cancelled') not in srv.log:
        bad.append('slow not cancelled')
    if any(KEY in str(entry) for entry in srv.log):
        bad.append('the key reached the log')
    if bad:
        sys.exit(f'selftest failed: {bad}')
    print('model server selftest ok')


if __name__ == '__main__':
    if sys.argv[1:] != ['--selftest']:
        sys.exit(__doc__)
    selftest()
