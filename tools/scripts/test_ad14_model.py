"""AD14 model streaming, cancellation, errors and the credential file in QEMU (#56,
docs/AD14-Model.md); WHPX, deterministic fixtures by default.

Usage: py -I tools/scripts/test_ad14_model.py

1. Starts the host fixture server (model_server.py: good, auth, overload, midstream, drop, early,
   garbage and slow modes on loopback ports, HTTPS with the test PKI) and builds the guest crate
   (cargo build -p tls --release --target x86_64-unknown-none) and the application
   tools/fixtures/ad14/model.rs, linked against libtls.rlib.
2. Makes target/ad14model/disk.img (512 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does; a second compatibility boot stores the
   fixture credential model_server.KEY as C:/Modern/Files/Model.KEY, the file service's top level,
   outside every project.
3. Boots the modern profile of a KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https kernel with
   the disk on QEMU's NVMe device and QEMU's modern virtio-net on a user network with restrict=off
   (the guest reaches the host's loopback as 10.0.2.2), -cpu host for RDRAND. The application reads
   the credential through the file service and runs twelve cases in order: good, auth, overload,
   midstream, drop, early, garbage, cancel (against the slow mode, cancelled after three text
   events by closing the connection's channels), wronghost (the good server verified as
   other.test), refused (a loopback port with no listener) and silent (a server that never
   answers; both end at the fixture's 15 s deadline, since QEMU's user network does not pass the
   host's refusal on), and nokey, which starts the second Run.TXT image, the same application with
   the argument nokey, that reads a key file that does not exist and exits with 1.
The oracle is the serial log: the request line with the credential redacted, one line per case as
WANT has it, the credential nowhere in the log, the kernel's counts at the start and the end equal,
every process ended, the NIC stopped and drive C mounted; and the server's own log of what it
served, which shows that the credential reached it (a wrong key is refused with 400 by every mode)
and that the cancelled stream ended early.
4. #622, direct Anthropic from the installed agent: builds tools/apps/agent.rs with the test root
   and tools/fixtures/ad14/direct_sup.rs, installs a second disk (target/ad14direct) and boots the
   modern profile once. The supervisor installs the agent and drives nine sessions whose
   Agent.CFG names the service by `model dns`; the test build's Hosts.TST stands in for DNS
   (QEMU's user network forwards DNS to the host's resolver). Cases: good (text, a tool call, a
   second reply after the name moved to a second server), wrong (a certificate for another name),
   stale (a deaf first address, a leaf from another CA, then the good one), refusal and truncated
   (stop reasons refusal and max_tokens, the latter after a whole tool call, with tokens 64 and
   9999), refused (404), drop, cancel (a stalled stream cancelled, then retry) and timeout. The
   oracle: each session's lines, no tool run outside good, and the servers' logs: no request
   reached the wrong-name or the rogue connection, each request's max_tokens, the cancelled stream
   ended early and the retry carried no assistant message and none of the cancelled text.
   `--direct` runs only this step.
5. #623, --responses runs the installed Responses sessions, including a disposable dummy
   through the text-only profile. Native key-file runners have been retired.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, and the x86_64-unknown-none target.
"""
import json
import os
import re
import socket
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import model_server  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad7_services as ad7  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad14model')
DISK = 'target/ad14model/disk.img'
DRIVE = f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad14m0,drive=nv0'
CASES = [('good', 'good'), ('auth', 'auth'), ('overload', 'overload'), ('midstream', 'midstream'),
         ('drop', 'drop'), ('early', 'early'), ('garbage', 'garbage'), ('cancel', 'slow'),
         ('wronghost', 'good'), ('refused', None), ('silent', 'silent'), ('nokey', None)]
WANT = {
    'good': 'model good ok end_turn "Hello ',
    'auth': 'model auth err Refused { status: 401, kind: "authentication_error", message: "invalid x-api-key" }',
    'overload': 'model overload err Refused { status: 529, kind: "overloaded_error", message: "Overloaded" }',
    'midstream': 'model midstream err Failed { kind: "overloaded_error", message: "Overloaded" } after "partial "',
    'drop': 'model drop err Disconnected after "cut short "',
    'early': 'model early err Disconnected after "ends early "',
    'garbage': 'model garbage err Protocol("event json") after ""',
    'cancel': 'model cancel err Cancelled after "tick 0 tick 1 tick 2 "',
    'wronghost': 'model wronghost err Transport("Tls(InvalidCertificate(NotValidForName',
    'refused': 'model refused err Transport("deadline") after ""',
    'nokey': 'model nokey exit 1',
    'silent': 'model silent err Transport("deadline") after ""',
}
# What the server logs per case, as a prefix: the refused case never reaches it.
SERVED = [(m, {'drop': 'dropped', 'slow': 'cancelled', 'silent': 'silent'}.get(m, 'served')) for _, m in CASES
          if m]
SERVED[-2] = ('good', 'error ')  # wronghost: the client leaves during the handshake
PREP = f'"key=%d\\n",FileWrite("C:/Modern/Files/Model.KEY","{model_server.KEY}\\n",{len(model_server.KEY) + 1})>0;\n'


def boot(env, qemu, **kw):
    """One boot with exactly the build variables in `env` among those the tests use."""
    for k in ('KERNEL_AHCI', 'KERNEL_NVME', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT',
              'KERNEL_USB', 'KERNEL_AD5', 'KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(k, None)
    os.environ.update(env)
    os.environ['TOS_QEMU_ARGS'] = qemu
    return run_kernel.run(keys=None, **kw)


def install(base):
    """The installed disk with the credential file; exits on a failed step."""
    full = os.path.join(ROOT, DISK)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([ad7.QEMU_IMG, 'create', '-f', 'raw', full, '512M'], check=True, stdout=subprocess.DEVNULL)
    test = os.path.join(OUT, 'Test.HC')
    for text, want in (('"r=%d\\n",NVMeInstall();\n', ('install: done', 'r=1')), (PREP, ('key=1',))):
        with open(test, 'w', newline='\n') as f:
            f.write(text)
        log = boot({'KERNEL_NVME': 'qemu'}, base + DRIVE, timeout=180, test=test)
        for line in want:
            if line not in log:
                sys.stdout.write(log[-3000:])
                raise SystemExit(f'install: missing {line!r}')


def judge(log, served):
    lines = log.splitlines()
    text = [l.split(': ', 1)[-1] for l in lines]
    bad = []
    if model_server.KEY in log:
        bad.append('the credential appears in the serial log')
    if 'model request POST /v1/messages HTTP/1.1 x-api-key: [redacted]' not in text:
        bad.append('missing: the redacted request line')
    for case, _ in CASES:
        if not any(t.startswith(WANT[case]) for t in text):
            got = [l for l in lines if f'model {case} ' in l]
            bad.append(f'{case}: want {WANT[case]!r}, got {got}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    if not any(t == 'model key err -9' for t in text) or not any(re.fullmatch(r'proc \d+ exit 1', l) for l in lines):
        bad.append('nokey: want "model key err -9" (E_NOENT) and exit 1')
    for need in ('nvme: 1 of 6 partitions mounted', 'net: admitted QEMU 1af4:1041', 'net: lease addr=[10, 0, 2, 15]',
                 'modern: every process has ended', 'net: stopped status=0', 'net: pass case=https'):
        if not any(need in l for l in lines):
            bad.append(f'missing: {need}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    # Order-free: a cancelled stream is logged when the server's next write fails.
    got, want = sorted(served), sorted(SERVED)
    if len(got) != len(want) or any(s[0] != m or not s[1].startswith(o) for s, (m, o) in zip(got, want)):
        bad.append(f'server log: {served}')
    return bad


# ---- #622: the installed agent, direct to Anthropic by name ----

DIRECT_OUT = os.path.join(ROOT, 'target', 'ad14direct')
# Replies by task: a list of (text, stop reason) per exchange; None cuts the stream, ('late', text)
# streams a line every 0.25 s for a cancel.
TICKS = ''.join(f'tick {i}\n' for i in range(400))
DIRECT = {
    'Direct good.': [('Listing first.\n@tool list\n@end', 'end_turn'), ('The workspace is listed.\n', 'end_turn')],
    'Direct wrong.': [('never served\n', 'end_turn')],
    'Direct stale.': [('Reached through the second address.\n', 'end_turn')],
    'Direct refusal.': [('I will not help with that.\n', 'refusal')],
    # A whole call that the old client would have run, then the cut.
    'Direct truncated.': [('Listing.\n@tool list\n@end', 'max_tokens')],
    'Direct drop.': [(None, None)],
    'Direct cancel.': [(('late', TICKS), 'end_turn')],
    'Direct timeout.': [('never sent\n', 'end_turn')],
}
RETRY = 'Retry the last request'
SERVER_PARTS = (model_server.STREAM_HEAD, model_server.START)


def ends(reason):
    return [model_server.sse({'type': 'content_block_stop', 'index': 1}),
            model_server.sse({'type': 'message_delta', 'delta': {'stop_reason': reason, 'stop_sequence': None},
                              'usage': {'output_tokens': 9}}),
            model_server.sse({'type': 'message_stop'})]


def direct_script(req):
    """The scripted reply, and a note of what the request carried: its task, its step, how many
    assistant messages it held and whether any message holds the cancelled stream's text."""
    msgs = req['messages']
    task = msgs[0]['content'].split('\n')[0]
    step = sum(1 for m in msgs if m['role'] == 'assistant')
    retry = RETRY in msgs[-1]['content']
    note = (f'{task} {step} a{step} tick{int(any("tick 0" in m["content"] for m in msgs))} mt{req["max_tokens"]}'
            + (' retry' if retry else '') + (' nothink' if req.get('thinking') == {'type': 'disabled'} else ''))
    # shortcut: model_server's agent mode always sends STREAM_HEAD, START, the text and END;
    # requests come one at a time, so those are swapped per reply. Upgrade if two ever overlap.
    model_server.STREAM_HEAD, model_server.START = SERVER_PARTS
    if task == 'Direct refused.':
        model_server.STREAM_HEAD = (b'HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\n'
                                    b'transfer-encoding: chunked\r\n\r\n')
        model_server.START = [json.dumps({'type': 'error', 'error': {
            'type': 'not_found_error', 'message': 'model: fixture-model'}}).encode()]
        model_server.END = []
        return '', note
    if task == 'Long model.':
        note += ' intact' if req['model'] == 'm' * 4096 else ' changed'
        text, reason = '@tool list\n@end', 'end_turn'
    elif retry:
        text, reason = 'Fresh turn.\n', 'end_turn'
    else:
        text, reason = (DIRECT.get(task) or [('Nothing is scripted.\n', 'end_turn')])[min(step, 1)]
    model_server.END = ends(reason or 'end_turn')
    return text, note


def sessions(lines):
    """Each `sup session <name>` part of the supervisor's lines, by name."""
    parts, name = {}, None
    for l in lines:
        m = re.fullmatch(r'sup session (\w+)', l)
        if m:
            name = m.group(1)
        if name:
            parts.setdefault(name, []).append(l)
    return parts


def judge_direct(log, lines, served, served2, rogue_served, ports):
    import test_ad15_agent as a15
    bad = a15.common(log, lines)
    s = sessions(lines)
    fail = 'agent model address 10.0.2.2:{} failed before the request: Transport("{}'
    want = {
        'Good': ['agent tool 1 list location guest', 'agent result 1 success', 'sup hosts changed',
                 'agent say The workspace is listed.', 'agent work waiting'],
        'Wrong': [fail.format(ports['good'], 'certificate NotValidForName'),
                  'agent work incomplete model error Transport("certificate NotValidForName'],
        'Stale': [fail.format(ports['deaf'], 'handshake deadline'), fail.format(ports['rogue'], 'certificate UnknownIssuer'),
                  'agent say Reached through the second address.', 'agent work waiting'],
        'Refusal': ['agent work incomplete model error Stopped("refusal")'],
        'Truncated': ['agent work incomplete model error Stopped("max_tokens")'],
        'Refused': ['agent work incomplete model error Refused { status: 404, kind: "not_found_error", '
                    'message: "model: fixture-model" }'],
        'Drop': ['agent work incomplete model error Disconnected'],
        'Cancel': ['agent work cancelled', 'agent request retry', 'agent say Fresh turn.', 'agent work waiting'],
        'Timeout': ['agent work incomplete model error Transport("deadline")'],
    }
    for name, wants in want.items():
        part = s.get(name, [])
        a15.need(bad, part, *wants)
        if not any(l.startswith(f'sup session {name} exit 0') for l in part):
            bad.append(f'{name}: the agent did not exit 0')
        if name != 'Good' and any(l.startswith('agent tool ') for l in part):
            bad.append(f'{name}: a tool ran')
        if name in ('Refusal', 'Truncated') and any(l.startswith('agent say ') for l in part):
            bad.append(f'{name}: the stopped reply was shown as a reply')
    notes = [n for m, n in served if m == 'agent']
    a15.need(bad, s.get('CloseAfter', []), 'agent exchange 1 inference remote model [long name] at tls.test:443',
             'sup read successful receipt before close', 'sup output closure ended Agent',
             'agent resume CloseAfter: 1 invocations, 1 exchanges', 'agent resume 1 list success:')
    if [n for n in notes if 'Long model.' in n] != ['served Long model. 0 a0 tick0 mt4096 intact']:
        bad.append('long model changed or dispatched after close')
    # The Good session's name moved to the second server between its two exchanges; the max_tokens
    # each request carried: 4096 by default, 64 by `tokens 64`, and 4096 again for `tokens 9999`.
    for need in ('served Direct good. 0 a0 tick0 mt4096', 'served Direct stale. 0',
                 'served Direct refusal. 0 a0 tick0 mt64 nothink','served Direct truncated. 0 a0 tick0 mt4096',
                 'served Direct refused. 0', 'dropped Direct drop. 0', 'cancelled Direct cancel. 0',
                 'served Direct cancel. 0 a0 tick0 mt4096 retry'):
        if not any(n.startswith(need) for n in notes):
            bad.append(f'server: missing {need!r} in {notes}')
    if [n for n in notes if n.endswith('nothink')] != ['served Direct refusal. 0 a0 tick0 mt64 nothink']:
        bad.append(f'server: thinking was disabled outside the Refusal session: {notes}')
    if [n for m, n in served2 if m == 'agent'] !=['served Direct good. 1 a1 tick0 mt4096']:
        bad.append(f'second server: want only Good\'s second exchange, got {served2}')
    if any(n.startswith('served Direct good. 1') for n in notes):
        bad.append('server: the second exchange used the stale address')
    # The credential reached only verified connections: the wrong name and the rogue address
    # never got a request; a rogue connection may only end in its handshake.
    if any('Direct wrong.' in n for n in notes):
        bad.append('server: the wrong-name case sent a request')
    if [m for m, n in rogue_served if n not in ('error ConnectionError', 'error SSLError')]:
        bad.append(f'rogue server got a request: {rogue_served}')
    if not any(m == 'silent' for m, _ in served):
        bad.append(f'server: the silent port was not reached: {served}')
    return bad


def direct_build(agent_root):
    """The agent (`agent_root` None: Mozilla's roots, no test hooks) and the supervisor."""
    import test_ad15_agent as a15
    a15.OUT = DIRECT_OUT
    a15.DISK = 'target/ad14direct/disk.img'
    a15.DRIVE = f' -drive file={a15.DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad14d0,drive=nv0'
    os.makedirs(DIRECT_OUT, exist_ok=True)
    sizes = a15.build_apps(agent_root)
    subprocess.run([a15.ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
                    '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
                    '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
                    '-o', os.path.join(DIRECT_OUT, 'Sup.ELF'),
                    os.path.join(ROOT, 'tools', 'fixtures', 'ad14', 'direct_sup.rs')], check=True)
    return a15, sizes['Agent.ELF']


def direct_image(a15, args):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(DIRECT_OUT, 'overlay')
    a15.shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ('Sup.ELF', 'Agent.ELF'):
        a15.shutil.copyfile(os.path.join(DIRECT_OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Sup.ELF {args}\n/Modern/Agent.ELF\n')
    path = os.path.join(DIRECT_OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(a15.mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def direct_boot(a15, args, base):
    net = https.QEMU.format(legacy='on')
    env = {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
    return boot(env, net + a15.DRIVE, timeout=420, image=direct_image(a15, args), boot_profile=b'modern',
                ready=('modern', 1))


def direct(base):
    """The fixture cases of #622 through the installed agent; the list of failures."""
    srv = model_server.Server(script=direct_script)
    srv2 = model_server.Server(script=direct_script)
    rogue = model_server.Server(script=direct_script)
    rogue.ctx = model_server.https_server.context(rogue.tmp.name, 'rogue')  # a leaf for tls.test from another CA
    deaf = socket.socket()  # accepts TCP in its backlog and never answers the handshake
    deaf.bind(('127.0.0.1', 0))
    deaf.listen(4)
    a15, agent = direct_build('agent_test_root')
    a15.install(base, 'model dns 443 tls.test fixture-model\n')
    ports = {'good': srv.ports['agent'], 'good2': srv2.ports['agent'], 'rogue': rogue.ports['agent'],
             'silent': srv.ports['silent'], 'deaf': deaf.getsockname()[1]}
    args = ' '.join(str(ports[k]) for k in ('good', 'good2', 'rogue', 'silent', 'deaf'))
    try:
        log = direct_boot(a15, f'{agent} fixture {args}', base)
    finally:
        deaf.close()
    with open(os.path.join(DIRECT_OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    lines = a15.text(log)
    for l in lines:
        if l.startswith(('sup ', 'agent work', 'agent model', 'agent say', 'agent tool', 'agent result')):
            print(' ', l)
    print('  server:', srv.log)
    print('  second:', srv2.log)
    print('  rogue:', rogue.log)
    return judge_direct(log, lines, srv.log, srv2.log, rogue.log, ports)


def responses_stream(command=None, text=None, *, documented=False):
    """Real item and part snapshots, with arguments split inside a JSON string."""
    response = dict(id='resp_1', status='in_progress', output=[])
    events = []

    def emit(kind, **fields):
        if documented and 'output_index' in fields:
            fields['response_id'] = response['id']
        events.append(model_server.sse(dict(type='response.' + kind, sequence_number=len(events), **fields)))

    emit('created', response=response)
    emit('in_progress', response=response)
    if text:
        item = dict(type='message', id='msg_1', role='assistant', status='in_progress', content=[])
        emit('output_item.added', output_index=0, item=item)
        part = dict(type='output_text', text='', annotations=[])
        pos = dict(item_id=item['id'], output_index=0, content_index=0)
        emit('content_part.added', part=part, **pos)
        for delta in (text[:3], text[3:]):
            emit('output_text.delta', delta=delta, **pos)
        emit('output_text.done', text=text, **pos)
        part['text'] = text
        emit('content_part.done', part=part, **pos)
        item.update(status='completed', content=[part])
        emit('output_item.done', output_index=0, item=item)
        response['output'].append(item)
    if command:
        index = len(response['output'])
        item = dict(type='function_call', id='fc_1', name='workspace', call_id='call_1',
                    status='in_progress', arguments='')
        if documented:
            # OpenAI's function-calling guide, Streaming: both item events omit status.
            del item['status']
        emit('output_item.added', output_index=index, item=item)
        args = json.dumps({'command': command})
        for delta in (args[:-4], args[-4:]):
            emit('function_call_arguments.delta', output_index=index, item_id='fc_1', delta=delta)
        emit('function_call_arguments.done', output_index=index, item_id='fc_1', arguments=args, name='workspace')
        item['arguments'] = args
        if not documented:
            item['status'] = 'completed'
        emit('output_item.done', output_index=index, item=item)
        response['output'].append(dict(reversed(item.items())) if documented else item)
    response['status'] = 'completed'
    emit('completed', response=response)
    return events


class ResponsesServer(model_server.Server):
    def handle(self, sock, mode):
        import time
        with self.ctx.wrap_socket(sock, server_side=True) as conn:
            f = conn.makefile('rb')
            route = f.readline()
            headers = {}
            while line := f.readline().strip():
                k, v = line.split(b':', 1)
                headers[k.lower()] = v.strip()
            if route == b'POST /v1/messages HTTP/1.1\r\n':
                if headers.get(b'x-api-key') != self.script.encode() or b'authorization' in headers:
                    return 'bad Messages authentication'
                msgs = json.loads(f.read(int(headers[b'content-length'])))['messages']
                if msgs[0]['content'] != 'Switch':
                    return 'bad Messages task'
                if len(msgs) > 1:
                    return 'SwitchDrop'  # retain an ordinary assistant/result pair
                prose = '@openai call_1\nListing.\n@tool list\n@end'
                stream = SERVER_PARTS[1] + model_server.text_events(prose) + ends('end_turn')
                conn.sendall(SERVER_PARTS[0] + model_server.chunk(b''.join(stream), 73) + b'0\r\n\r\n')
                return 'SwitchMessages'
            if route != b'POST /v1/responses HTTP/1.1\r\n':
                return 'wrong route'
            if headers.get(b'authorization') != b'Bearer ' + self.script.encode() or b'x-api-key' in headers:
                return 'bad authentication'
            req = json.loads(f.read(int(headers[b'content-length'])))
            history = req['input']
            name = history[0]['content'].splitlines()[0]
            if name == 'Switch':
                if (len(history) not in (3, 6) or history[1].get('role') != 'assistant'
                        or not history[1]['content'].startswith('@openai call_1\n')
                        or history[2].get('role') != 'user' or not history[2]['content'].startswith('@result 1 list')
                        or 'Retry the last request' not in history[2]['content']):
                    return 'ordinary history became a native call'
                if len(history) == 6:
                    call, result = history[-2:]
                    if (call['type'] != 'function_call' or call['call_id'] != 'call_1'
                            or result['type'] != 'function_call_output' or result['call_id'] != 'call_1'
                            or not result['output'].startswith('@result 2 list\nstatus success')):
                        return 'bad native result after switch'
                    name = 'SwitchResult'
            if name.startswith('Answer in one short sentence'):
                name = 'Live'
            if (req['model'] != 'openai-fixture' or req['max_output_tokens'] != 256 or not req['stream']
                    or req['store'] or headers[b'host'] != b'tls.test'):
                return 'bad request'
            if name == 'Live':
                if 'tools' in req:
                    return 'tools enabled'
            elif req['parallel_tool_calls'] or req['tools'][0]['name'] != 'workspace':
                return 'bad tools'
            if name == 'StreamExpiry':
                # Agent expires after the write, before receiving a response.
                return name
            if name == 'Rate':
                conn.sendall(b'HTTP/1.1 429 Too Many Requests\r\nRetry-After: 56\r\nContent-Length: 0\r\n\r\n')
                return name
            if name == 'Recover' and len(history) > 3:
                if len(history) != 4 or 'discard me' in str(history):
                    return 'bad recovery history'
                pair = history[1:3]
                if pair != self.saved_pair or history[3].get('role') != 'user':
                    return 'lost call association'
                instruction = history[3]['content']
                if instruction.startswith('Retry the last request') and 'Resume from' not in instruction:
                    name = 'CutRetry'
                elif instruction.startswith('Retry the last request') and '\n\nResume from' in instruction:
                    name = 'Resumed'
                else:
                    return 'bad instruction order'
            if name in ('Round', 'Replay', 'Recover') and len(history) > 1:
                call, result = history[-2:]
                if (call['type'] != 'function_call' or call['name'] != 'workspace'
                        or json.loads(call['arguments']) != {'command': 'list'}
                        or result['type'] != 'function_call_output' or result['call_id'] != call['call_id']
                        or result['call_id'] != 'call_1' or not result['output'].startswith('@result 1 list\nstatus success')):
                    return 'bad result'
                if name == 'Recover':
                    if len(history) != 3:
                        return 'bad recovery history'
                    self.saved_pair = [call, result]
                    return 'DropResult'  # no response bytes
                name += 'Result'
            if name == 'Cancel' and 'Retry the last request' in str(history):
                if 'discard me' in str(history) or 'call_1' in str(history):
                    return 'cancel leaked'
                name = 'Retry'
            if name == 'Recover':
                events = responses_stream('list', documented=True)
            elif name in ('OutputLock', 'OutputExpiry', 'StoreLock'):
                events = responses_stream(text='first line\n@done stale-done')
            elif name == 'KeepOutput' and len(history) > 1:
                events = responses_stream(text='Discard this candidate.')
            elif name in ('ResultLock', 'ResultExpiry', 'KeepOutput'):
                events = responses_stream('read proof.txt')
            elif name == 'LastSlot' and len(history) > 1:
                if 'Resume from' not in str(history) or '@result 1 list' not in str(history):
                    return 'lost last-slot receipt'
                events = responses_stream(text='Last slot resumed.')
            elif name in ('BeforeOutput', 'MidOutput', 'OpenOutput', 'StopOutput',
                          'CutExpiry', 'CutCancel', 'StopRefuse', 'StopIo', 'SendFail', 'FrameFail'):
                events = responses_stream('read proof.txt 0 8192')
            elif name in ('FailedCancel', 'FailedLock'):
                events = responses_stream('patch proof.txt new\nold\n@with\nwritten')
            elif name in ('ConflictCancel', 'ConflictLock'):
                events = responses_stream('patch proof.txt 0123456789abcdef\nold\n@with\nwritten')
            elif name == 'BatchIo':
                events = responses_stream('patch proof.txt new also.txt new\n@with\nwritten\n@next\n@with\nsecond')
            elif name in ('FeedLock', 'Receipt', 'Unknown', 'ReceiptCancel', 'SingleIo', 'RefuseResult', 'UncertainStore',
                          'PatchFence', 'PatchWait', 'CancelRefuse', 'CancelIo', 'EncodeExpiry'):
                events = responses_stream('patch proof.txt new\n@with\nwritten')
            elif name in ('Installed', 'Recovery', 'ClosedInstall'):
                events = responses_stream('install')
            elif name == 'CutRetry':
                events = responses_stream(text='discard me')
            elif name in ('Live', 'RoundResult', 'Retry', 'Plain', 'Resumed', 'SwitchResult'):
                events = responses_stream(text='@tool list\n@end' if name == 'Plain' else 'Verified reply.')
            else:
                events = responses_stream('list', 'discard me' if name == 'Cancel' else 'Listing.')
            if name == 'Broken':
                events.insert(-2, events[-3])
            if name == 'Late':
                events.append(events[-3])
            if name == 'Framing':
                conn.sendall(SERVER_PARTS[0] + model_server.chunk(b''.join(events), 73)
                             + b'0\r\nbad trailer\r\n\r\n')
                return name
            conn.sendall(SERVER_PARTS[0])
            conn.sendall(model_server.chunk(b''.join(events[:-1]), 73))
            if name in ('Cut', 'CutRetry'):
                return name
            if name in ('Cancel', 'Revoke'):
                # Complete the SSE response but hold the HTTP commit boundary past cancel.
                conn.sendall(model_server.chunk(events[-1], 73))
                time.sleep(4)
            try:
                last = b'' if name in ('Cancel', 'Revoke') else model_server.chunk(events[-1], 73)
                conn.sendall(last + b'0\r\n\r\n')
            except OSError:
                if name not in ('Cancel', 'Revoke'):
                    raise
            return name





def judge_responses(a15, log, lines, srv, reboot):
    bad = a15.common(log, lines)
    resumed = a15.text(reboot)
    bad += a15.common(reboot, resumed)
    a15.need(bad, resumed, 'agent resume Recover: 1 invocations, 3 exchanges', 'agent request resume',
             'agent say Verified reply.', 'sup session Recover exit 0')
    if any(l.startswith('agent tool ') for l in resumed):
        bad.append('reboot repeated a tool')
    parts = sessions(lines)
    recover = parts.get('Recover', [])
    a15.need(bad, recover, 'agent result 1 success', 'agent request retry', 'sup session Recover exit 0')
    if (sum(l.startswith('agent tool ') for l in recover) != 1
            or sum(l.startswith('agent work incomplete model error') for l in recover) != 2
            or any('discard me' in l for l in recover)):
        bad.append('wrong recovery attempts or partial text retained')
    switch = parts.get('Switch', [])
    a15.need(bad, switch, 'agent resume Switch: 1 invocations, 2 exchanges', 'agent result 1 success',
             'agent result 2 success', 'agent say Verified reply.')
    if sum(l.startswith('agent tool ') for l in switch) != 2 or switch.count('sup session Switch exit 0') != 2:
        bad.append('wrong cross-provider invocation or exit count')
    expected = ['SwitchMessages', 'SwitchDrop', 'Switch', 'SwitchResult',
                'Round', 'RoundResult', 'Replay', 'ReplayResult', 'Broken', 'Rate', 'Late', 'Cut', 'Plain',
                'Framing', 'Shutdown', 'Cancel', 'Retry', 'Revoke', 'OutputLock', 'OutputExpiry',
                'StoreLock', 'StreamExpiry', 'FeedLock', 'Receipt', 'Unknown', 'EditLock',
                'ResultLock', 'ResultExpiry', 'ReceiptCancel', 'SingleIo', 'BatchIo',
                'ConflictLock', 'FailedLock', 'ConflictCancel', 'FailedCancel', 'AfterResult',
                'RefuseResult', 'UncertainStore', 'KeepOutput', 'KeepOutput',
                'NextCancel', 'BeforeOutput', 'MidOutput', 'OpenOutput', 'StopOutput',
                'CutExpiry', 'CutCancel', 'StopRefuse', 'StopIo', 'LastSlot', 'LastSlot',
                'PatchFence', 'PatchWait', 'CancelRefuse', 'CancelIo', 'SendFail', 'FrameFail',
                'LateRefuse', 'CloseOutput', 'CloseAfter', 'EncodeExpiry',
                'ClosedInstall', 'Installed', 'Recovery',
                'Live', 'Recover', 'DropResult', 'CutRetry', 'Resumed']
    for name, result in [('OutputLock', 'agent work cancelled'), ('OutputExpiry', 'agent work limited'),
                         ('StoreLock', 'agent work cancelled'), ('StreamExpiry', 'agent work limited'),
                         ('FeedLock', 'agent result 1 cancelled'), ('Receipt', 'agent result 1 success'),
                         ('Unknown', 'agent result 1 incomplete'), ('EditLock', 'agent resume EditLock: 0 invocations'),
                         ('ResultLock', 'agent result 1 cancelled'), ('ResultExpiry', 'agent result 1 cancelled'),
                         ('ReceiptCancel', 'agent result 1 success'), ('SingleIo', 'agent result 1 incomplete'),
                         ('ConflictCancel', 'agent result 1 conflict'), ('ConflictLock', 'agent result 1 conflict'),
                         ('FailedCancel', 'agent result 1 failed'), ('FailedLock', 'agent result 1 failed'),
                         ('AfterResult', 'agent result 1 success'), ('RefuseResult', 'agent resume 1 patch proof.txt'),
                         ('NextCancel', 'agent result 1 success'), ('BeforeOutput', 'agent result 1 success'),
                         ('MidOutput', 'agent result 1 success'), ('StopOutput', 'agent result 1 success'),
                         ('UncertainStore', 'agent work incomplete work record commit uncertain'),
                         ('BatchIo', 'agent result 1 incomplete')]:
        part = parts.get(name, [])
        a15.need(bad, part, result, f'sup effects checked {name}')
        if any('private-result-marker' in l or l.startswith('agent exchange 2 ') for l in part):
            bad.append(f'{name}: stale payload or unexpected automatic retry')
        if name in ('Unknown', 'SingleIo', 'BatchIo'):
            a15.need(bad, part, 'agent work incomplete patch outcome uncertain')
        if name in ('ReceiptCancel', 'ConflictCancel', 'FailedCancel', 'NextCancel'):
            a15.need(bad, part, 'agent fixture awaiting cancellation', 'agent work cancelled')
            if any('nothing to cancel' in l for l in part):
                bad.append(f'{name}: queued cancellation missed')
        if name == 'NextCancel':
            a15.need(bad, part, 'agent resume NextCancel: 1 invocations, 1 exchanges')
        if name in ('ReceiptCancel', 'ConflictCancel', 'FailedCancel'):
            reason = 'agent work cancelled cancelled after tool completion'
            status = result.split()[-1]
            if part.count(reason) != 2 or not any(
                    l.startswith('agent resume 1 patch proof.txt ') and f' {status}:' in l for l in part):
                bad.append(f'{name}: terminal cancellation or durable receipt missing')
        if name in ('ConflictCancel', 'FailedCancel', 'ConflictLock', 'FailedLock'):
            a15.need(bad, part, 'agent work cancelled')
            if any('effects uncertain' in l for l in part):
                bad.append(f'{name}: definite rejection lost')
        if name in ('AfterResult', 'ResultExpiry', 'BeforeOutput', 'MidOutput'):
            a15.need(bad, part, 'agent work limited the session deadline passed', 'agent work waiting session renewed')
        if name == 'BeforeOutput' and any(l.startswith('agent | ') for l in part):
            bad.append('result output started after expiry')
        if name in ('MidOutput', 'StopOutput'):
            a15.need(bad, part, 'agent | @result 1 read proof.txt', 'agent | pppppppp')
            if any(l.startswith('agent | @end') for l in part):
                bad.append('result output continued after expiry')
        if name == 'RefuseResult':
            a15.need(bad, part, 'agent resume RefuseResult: 1 invocations, 1 exchanges, 1 interrupted')
        if name == 'UncertainStore':
            a15.need(bad, part, 'agent resume UncertainStore: 1 invocations, 1 exchanges, 0 interrupted')
        if any((name != 'StoreLock' and 'stale-done' in l) or l.startswith('agent work done') for l in part):
            bad.append(f'{name}: stale completion published')
    complete = len(b'agent | ' + b'p' * 4096 + b'private-result-marker\nagent | @end\n')
    for name, size in [('BeforeOutput', 0), ('MidOutput', 4096), ('StopOutput', 4096), ('OpenOutput', complete)]:
        part = parts.get(name, [])
        if [l for l in part if l.startswith('sup stalled output bytes ')] != [f'sup stalled output bytes {size}']:
            bad.append(f'{name}: wrong byte count or queue never filled')
        a15.need(bad, part, 'agent resume 1 read proof.txt 0 8192 success:', f'sup effects checked {name}')
    a15.need(bad, parts.get('StopOutput', []), 'agent work cancelled authorization ended after result')
    a15.need(bad, parts.get('OpenOutput', []), 'agent | @end', 'agent result 1 success')
    for name, state, ready, resumed_state in [
            ('CutExpiry', 'limited', 'false', 'waiting session renewed'),
            ('CutCancel', 'cancelled', 'true', 'cancelled authorization ended after result')]:
        part = parts.get(name, [])
        a15.need(bad, part, f'sup stalled durable {state}', f'sup session {name} exit -200',
                 f'agent resume {name}: 1 invocations, 1 exchanges, 0 interrupted',
                 'agent resume 1 read proof.txt 0 8192 success:', f'agent work {resumed_state}',
                 f'sup effects checked {name}')
        if f'fixture {name} full before stop model_ready={ready}' not in log:
            bad.append(f'{name}: missing full queue or wrong credential lifetime')
        if any(l.startswith(('agent result ', 'agent exchange 2 ', 'agent work incomplete')) for l in part):
            bad.append(f'{name}: unexpected delivery, continuation or interrupted stop')
    for name, reason, reopened in [
            ('StopRefuse', 'stop not saved', 'incomplete interrupted before the work ended'),
            ('StopIo', 'work record commit uncertain', 'waiting session renewed')]:
        part = parts.get(name, [])
        a15.need(bad, part, 'sup stalled output bytes 4096', 'agent result 1 success',
                 f'agent work incomplete {reason}', 'agent resume 1 read proof.txt 0 8192 success:',
                 f'agent work {reopened}', f'sup effects checked {name}')
        if any('private-result-marker' in l or l.startswith('agent exchange 2 ') for l in part):
            bad.append(f'{name}: payload or continuation after failed stop save')
    for marker, count in [('fixture pending activation expired', 2),
                          ('fixture receipt filled final slot', 1),
                          ('fixture cancel expired before publication', 2),
                          ('fixture rejected continuation', 2), ('fixture rejected framed receipt', 1)]:
        if log.count(marker) != count:
            bad.append(f'wrong count for {marker}')
    if 'fixture expired at patch receipt wait' not in log:
        bad.append('patch receipt did not stall across expiry')
    for name in ('PatchFence', 'PatchWait'):
        part = parts.get(name, [])
        reason = 'patch outcome uncertain; remount and inspect before retry'
        a15.need(bad, part, 'agent result 1 incomplete', 'agent native expired',
                 f'agent resume {name}: 1 invocations, 1 exchanges, 0 interrupted',
                 f'sup effects checked {name}')
        if (part.count(f'agent work incomplete {reason}') != 4
                or not any(l.startswith('agent resume 1 patch ') and l.endswith(reason) for l in part)
                or any(l.startswith(('agent request resume', 'agent exchange 2 ', 'agent work waiting session renewed'))
                       or l.startswith('agent actions ') and 'resume' in l for l in part)):
            bad.append(f'{name}: patch recovery lost or routine resume offered')
    for name, reason, interrupted in [('CancelRefuse', 'result not saved', 1),
                                      ('CancelIo', 'work record commit uncertain', 0)]:
        part = parts.get(name, [])
        a15.need(bad, part, 'agent fixture awaiting cancellation', 'agent result 1 success',
                 f'agent work incomplete {reason}', f'sup effects checked {name}',
                 f'agent resume {name}: 1 invocations, 1 exchanges, {interrupted} interrupted')
        if name == 'CancelIo' and not any(l.startswith('agent resume 1 patch ') and ' success:' in l for l in part):
            bad.append('ambiguous terminal write lost committed patch receipt')
    for name in ('CancelRefuse', 'PatchFence', 'PatchWait'):
        part = parts.get(name, [])
        # Check the panel's last action too, including idle expiry refreshes.
        start = next((i for i, l in enumerate(part) if l.startswith(
            'agent resume CancelRefuse:' if name == 'CancelRefuse' else 'agent result 1 incomplete')), len(part))
        offers = [l for l in part[start:] if l.startswith('agent actions ')]
        if (len(offers) < 3 or any('remount and inspect' not in l for l in offers)
                or any(l.startswith(('agent request ', 'agent exchange 2 ')) for l in part[start:])):
            bad.append(f'{name}: patch recovery lost during idle, resume or retry')
    a15.need(bad, parts.get('ReceiptCancel', []), 'sup ReceiptCancel stored diff true')
    a15.need(bad, parts.get('CancelIo', []), 'sup CancelIo stored diff false')
    encoded = parts.get('EncodeExpiry', [])
    a15.need(bad, encoded, 'agent fixture awaiting cancellation', 'agent result 1 success',
             'sup EncodeExpiry stored diff false', 'agent work limited the session deadline passed',
             'agent resume EncodeExpiry: 1 invocations, 1 exchanges, 0 interrupted',
             'agent work waiting session renewed', 'sup effects checked EncodeExpiry')
    if ('fixture cancelled diff encoded before expiry' not in log
            or not any(l.startswith('agent resume 1 patch ') and ' success:' in l for l in encoded)
            or any(l.startswith(('agent | ', 'agent exchange 2 ')) for l in encoded)):
        bad.append('expiry after cancellation encoding lost receipt or published stale output')
    late = parts.get('LateRefuse', [])
    a15.need(bad, late, 'agent result 1 success', 'agent state not saved: error',
             'agent work incomplete stop not saved', 'agent native refused: session expired',
             'agent resume 1 list success:', 'sup effects checked LateRefuse')
    if 'fixture expired both owners before stalled diagnostic' not in log:
        bad.append('late refusal retained credentials while reporting')
    for name in ('CloseOutput', 'CloseAfter'):
        closed = parts.get(name, [])
        a15.need(bad, closed, 'sup output closure ended Agent', f'sup session {name} exit 0',
                 f'agent resume {name}: 1 invocations, 1 exchanges', 'agent resume 1 list success:',
                 f'sup effects checked {name}')
    a15.need(bad, parts.get('CloseAfter', []), 'sup read successful receipt before close',
             'agent work cancelled authorization ended before exchange')
    if any(l.startswith('agent exchange 2 ') for l in late + parts.get('CloseOutput', []) + parts.get('CloseAfter', [])):
        bad.append('unexpected continuation after late refusal or closed stream')
    for name in ('SendFail', 'FrameFail'):
        part = parts.get(name, [])
        a15.need(bad, part, 'sup partial result framed', 'agent actions quit and reopen to renew session',
                 'agent work limited the session deadline passed', 'agent work waiting session renewed',
                 'agent resume 1 read proof.txt 0 8192 success:', f'sup effects checked {name}')
        if part.count('agent result 1 success') != int(name == 'SendFail'):
            bad.append(f'{name}: unexpected control framing')
    last = parts.get('LastSlot', [])
    a15.need(bad, last, 'agent work cancelled authorization ended before exchange',
             'agent resume LastSlot: 1 invocations, 63 exchanges', 'agent resume 1 list success:',
             'agent request resume', 'agent say Last slot resumed.', 'sup effects checked LastSlot')
    if sum(l.startswith('agent exchange 64 ') for l in last) != 2:
        bad.append('last slot was not announced again after cancellation')
    a15.need(bad, parts.get('KeepOutput', []), 'agent resume KeepOutput: 1 invocations, 2 exchanges',
             'agent work cancelled', 'sup effects checked KeepOutput')
    a15.need(bad, parts.get('ClosedInstall', []), 'agent result 1 success', 'sup session ClosedInstall exit 0')
    for name, result in [('Installed', 'success'), ('Recovery', 'unavailable')]:
        part = parts.get(name, [])
        ordered = [next((i for i, l in enumerate(part) if l.startswith(p)), -1)
                   for p in (f'agent result 1 {result}', 'agent native locked', f'sup session {name} exit 0')]
        if not 0 <= ordered[0] < ordered[1] < ordered[2]:
            bad.append(f'{name}: lock preceded settlement')
    revoked = parts.get('Revoke', [])
    a15.need(bad, revoked, 'agent work cancelled', 'agent native locked',
             'agent work incomplete model unavailable', 'sup session Revoke exit 0')
    if any(l.startswith(('agent tool ', 'agent say ', 'agent exchange 2 ')) for l in revoked):
        bad.append('revoked response was published, dispatched or retried')
    if [note for mode, note in srv.log] != expected:
        bad.append('unexpected Responses exchanges')
    for name in ('Round', 'Replay', 'Broken', 'Rate', 'Late', 'Cut', 'Plain', 'Framing', 'Shutdown', 'Cancel', 'Live'):
        part = parts.get(name, [])
        a15.need(bad, part, f'sup session {name} exit 0')
        tools = [l for l in part if l.startswith('agent tool ')]
        if len(tools) != int(name in ('Round', 'Replay')):
            bad.append(f'{name}: wrong tool count')
        if tools:
            a15.need(bad, part, 'agent tool 1 list', 'agent result 1 success')
        if name == 'Shutdown':
            a15.need(bad, part, 'agent transport consumed cancel during shutdown', 'agent work cancelled')
            if any(l.startswith('agent say ') for l in part):
                bad.append('shutdown cancellation published a reply')
        elif name in ('Round', 'Cancel', 'Live'):
            a15.need(bad, part, 'agent say Verified reply.', 'agent work waiting')
        else:
            a15.need(bad, part, 'agent work incomplete model error')
        if name == 'Rate':
            a15.need(bad, part, 'agent work incomplete model error RateLimited { retry_after_seconds: Some(56)')
        if name == 'Framing':
            a15.need(bad, part, 'agent work incomplete model error Protocol("trailer")')
        if name == 'Cancel':
            a15.need(bad, part, 'agent work cancelled', 'agent request retry')
            if any('discard me' in l for l in part):
                bad.append('cancelled text shown')
    return bad



def holding(key, roots):
    """Every file under `roots` whose bytes hold `key`."""
    k = key.encode()
    found = []
    for r in roots:
        for d, _, names in os.walk(r):
            for n in names:
                p = os.path.join(d, n)
                with open(p, 'rb') as f:
                    if k in f.read():
                        found.append(p)
    return found


def scrub(key, before=None):
    """Deletes the install script, the disk and every file of a run directory made after
    `before` (all run directories when None) that holds `key`, the copies run_kernel makes
    (esp/Test.HC); the files under target/runs and target/ad14direct that still hold it."""
    runs = os.path.join(ROOT, run_kernel.RUNS)
    made = [os.path.join(runs, d) for d in os.listdir(runs) if before is None or d not in before]
    for p in [os.path.join(DIRECT_OUT, 'Test.HC'), os.path.join(DIRECT_OUT, 'disk.img')] + holding(key, made):
        if os.path.exists(p):
            os.remove(p)
    return holding(key, [runs, DIRECT_OUT])


def responses(base):
    """Run only with a generated, disposable fixture credential."""
    import contextlib
    import io
    key = 'fixture-' + os.urandom(16).hex()
    srv = ResponsesServer(script=key)
    args = f'responses {srv.ports["agent"]}'
    config = 'model dns 443 tls.test openai-fixture\ntokens 256\n'
    a15, agent = direct_build('agent_test_root')
    runs = os.path.join(ROOT, run_kernel.RUNS)
    os.makedirs(runs, exist_ok=True)
    before = set(os.listdir(runs))
    try:
        with contextlib.redirect_stdout(io.StringIO()):
            a15.install(base, config, key=key)
            log = direct_boot(a15, f'{agent} {args}', base)
            reboot = direct_boot(a15, f'{agent} resume', base)
    finally:
        left = scrub(key, before)
    if left:
        return [f'the key is still in {left}']
    lines = a15.text(log)
    if key in log or key in reboot:
        return ['the credential appears in the serial log']
    print('Responses:', srv.log)
    for line in lines + a15.text(reboot):
        if line.startswith(('sup ', 'agent work', 'agent tool', 'agent result', 'agent say')):
            print(' ', line)
    return judge_responses(a15, log, lines, srv, reboot)


def main():
    if '--responses' in sys.argv:
        bad = responses(os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host'))
        for b in bad:
            print('FAIL', b)
        print('test_ad14_model responses:', 'FAIL' if bad else 'ok')
        return 1 if bad else 0
    if '--live' in sys.argv or '--scrub' in sys.argv:
        raise SystemExit('Native key files are disabled. Use Ctrl+K in AgentPanel.')
    if '--direct' in sys.argv:
        bad = direct(os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host'))
        for b in bad:
            print('FAIL', b)
        print('test_ad14_model direct:', 'FAIL' if bad else 'ok')
        return 1 if bad else 0
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    srv = model_server.Server()
    https.build_app(os.path.join('tools', 'fixtures', 'ad14', 'model.rs'), 'Model.ELF')
    install(base)
    net = https.QEMU.format(legacy='on')
    env = {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
    with socket.socket() as s:  # a loopback port that nothing listens on
        s.bind(('127.0.0.1', 0))
        free = s.getsockname()[1]
    args = ' '.join(f'{case} {srv.ports[mode] if mode else free}' for case, mode in CASES)
    img = https.image([(f'Model.ELF {args}', None), ('Model.ELF nokey', None)], 'Model.ELF')
    log = boot(env, net + DRIVE, timeout=300, image=img, boot_profile=b'modern', ready=('modern', 1))
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    for l in log.splitlines():
        if 'model ' in l or l.startswith(('net: ', 'nvme: ', 'modern counts', 'modern CPU:')):
            print(' ', l)
    print('  server:', srv.log)
    bad = judge(log, srv.log) + direct(base) + responses(base)
    for b in bad:
        print('FAIL', b)
    print('test_ad14_model:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
