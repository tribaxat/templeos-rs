"""AD24 offline controls, restricted transport probe and scripted AD15 local build."""
from hashlib import sha256
import json
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile


def mock():
    reply = {b'a': b'A', b'b': b'B'}.get(sys.stdin.buffer.read(1))
    if reply:
        sys.stdout.buffer.write(reply)


if __name__ == '__main__' and sys.argv[1:] == ['--mock']:
    mock()
    sys.exit(0)

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad13_net as net  # noqa: E402
import test_ad6_memory as mem  # noqa: E402
import run_kernel  # noqa: E402
import redsea_mkiso  # noqa: E402
import test_ad24_nic as nic  # noqa: E402

OUT = Path(mem.ROOT) / 'target' / 'ad24guest'
BASE = 'cf622548f0b275c1fd915dddb33210771f4120dd'
RUN = b'/Modern/Author.ELF\n'


def digest(data):
    return sha256(data).hexdigest()


def pack(files, author_hash):
    if {name: digest(data) for name, data in files.items()} != {
            'Author.ELF': author_hash, 'Run.TXT': digest(RUN)}:
        raise ValueError('unexpected authoring input')
    return redsea_mkiso.build_volume([('Modern', sorted(files.items()))], 0, 32768)[0]


def image():
    # Build in a new directory. Never reuse an ELF or overlay from another scenario.
    OUT.mkdir(parents=True, exist_ok=True)
    sources = {'fixtures/ad24/author.rs': (Path(mem.ROOT) / 'tools/fixtures/ad24/author.rs').read_bytes(),
               'sdk/tos.rs': subprocess.check_output(['git', 'show', BASE + ':tools/sdk/tos.rs'], cwd=mem.ROOT)}
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        for name, data in sources.items():
            path = Path(tmp) / name
            path.parent.mkdir(parents=True)
            path.write_bytes(data)
        subprocess.run([mem.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none',
                        '-C', 'code-model=small', '-C', 'relocation-model=pie', '-C', 'panic=abort',
                        '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker',
                        '-C', 'link-arg=-pie', '-o', 'Author.ELF', 'fixtures/ad24/author.rs'], cwd=tmp, check=True)
        author = (Path(tmp) / 'Author.ELF').read_bytes()
    files = {'Author.ELF': author, 'Run.TXT': RUN}
    volume = pack(files, digest(author))
    manifest = {'baseline_sdk': BASE, 'image': digest(volume), 'mock_script': digest(Path(__file__).read_bytes()),
                'sources': {n: digest(d) for n, d in sources.items()},
                'Modern': {n: digest(d) for n, d in files.items()}}
    (OUT / 'inputs.json').write_text(json.dumps(manifest, indent=2) + '\n', encoding='ascii', newline='\n')
    path = OUT / 'TempleOS.IMG'
    path.write_bytes(volume)
    return str(path)


def network():
    paths = [Path(sys.executable).resolve().as_posix(), Path(__file__).resolve().as_posix()]
    if not all(re.fullmatch(r'[\w./:-]+', p, re.ASCII) for p in paths):
        raise ValueError('mock requires simple absolute paths')
    command = f'{paths[0]} -I {paths[1]} --mock'
    # run_kernel splits arguments on whitespace. Keep the command inside one JSON argument.
    backend = dict(type='user', id='ad13net', restrict=True, ipv6=False,
                   guestfwd=[dict(str='tcp:10.0.2.4:8244-cmd:' + command)])
    arg = json.dumps(backend, separators=(',', ':')).replace(' ', r'\u0020')
    return f'-machine pc-i440fx-11.1 -accel whpx -cpu host -nic none -netdev {arg} -device ' + net.DEVICE.format(legacy='on')


def transport_ok(log):
    lines = log.splitlines()
    return ([l for l in lines if l.startswith('proc 1: mock ')] == [
        'proc 1: mock 8244 97 Ok(65)', 'proc 1: mock 8244 98 Ok(66)', 'proc 1: mock 8245 99 Err(-10)']
        and 'proc 1 exit 0' in lines and 'modern: every process has ended' in lines)


def probe():
    log = run_kernel.run(180, keys=None, image=image(), boot_profile=b'modern',
                         ready=('modern', 1), qemu_args=network(),
                         build_env={'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https', 'KERNEL_NIC': None})
    (OUT / 'probe.log').write_text(log, encoding='utf-8', newline='\n')
    print('\n'.join(line for line in log.splitlines() if 'mock ' in line or line.startswith('net:')))
    return transport_ok(log)


# Wire bytes through the ARP payload. Ignore only Ethernet padding.
REQUEST = bytes.fromhex('ffffffffffff 525400123456 0806 0001080006040001 '
                        '525400123456 0a00020f 000000000000 0a000202')
REPLY = bytes.fromhex('525400123456 52550a000202 0806 0001080006040002 '
                      '52550a000202 0a000202 525400123456 0a00020f')


def trial_ok(revision, receipt, candidate, log, frames):
    """One exchange. The trusted local build receipt must come from this authoring run."""
    if not candidate or receipt != (revision, digest(candidate)) or not frames:
        return False
    if [f[:42] for f in frames] != [REQUEST, REPLY]:
        return False
    lines = log.splitlines()
    if any(re.search(r'quarantin|\bfault\b|panic|refused', l) for l in lines):
        return False
    events = [l for l in lines if l.startswith(('nic grant: stopped', 'proc 1: trial ', 'modern: every process'))
              or ' device grant ' in l]
    if len(events) != 7 or events[0] != nic.STOP or events[2] != nic.STOP:
        return False
    if not re.fullmatch(r'proc 3 device grant 00:07.0 token \d+ bar 0x[0-9a-f]+', events[1]):
        return False
    if not re.fullmatch(r'proc 3 device grant released: [1-9]\d* pages freed', events[3]):
        return False
    return events[4:] == ['proc 1: trial reply ' + nic.GATEWAY, 'proc 1: trial peer alive',
                          'modern: every process has ended']


def host():
    if not __debug__:
        raise SystemExit('controls require Python assertions')
    for byte, want in [(b'a', b'A'), (b'b', b'B'), (b'!', b'')]:
        assert subprocess.check_output([sys.executable, '-I', __file__, '--mock'], input=byte) == want
    good = ('proc 1: mock 8244 97 Ok(65)\nproc 1: mock 8244 98 Ok(66)\nproc 1: mock 8245 99 Err(-10)\n'
            'proc 1 exit 0\nmodern: every process has ended')
    assert transport_ok(good)
    assert not transport_ok(good.replace('Ok(66)', 'Err(-10)'))
    assert not transport_ok(good.replace('Err(-10)', 'Ok(67)'))
    files = {'Author.ELF': b'probe', 'Run.TXT': RUN}
    assert pack(files, digest(b'probe'))
    for change in [{'Drv.ELF': b'host'}, {'Author.ELF': b'host'}, {'Run.TXT': RUN + b'/Modern/Drv.ELF\n'}]:
        try:
            pack(files | change, digest(b'probe'))
        except ValueError:
            continue
        raise AssertionError(change)
    # Synthetic observations only. No host driver or previous capture is staged.
    lines = [nic.STOP, 'proc 3 device grant 00:07.0 token 1 bar 0xc1000000', nic.STOP,
             'proc 3 device grant released: 6 pages freed', 'proc 1: trial reply ' + nic.GATEWAY,
             'proc 1: trial peer alive', 'modern: every process has ended']
    log = '\n'.join(lines)
    frames = [REQUEST, REPLY]
    receipt = (1, digest(b'guest'))
    assert trial_ok(1, receipt, b'guest', log, frames)
    assert trial_ok(1, receipt, b'guest', 'desk keys default\n' + log, frames)
    assert not trial_ok(1, receipt, b'guest', 'iommu: fault sid=0038\n' + log, frames)
    for i in range(len(lines)):
        assert not trial_ok(1, receipt, b'guest', '\n'.join(lines[:i] + lines[i+1:]), frames)
    for rev, data in [(2, b'guest'), (1, None), (1, b'cached host')]:
        assert not trial_ok(rev, receipt, data, log, frames)
    for capture in [None, [], [REQUEST], [REPLY], frames[::-1], [REQUEST, REPLY[:-1] + b'\0']]:
        assert not trial_ok(1, receipt, b'guest', log, capture)
    print('AD24 mock, input manifest and synthetic trial controls PASS')


def scripted_inputs(folder, ui, sizes, dummy):
    """Check the actual AD15 overlay against the fresh builds. Include the launch file."""
    names = ('UiSup.ELF', 'Agent.ELF', 'RBuild.ELF', 'Panel.ELF', 'Wasi.ELF', 'Build.ELF')
    expected = {name: digest((folder / name).read_bytes()) for name in names}
    args = ' '.join(sizes[n] for n in names[1:4])
    launch = f'/Modern/UiSup.ELF local {args} {dummy} {sizes["local"]}\n'
    expected['Run.TXT'] = digest((launch + ''.join(f'/Modern/{n}\n' for n in names[1:])).encode())
    overlay = folder / 'overlay'
    actual = {p.name: digest(p.read_bytes()) for p in (overlay / 'Modern').iterdir()}
    if list(overlay.iterdir()) != [overlay / 'Modern'] or actual != expected:
        raise ValueError('unexpected files in scripted image')
    return {'Modern': actual, 'image': digest((folder / 'TempleOS.IMG').read_bytes()),
            'sdk': digest((Path(ui.ROOT) / ui.SDK).read_bytes()),
            'workspace': {'tos.rs': digest((Path(ui.ROOT) / 'tools/sdk/tos.rs').read_bytes())},
            'mock': [digest(step.encode()) for step in ui.LOCAL_SCRIPT]}


def local():
    """Trusted AD15 fixture only. Never install or launch the build result."""
    import test_ad15_ui as ui
    folder = OUT / 'scripted'
    folder.mkdir(parents=True, exist_ok=True)
    old = ui.shot('panel-build-local')
    ui.OUT = ui.ad15.OUT = ui.ad17w.OUT = str(folder)
    ui.ad15.DISK = 'target/ad24guest/scripted/disk.img'
    ui.ad15.DRIVE = ui.ad15.DRIVE.replace(ui.DISK, ui.ad15.DISK)
    keys = ui.KEYS_LOCAL.replace(old, ui.shot('panel-build-local'))
    (folder / 'panel-build-local.ppm').unlink(missing_ok=True)
    for name in ('KERNEL_NIC', 'KERNEL_IOMMU', 'TOS_QEMU_ARGS'):
        os.environ.pop(name, None)

    def scripted(req):
        if req['messages'][0]['content'].split('\n')[0] != ui.PROMPT_LOCAL:
            return '@done refused', 'unexpected task'
        return ui.script(req)

    srv = ui.model_server.Server(script=scripted)
    cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ui.ad15.MODEL}\n'
    print('Scripted local mock only, restrict=off, no remote build service', flush=True)
    ui.ad15.install('-accel whpx -cpu host', cfg)
    sizes = ui.build(confirmation=True)
    wasi = ui.ad17w.build()
    build = (folder / 'Build.ELF').read_bytes()
    sizes['local'] = ' '.join(f'{len(d)} {ui.ad15.zlib.crc32(d):08x}' for d in (wasi, build))
    # Local expects the panel and agent installed by first. Quit before submitting a task.
    setup = ui.AGENT_BUTTON + 'Check\n' + ui.wait('panel agent agent work waiting no task yet') + ui.key('ctrl-q')
    dummy = '00' * 32
    first = ui.boot('first', sizes, dummy, setup)
    if 'sup AgentPanel exit 0' not in first or srv.log:
        raise SystemExit('unexpected AD15 setup or model traffic')
    log = ui.boot('local', sizes, dummy, keys)
    manifest = scripted_inputs(folder, ui, sizes, dummy)
    (folder / 'inputs.json').write_text(json.dumps(manifest, indent=2) + '\n', encoding='ascii', newline='\n')
    bad = ui.judge_local(log, srv.log)
    print('scripted responses', srv.log)
    if bad:
        raise SystemExit(str(bad))
    print('AD15 scripted local build PASS')


if __name__ == '__main__':
    if sys.argv[1:] not in ([], ['--host'], ['--probe']):
        raise SystemExit('usage: test_ad24_guest.py [--host | --probe]')
    host()
    if sys.argv[1:] == ['--probe']:
        sys.exit(0 if probe() else 1)
    if not sys.argv[1:]:
        local()
