"""AD14 model streaming, cancellation, errors and the credential file in QEMU (#56,
docs/AD14-Model.md); WHPX, three boots.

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
`--live KEYFILE MODEL` (billed, needs the user's approval) instead installs the production agent
(Mozilla's roots, no test hooks) with the key and `model dns 443 api.anthropic.com MODEL`,
`tokens 64`, starts no host service and runs one turn; it writes target/ad14direct/live.log with
the reply redacted and removes the key's test file and the disk.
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
    if retry:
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


def live(base, key_file, model):
    """One billed turn against api.anthropic.com from the installed agent, no host service
    running; the key is read from `key_file` and every copy of it is deleted afterwards."""
    with open(key_file, encoding='ascii') as f:
        key = f.read().strip()
    a15, agent = direct_build(None)
    before = set(os.listdir(os.path.join(ROOT, run_kernel.RUNS)))
    try:
        a15.install(base, f'model dns 443 api.anthropic.com {model}\ntokens 256\nthinking off\n', key=key)
        log = direct_boot(a15, f'{agent} live {model}', base)
    finally:
        left = scrub(key, before)
    if left:
        return [f'the key is still in {left}']
    lines = a15.text(log)
    said = [l[len('agent say '):] for l in lines if l.startswith('agent say ')]
    shown = [re.sub(r'^agent say .*', lambda m: f'agent say [redacted reply line, {len(m.group(0)) - 10} chars]', l)
             for l in lines]
    bad = []
    if key in log:
        bad.append('the credential appears in the serial log')
    a15.need(bad, lines, f'agent exchange 1 inference remote model {model} at api.anthropic.com:443',
             'agent work waiting', 'sup session Live exit 0')
    if any('model error Stopped(' in l for l in lines):
        bad.append('the reply did not finish its turn (a check failure, not a transport fault)')
    if not said or any(l.startswith('agent tool ') for l in lines):
        bad.append('no reply, or a tool ran')
    if any(l.startswith('agent exchange 2 ') for l in lines):
        bad.append('more than one billed exchange')
    with open(os.path.join(DIRECT_OUT, 'live.log'), 'w', newline='\n') as f:
        f.write(''.join(l + '\n' for l in shown if key not in l))
    for l in shown:
        if l.startswith(('sup ', 'agent ', 'net: ')):
            print(' ', l)
    return bad


def main():
    if '--live' in sys.argv:
        # py -I tools/scripts/test_ad14_model.py --live KEYFILE MODEL: billed; needs approval.
        i = sys.argv.index('--live')
        bad = live('-accel whpx -cpu host', sys.argv[i + 1], sys.argv[i + 2])
        for b in bad:
            print('FAIL', b)
        print('test_ad14_model live:', 'FAIL' if bad else 'ok')
        return 1 if bad else 0
    if '--scrub' in sys.argv:
        # py -I tools/scripts/test_ad14_model.py --scrub KEY: deletes every copy of KEY under
        # target/runs and target/ad14direct (the fixture key's copies, or a live run's leftovers).
        left = scrub(sys.argv[sys.argv.index('--scrub') + 1])
        print('left:', left)
        return 1 if left else 0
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
    bad = judge(log, srv.log) + direct(base)
    for b in bad:
        print('FAIL', b)
    print('test_ad14_model:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
