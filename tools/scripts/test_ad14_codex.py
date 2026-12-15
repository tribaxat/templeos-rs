"""#540. Offline host checks and WHPX through the normal AD15 Agent.CFG client.
--host skips QEMU. --probe PATH also runs native Codex against a local fake provider.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import codex_bridge as cb  # noqa: E402
import claude_bridge as wire  # noqa: E402
import test_ad15_agent as agent  # noqa: E402

FAKE = str(HERE / 'codex_standin.py')


def check(ok, what):
    if not ok:
        raise SystemExit('FAIL: ' + what)


def host(root, other, token, ca):
    out = []
    os.environ['OPENAI_API_KEY'] = 'fake-key'
    os.environ['CODEX_API_KEY'] = 'fake-key'
    b = cb.Bridge(str(root), port=0, cli=FAKE, deadline=2, out=out.append).start()

    def ask(text, key=token, cert=ca, model=cb.MODEL, cancel=None):
        req = wire.http(key, json.dumps(dict(model=model, stream=True, max_tokens=64,
                                             messages=[dict(role='user', content=text)])).encode())
        n = len(b.log)
        r, _ = wire.client(b.port, key, cert, req=req, cancel_after=cancel)
        end = time.monotonic() + 6
        while len(b.log) == n and time.monotonic() < end:
            time.sleep(.02)
        check(len(b.log) == n + 1, 'handler did not stop')
        check(all(v not in r.decode() + str(out) for v in
                  (token, 'secret-account', 'private-thread', 'secret-stderr', 'private-prompt')), 'leak')
        return r

    try:
        check(ask('bad', '0' * 64).startswith(b'HTTP/1.1 401'), 'token')
        check(not ask('bad', cert=bytes.fromhex((other / 'guest/Bridge.CA').read_text())) and
              b.log[-1] == 'handshake failed', 'pin')
        check(ask('bad', model='claude-opus-5-5').startswith(b'HTTP/1.1 400'), 'model')
        for mode in ('version', 'api', 'mcp', 'hooks', 'skills', 'instructions', 'env', 'model', 'effort', 'tier', 'speed'):
            (root / 'mode').write_text(mode, newline='\n')
            check(b'api_error' in ask('private-prompt') and not (root / 'sent').exists(), mode)
        (root / 'mode').unlink()
        planted = root / 'codex/AGENTS.md'
        planted.touch()
        check(ask('bad').startswith(b'HTTP/1.1 500'), 'planted file')
        planted.unlink()
        catalog = root / 'models.json'
        saved = catalog.read_bytes()
        catalog.write_bytes(b'{}')
        check(ask('bad').startswith(b'HTTP/1.1 500'), 'changed catalog')
        catalog.write_bytes(saved)
        for case in ('early-reroute', 'late-reroute', 'duplicate', 'rpc-flood', 'empty-flood'):
            r = ask(case)
            check(b'api_error' in r and b'message_stop' not in r and b.log[-1] == 'cli failed', case)
            if case != 'duplicate':
                check(b'text_delta' not in r, case + ' leaked text')
        r = ask('private-prompt')
        check(wire.said(r) == 'pong é' and r.count(b'event: content_block_delta') == 2 and
              b'end_turn' in r and r.count(b'event: message_stop') == 1, 'stream')
        r = ask('burst')
        check(wire.said(r) == 'x' * 256 and r.count(b'event: message_stop') == 1, 'queue backpressure')
        for case in ('fail', 'crash', 'timeout', 'cancel'):
            r = ask(case, cancel=1 if case == 'cancel' else None)
            check(b'message_stop' not in r and wire.said(r).startswith('pong '), case)
            if case == 'cancel':
                check(b.log[-1] == 'cancelled', case)
            else:
                check((b'timeout_error' if case == 'timeout' else b'api_error') in r, case)
            if case in ('timeout', 'cancel'):
                paths = [root / name for name in ('parent', 'child')]
                sizes = [p.stat().st_size for p in paths]
                time.sleep(.25)
                check(min(sizes) and sizes == [p.stat().st_size for p in paths], case + ' cleanup')
                for p in paths:
                    p.unlink()
    finally:
        check(b.stop(), 'bridge shutdown')
    print('Codex host checks passed')


def guest(root, token, ca):
    agent.OUT = str(HERE.parents[1] / 'target/ad14codex')
    os.makedirs(agent.OUT, exist_ok=True)
    agent.DISK = 'target/ad14codex/disk.img'
    agent.DRIVE = f' -drive file={agent.DISK},format=raw,if=none,id=nv0 -device nvme,serial=codex,drive=nv0'
    b = cb.Bridge(str(root), port=0, cli=FAKE, deadline=10).start()
    try:
        cfg = f'model 10.0.2.2 {b.port} {wire.NAME} {cb.MODEL}\n'
        agent.install('-accel whpx -cpu host', cfg, files=[('Bridge.KEY', token), ('Bridge.CA', ca.hex())])
        sizes = agent.build_apps(None)
        image = agent.image('codex', sizes, 'unused', 0, 0, 0)
        env = dict(KERNEL_NVME='qemu', KERNEL_NET='qemu', KERNEL_NET_CASE='https')
        log = agent.ad14m.boot(env, agent.https.QEMU.format(legacy='on') + agent.DRIVE, timeout=300,
                              image=image, boot_profile=b'modern', ready=('modern', 1))
    finally:
        check(b.stop(), 'shutdown')
    check(token not in log and 'private-thread' not in log, 'guest credential leak')
    (Path(agent.OUT) / 'serial.log').write_text(log, newline='\n')
    lines = agent.text(log)
    bad = agent.common(log, lines)
    agent.need(bad, lines, 'agent exchange 1 inference remote model ' + cb.MODEL,
               'agent tool 1 list location guest', 'agent result 1 success',
               'agent exchange 2 inference remote model ' + cb.MODEL,
               'agent say Listed in TempleOS.', 'sup session Probe exit 0', 'net: stopped status=0')
    check(not bad and b.log == ['served', 'served'], str(bad) + str(b.log))
    print('Codex WHPX guest checks passed')


def probe(root, cli):
    """Exercise the pinned native binary without an account, network provider or guest."""
    calls = []

    class Provider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            body = self.rfile.read(int(self.headers['Content-Length']))
            data = json.loads(body)
            calls.append((data.get('model'), data.get('reasoning', {}).get('effort'), data.get('service_tier'),
                          data.get('tools'), any(i['type'] == 'additional_tools' for i in data['input']),
                          b'PLANTED' in body, b'unsupported call' in body))
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            rid = 'r' + str(len(calls))
            def event(kind, **fields):
                self.wfile.write(b'data: ' + json.dumps(dict(type='response.' + kind, **fields)).encode() + b'\n\n')
            event('created', response=dict(id=rid))
            if len(calls) == 1:
                item = dict(type='function_call', namespace='clock', name='curr_time',
                            call_id='test', id='fc_1', arguments='{}', status='completed')
                event('output_item.added', item=item)
                event('output_item.done', item=item)
            else:
                item = dict(type='message', id='msg_1', role='assistant', phase='final_answer', content=[])
                event('output_item.added', item=item)
                event('output_text.delta', item_id='msg_1', delta='pong', output_index=0, content_index=0)
                item['content'] = [dict(type='output_text', text='pong')]
                event('output_item.done', item=item)
            event('completed', response=dict(id=rid, status='completed'))

    if os.name == 'nt':
        check(cli.suffix.lower() == '.exe', 'probe requires a native executable')
    args, env = cb.launch(root)
    ws = root / 'workspace'
    (ws / 'AGENTS.md').write_text('PLANTED', newline='\n')
    with http.server.HTTPServer(('127.0.0.1', 0), Provider) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f'http://127.0.0.1:{server.server_port}'
        args.extend(['-c', 'model_provider="mock"', '--disable', 'enable_request_compression',
                     '-c', 'model_providers.mock={name="Mock",wire_api="responses",base_url="' + url + '"}'])
        chunks = []
        with subprocess.Popen([cli, *args], env=env, cwd=ws, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL) as proc:
            timer = threading.Timer(20, proc.kill)
            timer.start()
            try:
                cb.exchange(proc, str(ws), '', 'private-probe-540', chunks.append, offline=True)
            finally:
                timer.cancel()
                proc.kill()
                server.shutdown()
                (ws / 'AGENTS.md').unlink()
    check(calls == [(cb.MODEL, cb.EFFORT, cb.TIER, [], False, False, rejected) for rejected in (False, True)]
          and wire.said(b''.join(chunks)) == 'pong', 'native tool isolation')
    check(not any(b'private-probe-540' in p.read_bytes() for p in (root / 'codex').rglob('*') if p.is_file()),
          'prompt persisted')
    print('Native Codex offline isolation probe passed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', action='store_true')
    parser.add_argument('--probe', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='tos-codex-') as tmp:
        root = cb.init(Path(tmp) / 'bridge')
        other = cb.init(Path(tmp) / 'other')
        token = (root / 'token').read_text().strip()
        ca = bytes.fromhex((root / 'guest/Bridge.CA').read_text())
        host(root, other, token, ca)
        if args.probe:
            probe(other, args.probe.resolve())
        if not args.host:
            guest(root, token, ca)


if __name__ == '__main__':
    main()
