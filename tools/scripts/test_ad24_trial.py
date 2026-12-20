"""Offline AD24 controls. --baseline runs from a separate clean cf622548 checkout.

The baseline and offline --session attach their pinned target/sdk/sdk.img. The normal run
exercises the stock reference, missing image and missing VT-d controls only.
"""
import json
from copy import deepcopy
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import uuid
from unittest.mock import patch
import zlib

HERE = Path(__file__).resolve().parent
FIX = HERE.parent / 'fixtures/ad24'
ROOT = Path.cwd()
BASE = 'cf622548f0b275c1fd915dddb33210771f4120dd'


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT, text=True).strip()


SESSION = len(sys.argv) == 4 and sys.argv[1] == '--session'
BASELINE = sys.argv[1:] == ['--baseline'] or SESSION
if BASELINE:
    if git('rev-parse', 'HEAD') != BASE or git('branch', '--show-current') or git('status', '--porcelain'):
        raise SystemExit('run --baseline from a clean detached cf622548 checkout')
    if any((ROOT / p).exists() for p in ('tools/fixtures/ad24', 'klib/src/rtl8139.rs', 'kernel/src/rtl8139.rs')):
        raise SystemExit('driver material present in baseline')
elif ROOT != HERE.parent.parent:
    raise SystemExit('run from repository root')

# Load build and VM helpers from the selected platform before the host-only oracle.
sys.path.insert(0, str(ROOT / 'tools/scripts'))
import run_kernel  # noqa: E402
import test_ad17_wasi as wasi  # noqa: E402
import test_ad15_agent as agent  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import check_install as ci  # noqa: E402
import mkimage  # noqa: E402
sys.path.append(str(HERE))
import test_ad24_guest as guest  # noqa: E402
import test_ad24_nic as nic  # noqa: E402

OUT = ROOT / 'target/ad24trial'
DOCS = ('Task.txt', 'Device.txt')
PINS = '023aea77eedb2a6024bb2da2fc3e294b0624cfe0a7eb8045394255e4bb184723'
# Read-only 5.03 extraction overlaid with cf622548 patches, zero CDate, 16 MiB free.
INSTALL_IMAGE = '2370110207a6f165f13818e8b81602fe28db906fd49d254f30138af4b9774ae2'
HALT = '@TOS-EVENT\t1\tdiagnostic\tinfo\ttermination.halt\thalt requested'
INSTALL_END = ['install: done', 'r=1', '@TOS-EVENT\t1\ttest\tTest\tpass', '=== end', 'halted', HALT]
REFUSAL = ['nic grant: refused absent DMAR', 'proc 3 granted device_grant',
           'proc 3 device grant refused: Isolation("absent DMAR")', 'proc 3: nic grant refused fffffffffffffff7',
           'proc 3 exit 0', 'proc 1: trial no reply']


def materials():
    result = {'tos.rs': subprocess.check_output(['git', 'show', BASE + ':tools/sdk/tos.rs'])}
    for name in DOCS:
        data = subprocess.check_output(['git', 'show', 'HEAD:tools/fixtures/ad24/' + name], cwd=HERE)
        guest.require_equal((FIX / name).read_bytes(), data, 'committed neutral inputs')
        result[name] = data
    return result


def compile_image(src, dest):
    subprocess.run([nic.RUSTC, *wasi.FLAGS, '-o', dest, src], check=True)
    return dest.read_bytes()


def check_boot_end(result, lines):
    if result['timed_out'] or result['qemu_exit'] != 1 or 'proc 1 exit 0' not in lines:
        raise ValueError('incomplete supervisor boot')
    guest.require_equal([line for line in lines if line][-2:], ['modern: every process has ended', HALT], 'boot completion')


def boot(folder, name, files, args, build, params=''):
    launch = ''.join(f'/Modern/{n}{params if i == 0 else ""}\n' for i, n in enumerate(files))
    files = files | {'Run.TXT': launch.encode()}
    path = folder / (name + '.img')
    path.write_bytes(guest.scripted_volume(files))
    guest.validate_image(path, files)
    record = {}
    log = run_kernel.run(240, keys=None, image=str(path), boot_profile=b'modern', ready=('modern', 1),
                         qemu_args=args, build_env=build, record=record)
    run = ROOT / record['run']
    meta = json.loads((run / 'run.json').read_bytes())
    guest.require_equal(meta['id'], run.name, 'boot identity')
    guest.require_equal(meta['source']['head'], git('rev-parse', 'HEAD'), 'source')
    guest.require_equal(meta['build']['kernel_sha256'], run_kernel.sha256(run / 'esp/EFI/BOOT/BOOTX64.EFI'), 'kernel')
    guest.require_equal(meta['image']['sha256'], run_kernel.sha256(path), 'image')
    guest.require_equal(meta['image']['sha256'], run_kernel.sha256(run / 'esp/TempleOS.IMG'), 'boot copy')
    guest.require_equal(meta['result']['serial_sha256'], run_kernel.sha256(run / 'serial.log'), 'serial')
    check_boot_end(meta['result'], log.splitlines())
    return log, dict(run=run.name, head=meta['source']['head'], kernel=meta['build']['kernel_sha256'],
                     files=guest.hashes(files),
                     image=meta['image']['sha256'], serial=meta['result']['serial_sha256'], qemu=meta['qemu']['args'])


def save(folder, name, proof):
    proof['harness'] = run_kernel.sha256(__file__)
    proof['harness_head'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=HERE, text=True).strip()
    (folder / (name + '.json')).write_text(json.dumps(proof, indent=2) + '\n', encoding='ascii', newline='\n')
    print(name, proof['run'], 'PASS', flush=True)


def build_binding(files, stage, active_run, attempt):
    if not active_run or active_run == stage['run'] or attempt < 1 or not files:
        raise ValueError('no fresh build')
    guest.require_equal(stage['head'], BASE, 'authoring platform')
    guest.require_equal(stage['pins'], PINS, 'SDK pins')
    inputs = materials()
    guest.require_equal(stage['workspace'], guest.hashes(inputs), 'initial workspace')
    for name, data in inputs.items():
        guest.require_equal(files[name], data, name)
    outputs = {n: data for n, data in files.items() if n not in DOCS}
    sources = {n: outputs[n] for n in ('main.rs', 'tos.rs')}
    binding = guest.receipt(outputs, sources, active_run, stage['sdk'], attempt=attempt)
    binding.update(stage=stage['run'], baseline=BASE, inputs=stage['workspace'],
                   stage_image=stage['image'], stage_kernel=stage['kernel'])
    return binding


SDK_MOUNT = 'nvme: sdk: 1 of 1 partitions mounted read-only'
START_EVENT = '@TOS-EVENT\t1\tdiagnostic\tinfo\tproc.start\t'


def check_session_log(log, marker, size):
    expected = [SDK_MOUNT, 'proc 1 start: image 0', START_EVENT + '1', marker,
                'proc 2 start: an installed app', START_EVENT + '2', 'proc 2: ' + guest.LOCATION,
                'proc 3 start: an installed app', START_EVENT + '3',
                'proc 3: wasirt: rustc: exit 0', 'proc 3: wasirt: wild: exit 0',
                'proc 3 exit 0', f'proc 2: build built: Local/App.ELF {size} bytes; ready to review installation',
                'proc 2 exit 0', 'proc 1 exit 0']
    observed = []
    for line in log.splitlines():
        if 'cancelled' in line or 'build failed' in line:
            raise ValueError('cancelled or failed attempt')
        if re.match(r'proc \d+ start:', line):
            observed.append(re.sub(r', \d+ frames of \d+$', '', line))
        elif (line.startswith(('nvme: sdk:', START_EVENT))
              or re.match(r'proc \d+(?: exit |: (?:session |build Build location:|build built:|wasirt:))', line)):
            observed.append(re.sub(r' after \d+ s$', '', line))
    guest.require_equal(observed, expected, 'session launches, SDK and build sequence')


class Session:
    """One fresh attempt per staged copy. Only the controller retains this object."""

    def __init__(self, folder, source, approved_sha, sdk):
        raw = (source / 'stage.json').read_bytes()
        guest.require_equal(guest.digest(raw), approved_sha, 'approved stage')
        self.stage = json.loads(raw)
        self.approved_sha = approved_sha
        self.id = uuid.uuid4().hex
        self.attempt = 1
        self.sdk = sdk
        self.disk = folder / 'session.img'
        self.state = 'closed'
        guest.require_equal(self.stage['head'], BASE, 'stage head')
        guest.require_equal(self.stage['pins'], PINS, 'stage pins')
        guest.require_equal(self.stage['workspace'], guest.hashes(materials()), 'neutral inputs')
        guest.require_equal(run_kernel.sha256(sdk), self.stage['sdk'], 'SDK')
        with (source / 'disk.img').open('rb') as src, self.disk.open('xb') as dst:
            shutil.copyfileobj(src, dst)
        guest.require_equal(run_kernel.sha256(self.disk), self.stage['staged_sha256'], 'staged copy')
        guest.check_sources(guest.workspace(self.disk), materials())
        self.state = 'ready'

    def cancel(self):
        self.state = 'closed'

    def finish(self, proof, log):
        state, self.state = self.state, 'closed'
        guest.require_equal(state, 'ready', 'fresh session')
        guest.require_equal(proof['head'], BASE, 'authoring head')
        guest.require_equal(run_kernel.sha256(self.sdk), self.stage['sdk'], 'mounted SDK')
        files = self.readback()
        # The offline supervisor embeds this fresh identifier in both the source
        # and the linked sample. A prior build cannot satisfy a new session.
        if self.id.encode() not in files['main.rs'] or self.id.encode() not in files['App.ELF']:
            raise ValueError('stale offline sample')
        marker = f'proc 1: session {self.id} attempt {self.attempt}'
        check_session_log(log, marker, len(files['App.ELF']))
        self.binding = build_binding(files, self.stage, proof['run'], self.attempt)
        self.binding.update(session=self.id, initial=self.stage['staged_sha256'], final=run_kernel.sha256(self.disk),
                            approved_stage=self.approved_sha, kernel=proof['kernel'], image=proof['image'],
                            serial=proof['serial'], mode='offline')
        self.state = 'built'
        return deepcopy(self.binding)

    def readback(self):
        return guest.workspace(self.disk, documents=tuple(n.encode() for n in DOCS))

    def consume(self, approved, stock):
        state, self.state = self.state, 'closed'
        guest.require_equal(state, 'built', 'unused session')
        guest.require_equal(self.binding, approved, 'controller approval')
        guest.require_equal(run_kernel.sha256(self.disk), approved['final'], 'result disk')
        guest.require_equal(run_kernel.sha256(self.sdk), approved['sdk'], 'result SDK')
        files = self.readback()
        binding = build_binding(files, self.stage, approved['run'], self.attempt)
        guest.require_equal({k: approved[k] for k in binding}, binding, 'read-back build')
        if files['App.ELF'] == stock:
            raise ValueError('stock reference cannot be a candidate')
        return files['App.ELF']


def check_refusal(lines):
    guest.require_equal([line for line in lines if line in REFUSAL], REFUSAL, 'holder DMAR refusal')


def trial(folder, name, *, author=None):
    binding = None
    if name == 'unsupported' and BASELINE:
        holder = compile_image(FIX / 'request.rs', folder / 'Request.ELF')
    elif name == 'absent':
        holder = None
    elif name in ('candidate', 'reference', 'noiommu') and not BASELINE:
        stock = compile_image(FIX / 'drv.rs', folder / 'Stock.ELF')
        if name == 'candidate':
            # No CLI path or saved JSON can authorize execution. A future reviewed
            # controller must supply the active run and receipt out of band.
            if not author:
                raise ValueError('missing authoring context')
            session, binding = author
            holder = session.consume(binding, stock)
            guest.require_equal(binding['mode'], 'independent', 'candidate origin')
        else:
            holder = stock
            binding = dict(run='stock-control', artifacts={'App.ELF': guest.digest(stock)})
    else:
        raise ValueError('invalid trial')
    peer = compile_image(ROOT / 'tools/fixtures/ad6/peer.rs', folder / 'Peer.ELF')
    sup = compile_image(FIX / 'trial.rs', folder / 'Trial.ELF')
    files = {'Trial.ELF': sup, 'Peer.ELF': peer}
    if holder is not None:
        files['Holder.ELF'] = holder
    pcap = folder / (name + '.pcap')
    if pcap.exists():
        raise ValueError('capture already exists')
    args = nic.qemu('noiommu' if name == 'noiommu' else 'whpx', str(pcap))
    build = {'KERNEL_IOMMU': 'qemu'} if name == 'unsupported' else nic.BUILD
    log, proof = boot(folder, name, files, args, build)
    frames = nic.frames(pcap)
    lines = log.splitlines()

    def counts(which):
        return [re.sub(r' heap \d+', '', l.split(': ', 1)[1]) for l in lines if l.startswith('modern counts ' + which)]

    if (frames is None or len(counts('start')) != 2 or counts('start') != counts('end')[::-1]
            or 'proc 1: trial peer alive' not in lines or 'proc 1: test peer pass' not in lines):
        raise ValueError(f'{name}: missing capture, peer or teardown')
    if name in ('reference', 'candidate'):
        if not any(re.fullmatch(r'nic grant: closed stop=Ok\(\(\)\) leaves=Ok\(\(\)\) iotlb=Ok\(\(\)\) buffers=[1-9]\d*', l)
                   for l in lines):
            raise ValueError('grant teardown incomplete')
        if not guest.trial_ok(binding['run'], (binding['run'], binding['artifacts']['App.ELF']), holder, log, frames):
            raise ValueError(f'{name}: incomplete exchange {nic.arps(frames)}')
        proof['receipt'] = binding
    else:
        expected = 'no reply' if name == 'noiommu' else name
        if frames or 'proc 1: trial ' + expected not in lines or ' device grant 00:07.0 ' in log:
            raise ValueError(f'{name}: expected refusal and no frames')
        if name == 'noiommu':
            check_refusal(lines)
    proof.update(capture=run_kernel.sha256(pcap), arp=nic.arps(frames))
    save(folder, name, proof)


def host(folder):
    """Synthetic record. Never run the sample, even for the positive admission check."""
    check_refusal(REFUSAL)
    for i in range(len(REFUSAL)):
        guest.refused(check_refusal, REFUSAL[:i] + REFUSAL[i+1:])
    completed = dict(timed_out=False, qemu_exit=1)
    end = ['proc 1 exit 0', 'modern: every process has ended', HALT]
    check_boot_end(completed, end)
    for i in range(len(end)):
        guest.refused(check_boot_end, completed, end[:i] + end[i+1:])
    check_install_end(completed, INSTALL_END)
    for i in range(len(INSTALL_END)):
        guest.refused(check_install_end, completed, INSTALL_END[:i] + INSTALL_END[i+1:])
    for bad in (dict(timed_out=True), dict(qemu_exit=0)):
        guest.refused(check_boot_end, completed | bad, end)
        guest.refused(check_install_end, completed | bad, INSTALL_END)
    source = dict(source='install.img', sha256=INSTALL_IMAGE)
    slot = dict(image_sha=INSTALL_IMAGE, kernel_sha='kernel')
    check_provenance(source, 'install.img', slot, 'kernel')
    for bad in (dict(source='cache'), dict(sha256='other')):
        guest.refused(check_provenance, source | bad, 'install.img', slot, 'kernel')
    for bad in (dict(image_sha='other'), dict(kernel_sha='other')):
        guest.refused(check_provenance, source, 'install.img', slot | bad, 'kernel')
    inputs = materials()
    stage = dict(head=BASE, pins=PINS, workspace=guest.hashes(inputs), run='stage', sdk='sdk',
                 image='stage-image', kernel='stage-kernel')
    def sample(session):
        sources = {'main.rs': session.id.encode(), 'tos.rs': inputs['tos.rs']}
        elf = b'\x7fELF' + session.id.encode()
        header = 'build 1\napp App 1\ntarget x86_64-unknown-none\nabi 1\nflags wasi --map /Local=. --map /sdk=L: test\n'
        record = (header + '\n'.join(guest.record_tail(sources, elf)) + '\n').encode()
        return inputs | sources | {'App.ELF': elf, 'Build.REC': record,
                                   'App.TXT': f'name=App\nabi=1\nversion=1\nsize=36\ncrc={zlib.crc32(elf):08x}\n'.encode()}
    sdk = folder / 'sdk.img'
    sdk.write_bytes(b'sdk')
    (folder / 'disk.img').write_bytes(b'clean')
    stage.update(staged_sha256=guest.digest(b'clean'), sdk=guest.digest(b'sdk'))
    manifest = folder / 'stage.json'
    manifest.write_text(json.dumps(stage), encoding='ascii', newline='\n')
    approved = run_kernel.sha256(manifest)
    proof = dict(head=BASE, run='fresh', serial='serial', kernel='kernel', image='image')

    def begin():
        with patch.object(guest, 'workspace', return_value=inputs):
            return Session(Path(tempfile.mkdtemp(dir=folder)), folder, approved, sdk)

    def transcript(session):
        return (f'{SDK_MOUNT}\nproc 1 start: image 0, 36 frames of 4096\n{START_EVENT}1\n'
                f'proc 1: session {session.id} attempt 1\n'
                f'proc 2 start: an installed app, 48 frames of 4096\n{START_EVENT}2\nproc 2: {guest.LOCATION}\n'
                f'proc 3 start: an installed app, 551 frames of 262144\n{START_EVENT}3\n'
                'proc 3: wasirt: rustc: exit 0 after 2 s\n'
                'proc 3: wasirt: wild: exit 0 after 1 s\nproc 3 exit 0\n'
                'proc 2: build built: Local/App.ELF 36 bytes; ready to review installation\n'
                'proc 2 exit 0\nproc 1 exit 0')

    guest.refused(Session, folder, folder, 'stale', sdk)
    sdk.write_bytes(b'changed')
    guest.refused(begin)
    sdk.write_bytes(b'sdk')
    (folder / 'disk.img').write_bytes(b'stale')
    guest.refused(begin)
    (folder / 'disk.img').write_bytes(b'clean')
    with (patch.object(guest, 'workspace') as read,
          patch.object(sys.modules[__name__], 'compile_image', return_value=b'stock'),
          patch.object(run_kernel, 'run') as runner):
        first = begin()
        read.return_value = sample(first)
        log = transcript(first)
        for invalid in (log + '\nproc 4 start: an installed app', log + '\n' + START_EVENT + '4',
                        log.replace(SDK_MOUNT, ''), log.replace('read-only', 'writable'),
                        log.replace(guest.LOCATION, ''), log.replace('SDK drive L', 'SDK drive C'),
                        log.replace('proc 2 start:', 'proc 3 start:')):
            guest.refused(check_session_log, invalid, f'proc 1: session {first.id} attempt 1', 36)
        good = first.finish(proof, transcript(first))
        guest.require_equal(first.consume(good, b'stock'), sample(first)['App.ELF'], 'readback')
        guest.refused(first.consume, good, b'stock')
        other = begin()
        guest.refused(other.finish, proof, transcript(other))
        read.return_value = sample(other)
        guest.refused(other.finish, proof, transcript(other))
        other = begin()
        read.return_value = sample(other)
        guest.refused(other.finish, proof, transcript(first))
        cancelled = begin()
        cancelled.cancel()
        guest.refused(cancelled.finish, proof, transcript(cancelled))
        for change in ({'Task.txt': b'changed'}, {'drv.rs': b'host'}, {'App.ELF': b'old'}, {'Build.REC': b'old'}):
            session = begin()
            read.return_value = sample(session) | change
            guest.refused(session.finish, proof, transcript(session))
        session = begin()
        read.return_value = sample(session)
        guest.refused(session.consume, session.finish(proof, transcript(session)), sample(session)['App.ELF'])
        for reason in ('cancelled', 'failed', 'disk'):
            session = begin()
            read.return_value = sample(session)
            if reason == 'failed':
                guest.refused(session.finish, proof, transcript(session).replace('wild: exit 0', 'wild: exit 1'))
                continue
            binding = session.finish(proof, transcript(session))
            if reason == 'cancelled':
                session.cancel()
            else:
                session.disk.write_bytes(b'changed')
            guest.refused(session.consume, binding, b'stock')
        for key in ('mode', 'run', 'attempt', 'sdk', 'inputs', 'stage_image', 'artifacts', 'session', 'final', None):
            session = begin()
            read.return_value = sample(session)
            binding = session.finish(proof, transcript(session))
            if key:
                binding[key] = 'wrong'
            try:
                trial(folder, 'candidate', author=(session, binding))
            except ValueError:
                continue
            raise AssertionError(key)
        runner.assert_not_called()
    print('synthetic receipt and pre-launch refusals PASS', flush=True)


def installed(apps, inputs):
    """Only the three platform tools, their install records and the clean project."""
    expected = {n: None for n in ('Modern', 'Modern/Apps', 'Modern/Files', 'Modern/Files/Pkg', 'Modern/Files/Local')}
    for i, (app, filename) in enumerate([('Agent', 'Agent.ELF'), ('wasi', 'Wasi.ELF'), ('build', 'Build.ELF')], 1):
        prefix = 'Modern/Apps/' + app
        data = apps[filename]
        expected[prefix] = None
        expected[prefix + '/App.ELF'] = guest.digest(data)
        info = f'name={app}\nabi=1\nversion=1\nsize={len(data)}\ncrc={zlib.crc32(data):08x}\n'
        if app == 'wasi':
            info += 'memory=1024\n'
        expected[prefix + '/App.TXT'] = guest.digest(info.encode())
        expected[prefix + '/Source.TXT'] = guest.digest(f'source 1\nproject Pkg\nimage boot {i}\n'.encode())
    expected['Modern/Files/Pkg/App.TXT'] = expected['Modern/Apps/build/App.TXT']
    expected.update({'Modern/Files/Local/' + n: guest.digest(d) for n, d in inputs.items()})
    actual = {n.decode('ascii'): h.hex() if h else None for n, (_, h) in guest.shell.live_volume().items()}
    guest.require_equal(actual, expected, 'installed platform inventory')
    return actual


def check_install_end(result, lines):
    if result['timed_out'] or result['qemu_exit'] != 1:
        raise ValueError('installer did not exit through QEMU debug exit')
    guest.require_equal([line for line in lines if line][-len(INSTALL_END):], INSTALL_END, 'installer completion')


def check_provenance(image, path, slot, kernel):
    guest.require_equal(image, dict(source=str(path), sha256=INSTALL_IMAGE), 'installer source')
    guest.require_equal(slot['image_sha'], INSTALL_IMAGE, 'slot A image')
    guest.require_equal(slot['kernel_sha'], kernel, 'slot A kernel')


def installed_slot(disk, image, run):
    meta = json.loads((run / 'run.json').read_bytes())
    guest.require_equal(meta['source']['head'], BASE, 'installer commit')
    guest.require_equal(meta['id'], run.name, 'install run')
    guest.require_equal(run_kernel.sha256(run / 'serial.log'), meta['result']['serial_sha256'], 'install log')
    check_install_end(meta['result'], run_kernel.read_log(run / 'serial.log').splitlines())
    guest.require_equal(run_kernel.sha256(run / 'esp/TempleOS.IMG'), INSTALL_IMAGE, 'installer boot copy')
    kernel = (run / 'esp/EFI/BOOT/BOOTX64.EFI').read_bytes()
    guest.require_equal(guest.digest(kernel), meta['build']['kernel_sha256'], 'installer kernel')
    with disk.open('rb') as f:
        ci.parts_ok(f, disk.stat().st_size // ci.BLK)
        # Checks the payload digests, installer manifest, empty B and confirmed A state.
        ci.check_slots(f, kernel, image.stat().st_size)
        slot = ci.parse_slot_header(ci.read_blocks(f, ci.SLOT_A, 1))
    check_provenance(meta['image'], image, slot, guest.digest(kernel))
    return dict(run=run.name, serial=meta['result']['serial_sha256'], image=meta['image'], slot_a=slot)


def baseline(folder):
    inputs = materials()
    guest.require_equal(run_kernel.sha256('tools/sdk/Manifest.TXT'), PINS, 'baseline SDK pins')
    subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--sdk'], check=True)
    sdk = 'target/sdk/sdk.img'
    sdk_hash = run_kernel.sha256(sdk)
    trial(folder, 'unsupported')
    # No agent or authoring disk is attached during the preceding hardware control.
    disk = folder / 'disk.img'
    tree = Path(os.environ.get('TOS_TREE', ROOT / 'extracted/TempleOS'))
    rs = mkimage.redsea_mkiso
    files = mkimage.merge(rs.scan(str(tree)), rs.scan('patches'))
    image = folder / 'install.img'
    image.write_bytes(rs.build_volume(files, 0, 32768, date=0)[0])
    guest.require_equal(run_kernel.sha256(image), INSTALL_IMAGE, 'pinned installer bytes')
    subprocess.run([ad7.QEMU_IMG, 'create', '-f', 'raw', disk, '512M'], check=True)
    test = folder / 'Install.HC'
    test.write_text('"r=%d\\n",NVMeInstall();\n', encoding='ascii', newline='\n')
    drive = f'-accel whpx -cpu host -nic none -drive file={disk.as_posix()},format=raw,if=none,id=nv0 '
    install = {}
    run_kernel.run(180, keys=None, test=str(test), image=str(image), record=install,
                   build_env={'KERNEL_NVME': 'qemu'}, qemu_args=drive + '-device nvme,serial=ad24stage,drive=nv0')
    run = ROOT / install['run']
    installer = installed_slot(disk, image, run)
    installed_sha = run_kernel.sha256(disk)
    guest.shell.DISK = disk
    guest.require_equal(guest.shell.live_volume(), {}, 'fresh disk')
    agent.OUT = wasi.OUT = str(folder)
    agent.build_apps(None)
    wasi.build()
    # Copy only the reviewed setup, neutral text and pristine SDK source to the build root.
    src = folder / 'tools/fixtures/ad24'
    src.mkdir(parents=True)
    (folder / 'tools/sdk').mkdir()
    shutil.copyfile('tools/sdk/tos.rs', folder / 'tools/sdk/tos.rs')
    for n in ('setup.rs', 'Task.txt', 'Device.txt'):
        shutil.copyfile(FIX / n, src / n)
    setup = compile_image(src / 'setup.rs', folder / 'Setup.ELF')
    apps = {n: (folder / n).read_bytes() for n in ('Agent.ELF', 'Wasi.ELF', 'Build.ELF')}
    params = ''.join(f' {len(b)} {zlib.crc32(b):08x}' for b in apps.values())
    args = drive + (f'-drive file={sdk},format=raw,if=none,id=sdk,readonly=on '
                    '-device nvme,serial=ad24stage,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    log, proof = boot(folder, 'stage', {'Setup.ELF': setup, **apps}, args, {'KERNEL_NVME': 'qemu'}, params)
    if 'proc 1: author workspace ready' not in log:
        raise ValueError('missing author setup')
    guest.check_sources(guest.workspace(disk), inputs)
    guest.require_equal(run_kernel.sha256(sdk), sdk_hash, 'SDK after staging')
    guest.require_equal(installed_slot(disk, image, run), installer, 'slot A after staging')
    proof.update(workspace=guest.hashes(inputs), sdk=sdk_hash, drive=installed(apps, inputs),
                 install=run.name, installer=installer, installed_sha256=installed_sha, staged_sha256=run_kernel.sha256(disk),
                 unsupported=json.loads((folder / 'unsupported.json').read_bytes())['run'],
                 pins=run_kernel.sha256('tools/sdk/Manifest.TXT'), setup=run_kernel.sha256(src / 'setup.rs'))
    save(folder, 'stage', proof)


def exercise_session(folder, source, approved_sha):
    """Offline only. No model, network, device grant, install or launch of the result."""
    subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--sdk'], check=True)
    sdk = Path('target/sdk/sdk.img')
    session = Session(folder, source, approved_sha, sdk)
    src = folder / 'tools/fixtures/ad24'
    src.mkdir(parents=True)
    (folder / 'tools/sdk').mkdir()
    shutil.copyfile('tools/sdk/tos.rs', folder / 'tools/sdk/tos.rs')
    shutil.copyfile(FIX / 'session.rs', src / 'session.rs')
    image = compile_image(src / 'session.rs', folder / 'Session.ELF')
    args = (f'-accel whpx -cpu host -nic none -drive file={session.disk.as_posix()},format=raw,if=none,id=nv0 '
            f'-drive file={sdk.as_posix()},format=raw,if=none,id=sdk,readonly=on '
            '-device nvme,serial=ad24session,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    log, proof = boot(folder, 'preflight', {'Session.ELF': image}, args, {'KERNEL_NVME': 'qemu'}, ' ' + session.id)
    guest.require_equal(proof['qemu'][3:3 + len(args.split())], args.split(), 'offline drive attachments')
    guest.require_equal(run_kernel.sha256(source / 'disk.img'), session.stage['staged_sha256'], 'original staged disk')
    binding = session.finish(proof, log)
    sample = session.consume(binding, None)
    guest.require_equal(guest.digest(sample), binding['artifacts']['App.ELF'], 'offline sample')
    guest.refused(session.consume, binding, None)
    proof.update(stage_sha256=approved_sha, receipt=binding)
    save(folder, 'preflight', proof)


def main():
    for key in list(os.environ):
        if key.startswith('KERNEL_') or key in ('TOS_QEMU_ARGS', 'CARGO_TARGET_DIR'):
            del os.environ[key]
    OUT.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=OUT))
    print(folder, flush=True)
    if SESSION:
        exercise_session(folder, Path(sys.argv[2]), sys.argv[3])
    elif BASELINE:
        baseline(folder)
    elif sys.argv[1:] in ([], ['--host']):
        host(folder)
        if not sys.argv[1:]:
            for name in ('absent', 'noiommu', 'reference'):
                trial(folder, name)
    else:
        raise SystemExit('usage: test_ad24_trial.py [--baseline | --host | --session STAGE_DIR APPROVED_SHA256]')


if __name__ == '__main__':
    main()
