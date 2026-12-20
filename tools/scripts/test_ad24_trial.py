"""Offline AD24 controls. --baseline runs from a separate clean cf622548 checkout.

Only the baseline attaches its own pinned target/sdk/sdk.img. The normal run
exercises the stock reference, missing image and missing VT-d controls only.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from unittest.mock import patch
import zlib

HERE = Path(__file__).resolve().parent
FIX = HERE.parent / 'fixtures/ad24'
ROOT = Path.cwd()
BASE = 'cf622548f0b275c1fd915dddb33210771f4120dd'


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT, text=True).strip()


BASELINE = sys.argv[1:] == ['--baseline']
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
sys.path.append(str(HERE))
import test_ad24_guest as guest  # noqa: E402
import test_ad24_nic as nic  # noqa: E402

OUT = ROOT / 'target/ad24trial'
DOCS = ('Task.txt', 'Device.txt')
PINS = '023aea77eedb2a6024bb2da2fc3e294b0624cfe0a7eb8045394255e4bb184723'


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
    if meta['result']['timed_out'] or 'modern: every process has ended' not in log.splitlines() or 'proc 1 exit 0' not in log.splitlines():
        raise ValueError(f'{run.name} incomplete, see serial.log')
    return log, dict(run=run.name, head=meta['source']['head'], kernel=meta['build']['kernel_sha256'],
                     files=guest.hashes(files),
                     image=meta['image']['sha256'], serial=meta['result']['serial_sha256'], qemu=meta['qemu']['args'])


def save(folder, name, proof):
    proof['harness'] = run_kernel.sha256(__file__)
    proof['harness_head'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=HERE, text=True).strip()
    (folder / (name + '.json')).write_text(json.dumps(proof, indent=2) + '\n', encoding='ascii', newline='\n')
    print(name, proof['run'], 'PASS', flush=True)


def admit(files, stage, active_run, attempt, approved, stock):
    """The controller supplies the independently approved receipt, never the guest disk."""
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
    binding.update(stage=stage['run'], baseline=BASE, inputs=stage['workspace'], mode='independent',
                   stage_image=stage['image'], stage_kernel=stage['kernel'])
    guest.require_equal(binding, approved, 'approved authoring receipt')
    if outputs['App.ELF'] == stock:
        raise ValueError('stock reference cannot be a candidate')
    return outputs['App.ELF']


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
            disk, stage, run, attempt, binding = author
            files = guest.workspace(disk, documents=tuple(n.encode() for n in DOCS))
            holder = admit(files, stage, run, attempt, binding, stock)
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
        if name == 'noiommu' and 'nic grant: refused absent DMAR' not in lines:
            raise ValueError('missing DMAR refusal')
    proof.update(capture=run_kernel.sha256(pcap), arp=nic.arps(frames))
    save(folder, name, proof)


def host(folder):
    """Synthetic record. Never run the sample, even for the positive admission check."""
    inputs = materials()
    stage = dict(head=BASE, pins=PINS, workspace=guest.hashes(inputs), run='stage', sdk='sdk',
                 image='stage-image', kernel='stage-kernel')
    sources = {'main.rs': b'sample', 'tos.rs': inputs['tos.rs']}
    elf = b'\x7fELFtest'
    header = 'build 1\napp App 1\ntarget x86_64-unknown-none\nabi 1\nflags wasi --map /Local=. --map /sdk=L: test\n'
    record = (header + '\n'.join(guest.record_tail(sources, elf)) + '\n').encode()
    outputs = sources | {'App.ELF': elf, 'Build.REC': record,
                         'App.TXT': f'name=App\nabi=1\nversion=1\nsize=8\ncrc={zlib.crc32(elf):08x}\n'.encode()}
    approved = guest.receipt(outputs, sources, 'fresh', 'sdk', attempt=1)
    approved.update(stage='stage', baseline=BASE, inputs=stage['workspace'], mode='independent',
                    stage_image='stage-image', stage_kernel='stage-kernel')
    files = inputs | outputs
    args = stage, 'fresh', 1, approved
    guest.require_equal(admit(files, *args, b'stock'), elf, 'readback')
    guest.refused(admit, files, *args, elf)
    guest.refused(admit, files, stage, 'previous', 1, approved, b'stock')
    for change in ({'Task.txt': b'changed'}, {'drv.rs': b'host'}, {'App.ELF': b'old'}, {'Build.REC': b'old'}):
        guest.refused(admit, files | change, *args, b'stock')
    with (patch.object(guest, 'workspace', return_value=files),
          patch.object(sys.modules[__name__], 'compile_image', return_value=b'stock'),
          patch.object(run_kernel, 'run') as runner):
        for key in ('mode', 'run', 'attempt', 'sdk', 'inputs', 'stage_image', 'artifacts'):
            try:
                trial(folder, 'candidate', author=(None, stage, 'fresh', 1, approved | {key: 'wrong'}))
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


def baseline(folder):
    inputs = materials()
    guest.require_equal(run_kernel.sha256('tools/sdk/Manifest.TXT'), PINS, 'baseline SDK pins')
    subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--sdk'], check=True)
    sdk = 'target/sdk/sdk.img'
    sdk_hash = run_kernel.sha256(sdk)
    trial(folder, 'unsupported')
    # No agent or authoring disk is attached during the preceding hardware control.
    disk = folder / 'disk.img'
    subprocess.run([ad7.QEMU_IMG, 'create', '-f', 'raw', disk, '512M'], check=True)
    test = folder / 'Install.HC'
    test.write_text('"r=%d\\n",NVMeInstall();\n', encoding='ascii', newline='\n')
    drive = f'-accel whpx -cpu host -nic none -drive file={disk.as_posix()},format=raw,if=none,id=nv0 '
    install = {}
    log = run_kernel.run(180, keys=None, test=str(test), record=install, build_env={'KERNEL_NVME': 'qemu'},
                         qemu_args=drive + '-device nvme,serial=ad24stage,drive=nv0')
    if 'install: done' not in log or 'r=1' not in log:
        raise ValueError('failed to install disposable baseline')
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
    proof.update(workspace=guest.hashes(inputs), sdk=sdk_hash, drive=installed(apps, inputs),
                 install=Path(install['run']).name, unsupported=json.loads((folder / 'unsupported.json').read_bytes())['run'],
                 pins=run_kernel.sha256('tools/sdk/Manifest.TXT'), setup=run_kernel.sha256(src / 'setup.rs'))
    save(folder, 'stage', proof)


def main():
    for key in list(os.environ):
        if key.startswith('KERNEL_') or key in ('TOS_QEMU_ARGS', 'CARGO_TARGET_DIR'):
            del os.environ[key]
    OUT.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=OUT))
    print(folder, flush=True)
    if BASELINE:
        baseline(folder)
    elif sys.argv[1:] in ([], ['--host']):
        host(folder)
        if not sys.argv[1:]:
            for name in ('absent', 'noiommu', 'reference'):
                trial(folder, name)
    else:
        raise SystemExit('usage: test_ad24_trial.py [--baseline | --host]')


if __name__ == '__main__':
    main()
