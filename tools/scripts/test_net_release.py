"""I119 (#65, X3 of docs/Hard-Work-Decomposition.md): the network of a release build. A release
`KERNEL_NVME=qemu KERNEL_NET=qemu` kernel boots the modern profile into the session supervisor
(I106, no Run.TXT), which starts an installed application from the start-up list, and that
application reaches a TCP server on the host through the NIC and klib::net. WHPX.

Usage: py -I tools/scripts/test_net_release.py

1. Installs drive C with compatibility boots (test_ad7_services' install) and builds the fixture
   tools/fixtures/netrel/net.rs and Session.ELF.
2. A debug KERNEL_NVME=qemu boot of the modern profile runs the fixture as Run.TXT's image 0 with
   `seed`: it installs itself as `Net` and writes Startup.TXT (`Net`) and Net.CFG (the port).
3. A host thread listens on 127.0.0.1 (the guest's 10.0.2.2) and answers the line `netrel hello`
   with `netrel pong <nonce>`, a fresh random nonce.
4. A release (TOS_RELEASE=1) KERNEL_NVME=qemu KERNEL_NET=qemu boot of an image without Run.TXT, with
   QEMU's virtio-net on the user network: the session supervisor starts `Net`, which logs the
   reply. Oracle: the session supervisor, the start-up of Net, the lease, `netrel reply netrel
   pong <nonce>`, `netrel done 0`, the server got `netrel hello`, no "halted" or "panic".
Exit 1 on failure, 2 when the CPU lacks what the modern profile needs. Needs TOS_TREE or
extracted/TempleOS, QEMU with WHPX, qemu-img and rustc with the x86_64-unknown-none target.
"""
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import threading
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'netrel')
DISK = 'target/netrel/disk.img'
DRIVE = f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=netrel0,drive=nv0'
KEYS = ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
        'KERNEL_AD5', 'KERNEL_NET', 'KERNEL_NET_CASE', 'KERNEL_UPDATE_FAULT', 'TOS_RELEASE')


def build():
    net = os.path.join(OUT, 'Net.ELF')
    subprocess.run([ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
                    '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
                    '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
                    '-o', net, 'tools/fixtures/netrel/net.rs'], check=True, cwd=ROOT)
    return open(net, 'rb').read()


def image(name, run=None):
    """TempleOS.IMG with Session.ELF, Net.ELF and, given `run`, /Modern/Run.TXT."""
    over = os.path.join(OUT, 'overlay-' + name)
    shutil.rmtree(over, ignore_errors=True)
    mkimage.session_overlay(over)
    shutil.copyfile(os.path.join(OUT, 'Net.ELF'), os.path.join(over, 'Modern', 'Net.ELF'))
    if run is not None:
        with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
            f.write(run)
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    path = os.path.join(OUT, name + '.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def serve(sock, nonce, got):
    """One connection: the guest's first line, answered with the nonce."""
    sock.settimeout(150)
    try:
        c, _ = sock.accept()
        with c:
            c.settimeout(20)
            data = b''
            while b'\n' not in data and len(data) < 256:
                part = c.recv(256)
                if not part:
                    break
                data += part
            got.append(data.split(b'\n')[0].decode('ascii', 'replace'))
            c.sendall(f'netrel pong {nonce}\n'.encode())
    except OSError as e:
        got.append(f'server error {e}')


def in_order(log, steps):
    pos = 0
    for s in steps:
        at = log.find(s, pos)
        if at < 0:
            return [f'{s!r} missing or out of order']
        pos = at + len(s)
    return []


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in KEYS:
        os.environ.pop(k, None)
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    elf = build()
    sock = socket.create_server(('127.0.0.1', 0))
    port = sock.getsockname()[1]
    nonce = secrets.token_hex(8)

    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = base + ' -nic none' + DRIVE
    run = f'/Modern/Net.ELF seed {len(elf)} {zlib.crc32(elf):08x} {port}\n/Modern/Net.ELF\n'
    log = run_kernel.run(timeout=60, keys=None, image=image('seed', run), boot_profile=b'modern\n')
    if 'refused: CPU lacks' in log:
        print('not run: the CPU lacks what the modern profile needs')
        return 2
    if not re.search(r'test.netrel\.seed.pass', log):
        sys.stdout.write(log[-3000:])
        print('FAIL the seed boot did not install Net')
        return 1

    got = []
    server = threading.Thread(target=serve, args=(sock, nonce, got), daemon=True)
    server.start()
    os.environ.update({'TOS_RELEASE': '1', 'KERNEL_NET': 'qemu'})
    os.environ['TOS_QEMU_ARGS'] = https.QEMU.format(legacy='on') + DRIVE
    try:
        # A release kernel emits no guest events and its session never ends: the boot runs out its time.
        log = run_kernel.run(timeout=90, keys=None, image=image('release'), boot_profile=b'modern\n')
    finally:
        for k in KEYS:
            os.environ.pop(k, None)
        server.join(5)
        sock.close()
    with open(os.path.join(OUT, 'release.log'), 'w', newline='\n') as f:
        f.write(log)
    for line in log.splitlines():
        if line.startswith(('modern: session', 'net: ', 'proc 1: start-up')) or 'netrel' in line:
            print(' ', line)
    # The scheduler pumps DHCP between process slices. The lease may precede the launch.
    reply = f'netrel reply netrel pong {nonce}'
    fails = in_order(log, ['modern: session supervisor /Modern/Session.ELF', 'proc 1: start-up Net',
                           reply, 'netrel done 0'])
    fails += in_order(log, ['net: lease addr=', reply])
    if got != ['netrel hello']:
        fails.append(f'the server got {got}')
    fails += [f'the log has {bad!r}' for bad in ('halted', 'panic') if bad in log]
    for f in fails:
        print('FAIL', f)
    print('test_net_release:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
