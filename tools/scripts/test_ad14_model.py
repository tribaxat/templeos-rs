"""AD14 model streaming, cancellation, errors and the credential file in QEMU (#56,
docs/AD14-Model.md); WHPX, three boots.

Usage: py -I tools/scripts/test_ad14_model.py

1. Starts the host fixture server (model_server.py: good, auth, overload, midstream, drop, early,
   garbage and slow modes on loopback ports, HTTPS with the test PKI) and builds the guest crate
   (cargo build -p tls --release --target x86_64-unknown-none) and the application
   tools/fixtures/ad14/model.rs, linked against libtls.rlib.
2. Makes target/ad14model/disk.img (256 MiB) and installs onto it with a compatibility boot of a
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
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, and the x86_64-unknown-none target.
"""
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
    subprocess.run([ad7.QEMU_IMG, 'create', '-f', 'raw', full, '256M'], check=True, stdout=subprocess.DEVNULL)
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
    for need in ('nvme: 1 of 3 partitions mounted', 'net: admitted QEMU 1af4:1041', 'net: lease addr=[10, 0, 2, 15]',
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


def main():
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
    bad = judge(log, srv.log)
    for b in bad:
        print('FAIL', b)
    print('test_ad14_model:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
