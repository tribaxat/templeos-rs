"""AD14 remote-build acceptance in QEMU (#57, docs/AD14-Remote-Build.md); WHPX, one VM at a time.

Usage: py -I tools/scripts/test_ad14_build.py

1. Starts the host build service (build_server.py: one HTTPS port per mode, a signing key made
   by openssl now) and installs drive C onto target/ad14build/disk.img with the two
   compatibility boots of test_ad7_services.install.
2. Builds the guest crate tls, the adapter tools/apps/rbuild.rs with --cfg rbuild_test_root
   (trust only the test root) and the supervisor tools/fixtures/ad14/sup.rs. Modern/Run.TXT
   lists the supervisor with the cases, then one adapter line per case: the service profile
   (service, 10.0.2.2, the mode's port, tls.test, the pinned key, the pinned rustc) and the
   request (project Remote, application Remote, version 1).
3. Boots the modern profile of a KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https kernel
   with drive C on QEMU's NVMe device and virtio-net on a user network with restrict=off. The
   supervisor makes the project Remote (main.rs and the SDK) and runs the cases in turn:
     rogue     the service's leaf is signed by an untrusted root: tls_identity, nothing sent
     badsig    the manifest is signed by another key: untrusted_signature, nothing downloaded
     mismatch  the signed manifest names another request: binding_mismatch
     digest    App.ELF arrives with one byte flipped: integrity_failure
     cut       App.ELF stops halfway without close_notify: download_incomplete
     drip      App.ELF arrives one byte a second: timeout at the adapter's 120 s deadline
     slow      the job stays running; the supervisor types cancel: cancelled and confirmed
     good      verified; `rbuild check` refuses the project's image with one byte changed and
               accepts it restored; the supervisor then installs it and runs it (exit 9)
     large     (X1) the project Big holds tools/apps/files.rs, flattened with the shell module it
               uses; its build, over 64 KiB, is verified, installed as `ls` and launched as
               `ls /Big`, which lists the project's files (exit 0)
   Before the cases, `rbuild check` refuses the project that no build has stored anything in.
4. The oracle is the serial log and the service's log: every case shows the build location
   before its first request, its final line and exit status; no failed case leaves App.ELF in
   the project; the installed build says its line; the kernel's counts are equal at the start
   and the end with nothing left; the service saw exactly the requests each case allows.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, openssl, and the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import build_server  # noqa: E402
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad14build')
DISK = 'target/ad14build/disk.img'
GUEST = os.path.join(ROOT, 'target', 'x86_64-unknown-none', 'release')
# (case, final adapter line, exit status)
CASES = [
    ('rogue', 'rbuild failed tls_identity: Cannot authenticate the build service. No build data was sent.', 1),
    ('badsig', 'rbuild failed untrusted_signature: Remote artifact verification failed. Nothing was installed.', 1),
    ('mismatch', 'rbuild failed binding_mismatch: Build-service response is invalid or belongs to another '
     'request. Nothing was installed.', 1),
    ('digest', 'rbuild failed integrity_failure: Remote artifact verification failed. Nothing was installed.', 1),
    ('cut', 'rbuild failed download_incomplete: Remote artifact download is incomplete. Nothing was installed.', 1),
    ('drip', 'rbuild failed timeout: Remote build timed out. Nothing was installed; remote cancellation may be '
     'unconfirmed.', 1),
    ('slow', 'rbuild cancelled: nothing was installed; remote cancellation confirmed', 3),
    ('good', 'rbuild verified: Remote/App.ELF ', 0),
    ('large', 'rbuild verified: Big/App.ELF ', 0),
]
# What the service must log for each mode, in order (rogue: only the refused handshake).
SERVED = {
    'rogue': ['handshake failed'],
    'badsig': ['submit job-', 'built job-', 'result job-', 'cancel job-'],
    'mismatch': ['submit job-', 'built job-', 'result job-', 'cancel job-'],
    'digest': ['submit job-', 'built job-', 'result job-', 'artifact App.ELF', 'cancel job-'],
    'cut': ['submit job-', 'built job-', 'result job-', 'cut App.ELF'],
    'drip': ['submit job-', 'built job-', 'result job-', 'drip App.ELF'],
    'slow': ['submit job-', 'cancel job-'],
    'good': ['submit job-', 'built job-', 'result job-', 'artifact App.ELF', 'artifact App.TXT'],
    'large': ['submit job-', 'built job-', 'result job-', 'artifact App.ELF', 'artifact App.TXT'],
}


def big_sources():
    """tools/apps/files.rs with the shell module it uses, in one directory as a project holds them
    (projects have no subdirectories); the SDK is the project's tos.rs. The directory, for sup.rs."""
    big = os.path.join(OUT, 'big')
    os.makedirs(big, exist_ok=True)
    with open(os.path.join(ROOT, 'tools', 'apps', 'files.rs'), encoding='utf-8') as f:
        main = f.read()
    for old, new in (('../../klib/src/shell/mod.rs', 'shell.rs'), ('../sdk/tos.rs', 'tos.rs')):
        if f'#[path = "{old}"]' not in main:
            raise SystemExit(f'files.rs no longer names {old}')
        main = main.replace(f'#[path = "{old}"]', f'#[path = "{new}"]')
    with open(os.path.join(big, 'main.rs'), 'w', encoding='utf-8', newline='\n') as f:
        f.write(main)
    for name, src in (('shell.rs', 'mod.rs'), ('expand.rs', 'expand.rs')):
        shutil.copyfile(os.path.join(ROOT, 'klib', 'src', 'shell', src), os.path.join(big, name))
    return big.replace(os.sep, '/')


def build_apps():
    subprocess.run([run_kernel.cargo(), 'build', '-p', 'tls', '--release', '--target', 'x86_64-unknown-none'],
                   cwd=ROOT, check=True)
    deps = [os.path.join(d, 'build', pkg, h, 'out') for d in (GUEST, os.path.join(ROOT, 'target', 'release'))
            if os.path.isdir(os.path.join(d, 'build'))
            for pkg in os.listdir(os.path.join(d, 'build'))
            for h in os.listdir(os.path.join(d, 'build', pkg))]
    flags = ['--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
             '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
             '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo']
    subprocess.run([ad6.RUSTC, *flags, '-C', 'opt-level=1', '--cfg', 'rbuild_test_root',
                    '--extern', 'tls=' + os.path.join(GUEST, 'libtls.rlib'),
                    *[a for d in deps for a in ('-L', 'dependency=' + d)],
                    '-o', os.path.join(OUT, 'RBuild.ELF'), os.path.join(ROOT, 'tools', 'apps', 'rbuild.rs')],
                   check=True)
    subprocess.run([ad6.RUSTC, *flags, '-o', os.path.join(OUT, 'Sup.ELF'),
                    os.path.join(ROOT, 'tools', 'fixtures', 'ad14', 'sup.rs')], check=True,
                   env={**os.environ, 'AD14_BIG': big_sources()})


def image(svc):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ('Sup.ELF', 'RBuild.ELF'):
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    lines = ['/Modern/Sup.ELF ' + ' '.join(c for c, _, _ in CASES)]
    for case, _, _ in CASES:
        project = 'Big ls' if case == 'large' else 'Remote Remote'
        lines.append(f'/Modern/RBuild.ELF {build_server.SERVICE} 10.0.2.2 {svc.ports[case]} tls.test '
                     f'{svc.key_hex} {svc.tool} {build_server.TARGET} {project} 1')
    lines.append(f'/Modern/RBuild.ELF check Remote {svc.key_hex}')
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(l + '\n' for l in lines))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, served):
    lines = [l.split(': ', 1)[-1] if re.match(r'proc \d+: ', l) else l for l in log.splitlines()]
    bad = []
    if 'sup project ready' not in lines:
        bad.append('missing: sup project ready')
    # Each case's adapter lines, in the order the supervisor runs them.
    starts = [i for i, l in enumerate(lines) if l.startswith('rbuild Build location: Remote - fixture-builder (https://tls.test:')]
    if len(starts) != len(CASES):
        bad.append(f'{len(starts)} build-location lines for {len(CASES)} cases')
    for case, final, code in CASES:
        exit_at = next((i for i, l in enumerate(lines) if l == f'sup {case} exit {code}'), None)
        if exit_at is None:
            bad.append(f'{case}: missing "sup {case} exit {code}"')
            continue
        start = max((s for s in starts if s < exit_at), default=None)
        mine = [l for l in lines[start:exit_at] if l.startswith('rbuild ')] if start is not None else []
        if not mine or not mine[-1].startswith(final):
            bad.append(f'{case}: want {final!r}, got {mine[-1:] }')
        if mine and mine[1:2] != ['rbuild state submitting']:
            bad.append(f'{case}: the location is not shown before the submission: {mine[:2]}')
        if case not in ('good', 'large') and f'sup {case} staged none' not in lines:
            bad.append(f'{case}: App.ELF or App.TXT reached the project')
    for need in ('sup unbuilt check exit 1', 'sup tampered check exit 1', 'sup restored check exit 0',
                 'rbuild check failed integrity_failure:', 'rbuild check ok', 'sup install 0', 'sup run said "hello from a remote build" exit 9', 'rbuild state running',
                 'net: pass case=https', 'modern: every process has ended'):
        if not any(l.startswith(need) for l in lines):
            bad.append(f'missing: {need}')
    # X1: the large build is over 64 KiB, installs, and lists its project.
    size = next((int(m.group(1)) for m in (re.fullmatch(r'sup large image (\d+) bytes', l) for l in lines) if m), 0)
    if size <= 64 << 10:
        bad.append(f'large: image of {size} bytes, not over 64 KiB')
    if 'sup large install 0' not in lines:
        bad.append('missing: sup large install 0')
    if not any(re.fullmatch(r'sup large said ".*\bmain\.rs\b.*" exit 0', l) for l in lines):
        bad.append('missing: sup large said "... main.rs ..." exit 0')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        bad.append(f'counts at the end: {counts.get("end")}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    for mode, want in SERVED.items():
        got = [e for m, e in served if m == mode]
        if len(got) != len(want) or any(not g.startswith(w) for g, w in zip(got, want)):
            bad.append(f'service log of {mode}: {got}, want {want}')
    return bad


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    svc = build_server.Service()
    for k in ('KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(k, None)
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    build_apps()
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['KERNEL_NET'] = 'qemu'
    os.environ['KERNEL_NET_CASE'] = 'https'
    net = https.QEMU.format(legacy='on')
    os.environ['TOS_QEMU_ARGS'] = f'{net} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad14b0,drive=nv0'
    log = run_kernel.run(600, keys=None, image=image(svc), boot_profile=b'modern', ready=('modern', 1))
    if 'refused: CPU lacks' in log:
        print('not run: the CPU lacks a feature the modern profile needs')
        return 2
    for l in log.splitlines():
        if re.search(r'(rbuild |sup |app install|net: |modern counts)', l):
            print(' ', l)
    print('  service:', svc.log)
    bad = judge(log, svc.log)
    for b in bad:
        print('FAIL', b)
    print('test_ad14_build:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
