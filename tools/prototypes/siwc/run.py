"""Boot a fresh, one-shot Eve instance. Default is synthetic and has no Internet route."""
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import uuid

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / 'target' / 'siwc'
GUEST = 'x86_64-unknown-none'
sys.path[:0] = [str(HERE), str(ROOT / 'tools' / 'scripts')]
import redsea_mkiso
import run_kernel
import test_ad13_net as net


def build(elf, config=None, *, live=False, probe=False):
    """Use the project's own dependency graph for both host tests and the guest."""
    cmd = [run_kernel.cargo(), 'build', '--locked', '--offline', '--message-format=json',
           '-p', 'klib', '-p', 'tls']
    if config:
        cmd += ['-p', 'desktop', '--release', '--target', GUEST]
    completed = subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True)
    deps, libs = set(), {}
    for line in completed.stdout.splitlines():
        event = json.loads(line)
        if event.get('reason') != 'compiler-artifact':
            continue
        for name in event['filenames']:
            deps.add(str(Path(name).parent))
            if not name.endswith('.rlib'):
                continue
            lib = event['target']['name']
            if lib in ('tls', 'klib', 'desktop'):
                libs[lib] = name
    flags = ['--edition', '2024', '-Dwarnings']
    if config:
        flags.extend(['--target', GUEST, '-C', 'code-model=small', '-C', 'relocation-model=pie',
                      '-C', 'panic=abort', '-C', 'opt-level=z', '-C', 'strip=symbols',
                      '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie'])
        if live:
            flags.extend(['--cfg', 'siwc_live'])
        if probe:
            flags.extend(['--cfg', 'siwc_probe'])
    else:
        flags.extend(['--test'])
    for lib, name in libs.items():
        flags.extend(['--extern', f'{lib}={name}'])
    for d in sorted(deps):
        flags.extend(['-L', f'dependency={d}'])
    subprocess.run(['rustc', *flags, str(HERE / 'main.rs'), '-o', str(elf)], cwd=ROOT,
                   env={**os.environ, **(config or {})}, check=True)


def address(name):
    # Eve currently ignores CNAME targets. The host only supplies IPv4 routing
    # hints. Eve still verifies the fixed DNS names against Mozilla's roots.
    return socket.getaddrinfo(name, 443, socket.AF_INET, socket.SOCK_STREAM)[0][4][0]


def boot(folder, mode, record, ca, port, redirect):
    online = mode in ('live', 'probe')
    options = {
        'EVE_SIWC_CA': str(ca), 'EVE_SIWC_REDIRECT': str(redirect),
        'EVE_SIWC_ID': uuid.uuid4().urn,
        'EVE_SIWC_PORT': str(port if online else 8244),
        'EVE_SIWC_AUTH': address('auth.openai.com') if online else '10.0.2.4',
        'EVE_SIWC_API': address('api.openai.com') if online else '10.0.2.4',
    }
    elf = folder / 'Account.ELF'
    build(elf, options, live=online, probe=mode == 'probe')
    image = folder / 'TempleOS.IMG'
    files = [('Account.ELF', elf.read_bytes()), ('Run.TXT', b'/Modern/Account.ELF\n')]
    image.write_bytes(redsea_mkiso.build_volume([('Modern', files)], 0, 32768, date=0)[0])
    backend = dict(type='user', id='ad13net', ipv6=False, restrict=not online)
    if not online:
        route = f'tcp:10.0.2.4:8244-tcp:127.0.0.1:{port},reconnect-ms=1000'
        backend['guestfwd'] = [dict(str=route)]
    args = ('-machine pc-i440fx-11.1 -accel whpx -cpu host -nic none -netdev '
            + json.dumps(backend, separators=(',', ':')) + ' -device ' + net.DEVICE.format(legacy='on'))
    keys = None
    if mode != 'probe':
        keys = '\x05proc 1: siwc ready\n'
        if mode == 'offline':
            keys += '\x01\x02screendump ' + (folder / 'start.ppm').as_posix() + '\n\x01'
        keys += '\x02sendkey esc\n' if mode == 'cancel' else '\n'
        if mode == 'offline':
            keys += '\x05proc 1: siwc finished\n\x01\x02screendump ' + (folder / 'end.ppm').as_posix() + '\n'
    print('Booting Eve', mode, folder, flush=True)
    # Offline guestfwd holds each connection in FIN-WAIT-2 for 30 s.
    # Allow the optional eighth connection in the failed-revocation case.
    log = run_kernel.run(timeout=900 if mode == 'live' else 270, keys=keys, ready=('modern', 1),
                         image=str(image), boot_profile=b'modern', record=record, qemu_args=args,
                         build_env={'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https', 'KERNEL_NIC': None,
                                    'KERNEL_NVME': None, 'KERNEL_FAULT': None, 'KERNEL_TRACE': None})
    print('Run', record['run'], flush=True)
    steps = [s.removeprefix('proc 1: siwc ') for s in log.splitlines()
             if s.startswith('proc 1: siwc ') and 'fingerprint' not in s]
    for step in steps:
        print('Eve:', step)
    expected_exit = 0 if mode in ('live', 'offline', 'probe') else 1
    if ([s for s in log.splitlines() if s.startswith('proc 1 exit ')] != [f'proc 1 exit {expected_exit}']
            or not all(s in log for s in ('modern: every process has ended', 'net: stopped status=0',
                                         'net: pass case=https', 'proc 1: siwc finished'))):
        raise SystemExit('Guest run incomplete')
    return steps


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    group = parser.add_mutually_exclusive_group()
    group.add_argument('--host', action='store_true', help='offline host tests only')
    group.add_argument('--probe', action='store_true', help='GET public OpenAI metadata and check TLS, no login')
    group.add_argument('--live', action='store_true', help='browser consent for one real ChatGPT plan request')
    group.add_argument('--case', default='offline', choices=['offline','cancel','deny','state','signature',
                         'nonce','expired','scope','cut-grant','truncated','limit','revoke'])
    args = parser.parse_args()
    os.chdir(ROOT)
    OUT.mkdir(parents=True, exist_ok=True)
    if args.host:
        exe = OUT / ('tests.exe' if os.name == 'nt' else 'tests')
        build(exe)
        subprocess.run([str(exe)], check=True, timeout=60)
        subprocess.run([sys.executable, '-I', str(HERE / 'test.py')], check=True, timeout=60)
        return
    folder = Path(tempfile.mkdtemp(prefix='boot-', dir=OUT))
    record = {}
    if args.probe:
        steps = boot(folder, 'probe', record, ROOT / 'tls/tests/certs/ca.der', 0, 0)
        if steps != ['start', 'issuer verified', 'key set received',
                     'catalog without credentials HTTP 401', 'finished']:
            raise SystemExit('Public endpoint check failed')
        print('Public checks passed')
        return
    import chatgpt_signin as companion
    mode = 'live' if args.live else args.case
    with companion.serve(mode, record, ROOT) as server:
        steps = boot(folder, mode, record, server.ca, server.port, server.redirect)
        server.verify(steps)


if __name__ == '__main__':
    try:
        main()
    except subprocess.CalledProcessError as exc:
        raise SystemExit(f'{exc.cmd[0]} failed ({exc.returncode})') from None
