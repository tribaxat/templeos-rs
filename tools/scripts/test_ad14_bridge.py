"""AD14 Claude Code bridge in QEMU (#292, docs/AD14-Bridge.md): the guest's model fixture against
the host bridge claude_bridge.py, with the stand-in claude_standin.py in place of the Claude Code
CLI, so no subscription is used; WHPX, three boots.

Usage: py -I tools/scripts/test_ad14_bridge.py [--live]

1. Makes two bridge directories with `claude_bridge.init` in a temporary directory outside the
   repository: the bridge's and an impostor's, each with its own root and token. Starts both
   bridges on loopback ports with the stand-in, the bridge with a 5 s deadline. Builds the guest
   crate and tools/fixtures/ad14/model.rs as test_ad14_model.py does.
2. Installs target/ad14bridge/disk.img with a compatibility boot of a KERNEL_NVME=qemu kernel; a
   second compatibility boot stores the bridge's guest files as C:/Modern/Files/Bridge.KEY and
   Bridge.CA, the file service's top level.
3. Boots the modern profile of a KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https kernel. The
   fixture, given `bridge` and the cases, reads the token and the root through the file service
   and runs: good (two turns, a tool call and a subagent's text, which the bridge drops), badkey (a
   wrong token: 401, the CLI never starts), fail (the CLI's error result), crash (the CLI exits
   without a result), timeout (the CLI hangs: the bridge's deadline), cancel (the guest closes the
   connection after three text events: the bridge kills the CLI) and impostor (the second bridge,
   whose certificate the guest's root does not sign).
The oracle: one line per case as WANT has it, the token, the stand-in's session ids and the
impostor's token nowhere in the serial log or the bridge's output, the kernel's counts at the start
and the end equal, every process ended, the NIC stopped; the bridges' logs; the stand-in's own log,
which shows each run's flags and working directory checked and no run for badkey or impostor; and
the cancelled run's ticks and those of the grandchild it started, which stop. ANTHROPIC_API_KEY is
set for the bridge, and the stand-in refuses to run if it reaches it.

--live runs the real `claude` from PATH (signed in by the user beforehand) with only the case live,
a 300 s deadline, and wants `ok end_turn` with a reply that contains "pong". It uses the
subscription; tests never run it.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, openssl, and the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import claude_bridge  # noqa: E402
import claude_standin as standin  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad14_model as model  # noqa: E402
import test_ad7_services as ad7  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad14bridge')
DISK = 'target/ad14bridge/disk.img'
DRIVE = f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad14b0,drive=nv0'
CASES = ['good', 'badkey', 'fail', 'crash', 'timeout', 'cancel', 'impostor']
WANT = {
    # The serial log shows each byte outside ASCII as '?': the text's end shows both turns, no subagent.
    'good': 'model good ok end_turn "Hello ',
    'badkey': 'model badkey err Refused { status: 401, kind: "authentication_error", message: "invalid x-api-key" }',
    'fail': 'model fail err Failed { kind: "api_error", message: "Claude Code ended with error_during_execution" }'
            ' after "partial "',
    'crash': 'model crash err Failed { kind: "api_error", message: "Claude Code ended without a result" }'
             ' after "partial "',
    'timeout': 'model timeout err Failed { kind: "timeout_error", message: "the bridge deadline passed" }'
               ' after "partial "',
    'cancel': 'model cancel err Cancelled after "partial tick 0 tick 1 "',
    # Both roots carry the same name, so webpki takes the impostor's root for the issuer and its
    # signature fails: BadSignature rather than UnknownIssuer.
    'impostor': 'model impostor err Transport("Tls(InvalidCertificate(BadSignature))")',
}
BRIDGE_LOG = ['served', 'refused 401 authentication_error', 'cli failed error_during_execution', 'cli ended 3',
              'deadline', 'cancelled']
RUNS = ['good', 'fail', 'crash', 'timeout', 'cancel']


def guest_files(d):
    with open(os.path.join(d, 'guest', 'Bridge.KEY')) as f:
        key = f.read().strip()
    with open(os.path.join(d, 'guest', 'Bridge.CA')) as f:
        return key, f.read().strip()


def install(base, d):
    """The installed disk with the bridge's token and root; exits on a failed step."""
    key, ca = guest_files(d)
    full = os.path.join(ROOT, DISK)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([ad7.QEMU_IMG, 'create', '-f', 'raw', full, '512M'], check=True, stdout=subprocess.DEVNULL)
    prep = (f'"key=%d\\n",FileWrite("C:/Modern/Files/Bridge.KEY","{key}\\n",{len(key) + 1})>0;\n'
            f'"ca=%d\\n",FileWrite("C:/Modern/Files/Bridge.CA","{ca}\\n",{len(ca) + 1})>0;\n')
    test = os.path.join(OUT, 'Test.HC')
    for text, want in (('"r=%d\\n",NVMeInstall();\n', ('install: done', 'r=1')), (prep, ('key=1', 'ca=1'))):
        with open(test, 'w', newline='\n') as f:
            f.write(text)
        log = model.boot({'KERNEL_NVME': 'qemu'}, base + DRIVE, timeout=180, test=test)
        for line in want:
            if line not in log:
                sys.stdout.write(log[-3000:])
                raise SystemExit(f'install: missing {line!r}')


def judge(log, out, bridge, impostor, ws, secrets, cases, want):
    lines = log.splitlines()
    text = [l.split(': ', 1)[-1] for l in lines]
    bad = []
    for s in secrets:
        if s in log or s in out:
            bad.append('a token or session id appears in the serial log or the bridge output')
    if 'model request POST /v1/messages HTTP/1.1 x-api-key: [redacted]' not in text:
        bad.append('missing: the redacted request line')
    if 'good' in cases and not any(t.endswith(r' from the stand-in.\n\nDone."') for t in text):
        bad.append("good: the text of both turns, without the subagent's, is missing")
    for case in cases:
        if not any(t.startswith(want[case]) for t in text):
            got = [l for l in lines if f'model {case} ' in l]
            bad.append(f'{case}: want {want[case]!r}, got {got}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    for need in ('nvme: 1 of 6 partitions mounted', 'net: lease addr=[10, 0, 2, 15]', 'modern: every process has ended',
                 'net: stopped status=0', 'net: pass case=https'):
        if not any(need in l for l in lines):
            bad.append(f'missing: {need}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    if bridge is not None:
        if bridge.log != BRIDGE_LOG:
            bad.append(f'bridge log: {bridge.log}')
        if impostor.log != ['handshake failed']:
            bad.append(f'impostor log: {impostor.log}')
        runs = standin.runs(ws)
        if [c for c, _ in runs] != RUNS or any(ok != 'ok' for _, ok in runs):
            bad.append(f'stand-in runs (case, flags and directory checked): {runs}')
        ticks = standin.ticks(ws)  # final: the bridge logs only after the CLI's tree ended
        time.sleep(0.5)
        if not all(ticks) or ticks != standin.ticks(ws) or max(ticks) > 100:
            bad.append(f'the cancelled CLI or its child did not stop: {ticks} ticks')
    return bad


def remove(tmp):
    """Removes the temporary directory; on Windows a CLI's process may hold its workspace for a
    moment after the process tree was ended."""
    for _ in range(20):
        try:
            return shutil.rmtree(tmp)
        except OSError:  # WinError 32 or 145 while a process still holds the workspace
            time.sleep(0.5)
    shutil.rmtree(tmp)


def main():
    live = sys.argv[1:] == ['--live']
    if sys.argv[1:] not in ([], ['--live']):
        sys.exit(__doc__)
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    tmp = tempfile.mkdtemp(prefix='tos-bridge-')
    bridges, bad = [], []
    try:
        out = []
        d = claude_bridge.init(os.path.join(tmp, 'bridge'))
        other = claude_bridge.init(os.path.join(tmp, 'impostor'))
        fake = None if live else os.path.join(HERE, 'claude_standin.py')
        if not live:
            os.environ['ANTHROPIC_API_KEY'] = 'sk-test-must-not-reach-the-cli'  # the stand-in refuses it
        bridge = claude_bridge.Bridge(d, port=0, cli=fake, deadline=300 if live else 5, out=out.append).start()
        impostor = claude_bridge.Bridge(other, port=0, cli=fake, out=out.append).start()
        bridges = [bridge, impostor]
        https.build_app(os.path.join('tools', 'fixtures', 'ad14', 'model.rs'), 'Model.ELF')
        install(base, d)
        cases, want = CASES, WANT
        if live:
            cases, want = ['live'], {'live': 'model live ok end_turn "'}
        args = ' '.join(f'{c} {impostor.port if c == "impostor" else bridge.port}' for c in cases)
        img = https.image([(f'Model.ELF bridge {args}', None)], 'Model.ELF')
        env = {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
        log = model.boot(env, https.QEMU.format(legacy='on') + DRIVE, timeout=900 if live else 300, image=img,
                         boot_profile=b'modern', ready=('modern', 1))
        with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
            f.write(log)
        # The guest's boot may end before the bridge's handler has seen the CLI exit (#313).
        stopped = all([b.stop() for b in bridges])
        bridges = []  # stopped once; a second stop would wait again for a request still in flight
        for l in log.splitlines():
            if 'model ' in l or l.startswith(('net: ', 'nvme: ', 'modern counts')):
                print(' ', l)
        print('  bridge:', bridge.log, 'impostor:', impostor.log)
        secrets = [guest_files(d)[0], guest_files(other)[0], *standin.sessions(bridge.ws)]
        bad = judge(log, '\n'.join(out), None if live else bridge, impostor, bridge.ws, secrets, cases, want)
        if not stopped:
            bad.append('a request was still in flight 30 s after the boot ended')
        if live and bridge.log != ['served']:
            bad.append(f'live: bridge log {bridge.log}')
        if live and not any('model live ok end_turn' in l and 'pong' in l.lower() for l in log.splitlines()):
            bad.append('live: the reply does not contain pong')
    finally:
        for b in bridges:
            b.stop()
        try:
            remove(tmp)
        except OSError:
            bad.append(f'temp dir with bridge key left at {tmp}')
    for b in bad:
        print('FAIL', ascii(b))
    print('test_ad14_bridge:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
