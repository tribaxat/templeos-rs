"""AD13 HTTPS acceptance in QEMU (#55, docs/AD13-TLS.md); WHPX, one VM.

Usage: py -I tools/scripts/test_ad13_https.py

1. Starts the host HTTPS test server (https_server.py: good, expired, rogue and cut modes on
   loopback ports) and builds the guest crate (cargo build -p tls --release --target
   x86_64-unknown-none), the debug kernel with KERNEL_NET=qemu KERNEL_NET_CASE=https and the
   application tools/fixtures/ad13/https.rs, linked against libtls.rlib.
2. Boots the modern profile with the application as the only process and QEMU's modern
   virtio-net on a user network with restrict=off, which lets the guest reach the host's
   loopback as 10.0.2.2 (restrict=on refuses that; guestfwd would carry one connection only).
   -cpu host passes RDRAND through; the RTC follows the host clock (UTC).
3. The oracle is the serial log: the application's clock line, one line per case (good,
   again after a reconnect, wrong host name, expired, untrusted issuer, a response cut inside
   its last record), the kernel's counts at the start and the end equal with nothing left,
   every process ended and the NIC stopped; and the server's own log of what it served.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, and the x86_64-unknown-none target.
"""
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import https_server  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_net as netcase  # noqa: E402
import test_ad6_memory as mem  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
GUEST = os.path.join(ROOT, 'target', 'x86_64-unknown-none', 'release')
QEMU = netcase.FIXTURE.replace('-accel whpx', '-accel whpx -cpu host').replace('restrict=on', 'restrict=off')
CASES = [('good', 'good'), ('again', 'good'), ('wronghost', 'good'), ('expired', 'expired'),
         ('rogue', 'rogue'), ('cut', 'cut')]
WANT = {
    'good': 'https good ok ',
    'again': 'https again ok ',
    'wronghost': 'https wronghost err Tls(InvalidCertificate(NotValidForName',
    'expired': 'https expired err Tls(InvalidCertificate(Expired',
    'rogue': 'https rogue err Tls(InvalidCertificate(UnknownIssuer))',
    'cut': 'https cut err Truncated',
}
SERVED = [('good', 'served'), ('good', 'served'), ('cut', 'cut')]


def build_app(src=os.path.join('tools', 'fixtures', 'ad13', 'https.rs'), elf='Https.ELF'):
    """Builds the tls crate for the guest and links the application `src` as mem.OUT/`elf`."""
    subprocess.run([run_kernel.cargo(), 'build', '-p', 'tls', '--release', '--target', 'x86_64-unknown-none'],
                   cwd=ROOT, check=True)
    deps = [os.path.join(d, 'build', pkg, h, 'out') for d in (GUEST, os.path.join(ROOT, 'target', 'release'))
            if os.path.isdir(os.path.join(d, 'build'))
            for pkg in os.listdir(os.path.join(d, 'build'))
            for h in os.listdir(os.path.join(d, 'build', pkg))]
    os.makedirs(mem.OUT, exist_ok=True)
    cmd = [mem.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
           '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
           '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
           '-C', 'strip=debuginfo', '--extern', 'tls=' + os.path.join(GUEST, 'libtls.rlib'),
           *[a for d in deps for a in ('-L', 'dependency=' + d)],
           '-o', os.path.join(mem.OUT, elf), os.path.join(ROOT, src)]
    subprocess.run(cmd, check=True)


def judge(log, served):
    lines = log.splitlines()
    bad = []
    if not re.search(r'proc \d+: https clock \d+', log):
        bad.append('missing: the application clock line')
    for case, _ in CASES:
        if not any(l.split(': ', 1)[-1].startswith(WANT[case]) for l in lines):
            got = [l for l in lines if f'https {case} ' in l]
            bad.append(f'{case}: want {WANT[case]!r}, got {got}')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    for text in ('net: admitted QEMU 1af4:1041', 'net: lease addr=[10, 0, 2, 15]',
                 'modern: every process has ended', 'net: stopped status=0', 'net: pass case=https'):
        if not any(l.startswith(text) for l in lines):
            bad.append(f'missing: {text}')
    # The panel's network indicator (GUI18) shows the device serving.
    if not any(l.startswith('desk status net=N+ ') for l in lines):
        bad.append('missing: the panel status net=N+')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    if [s for s in served if s[1] in ('served', 'cut')] != SERVED:
        bad.append(f'server log: {served}')
    return bad


def main():
    srv = https_server.Server()
    os.environ['TOS_QEMU_ARGS'] = QEMU.format(legacy='on')
    os.environ['KERNEL_NET'] = 'qemu'
    os.environ['KERNEL_NET_CASE'] = 'https'
    mem.build_kernel()
    build_app()
    args = ' '.join(f'{case} {srv.ports[mode]}' for case, mode in CASES)
    images = [(f'Https.ELF {args}', None)]
    img = image(images)
    log = run_kernel.run(300, keys=None, image=img, boot_profile=b'modern', ready=('modern', 1))
    for l in log.splitlines():
        if 'https ' in l or l.startswith(('net: ', 'modern counts', 'modern CPU:')):
            print(' ', l)
    print('  server:', srv.log)
    bad = judge(log, srv.log)
    for b in bad:
        print('FAIL', b)
    print('test_ad13_https:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


def image(images, elf='Https.ELF'):
    """mem.image with arguments on the Run.TXT line."""
    import shutil
    import mkimage
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(mem.OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    shutil.copyfile(os.path.join(mem.OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/{line}\n' for line, _ in images))
    path = os.path.join(mem.OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


if __name__ == '__main__':
    sys.exit(main())
