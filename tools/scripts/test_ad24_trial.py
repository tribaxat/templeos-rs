"""AD24 controls. --provider-once, --plan-build and --plan-session can consume provider allowance.

The baseline and offline --session attach their pinned target/sdk/sdk.img. The normal run
exercises the stock reference, missing image and missing VT-d controls only.
--candidate runs a reviewed --plan-build or --plan-session result behind VT-d and contacts no provider.
"""
import http.client
import importlib.util
import ipaddress
import select
import socket
import multiprocessing
from multiprocessing.connection import wait
import time
import ssl
import json
from contextlib import closing, contextmanager, ExitStack
from copy import copy, deepcopy
from enum import IntEnum
import sqlite3
import stat
import struct
from functools import partial
from itertools import count
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from threading import Event, Lock, Thread
import uuid
import zipfile
from unittest.mock import MagicMock, Mock, patch
import zlib

HERE = Path(__file__).resolve().parent
FIX = HERE.parent / 'fixtures/ad24'
ROOT = Path.cwd()
BASE = 'cf622548f0b275c1fd915dddb33210771f4120dd'


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT, text=True).strip()


def operator_requested(args):
    return (len(args) == 5 and args[0] == '--plan-operator'
            and args[4] == '--authorize-sign-in-only')


def candidate_requested(args):
    return (len(args) == 6 and args[0] == '--candidate'
            and args[5] == '--authorize-candidate-trial')


def work_requested(args):
    return (len(args) == 5 and args[0] == '--plan-session'
            and args[4] == '--authorize-work-session')


SESSION = len(sys.argv) == 4 and sys.argv[1] == '--session'
PREFLIGHT = len(sys.argv) == 4 and sys.argv[1] == '--plan-preflight'
WORK = work_requested(sys.argv[1:])
BUILD = WORK or (len(sys.argv) == 6 and sys.argv[1] == '--plan-build' and sys.argv[5] == '--authorize-one-local-build')
OPERATOR = BUILD or operator_requested(sys.argv[1:])
PANEL = OPERATOR or (len(sys.argv) == 5 and sys.argv[1] in ('--plan-panel', '--plan-rehearse', '--plan-build-rehearse',
                                                           '--plan-session-rehearse'))
if PREFLIGHT or PANEL:
    # Set before importing either checkout's helpers. Their Cargo calls inherit
    # the process environment or copy it for SDK, Author, kernel and selector.
    os.environ['CARGO_NET_OFFLINE'] = 'true'
PLAN = PREFLIGHT or (len(sys.argv) == 4 and sys.argv[1] == '--plan-mock')
ONCE = len(sys.argv) == 6 and sys.argv[1] == '--provider-once'
CANDIDATE = candidate_requested(sys.argv[1:])
PROVIDER = ONCE or (len(sys.argv) in (4, 5) and sys.argv[1] == '--provider-mock')
REVIEWED = sys.argv[5] if CANDIDATE else sys.argv[-1] if PROVIDER and len(sys.argv) >= 5 else None
BASELINE = sys.argv[1:] == ['--baseline'] or SESSION or PROVIDER or PLAN
if BASELINE:
    if git('rev-parse', 'HEAD') != BASE or git('branch', '--show-current') or git('status', '--porcelain'):
        raise SystemExit('run --baseline from a clean detached cf622548 checkout')
    if any((ROOT / p).exists() for p in ('tools/fixtures/ad24', 'klib/src/rtl8139.rs', 'kernel/src/rtl8139.rs')):
        raise SystemExit('driver material present in baseline')
elif ROOT != HERE.parent.parent:
    raise SystemExit('run from repository root')

def verified_harness(expected):
    def host_git(*args):
        return subprocess.check_output(['git', *args], cwd=HERE, text=True).strip()

    if (not re.fullmatch('[0-9a-f]{40}', expected) or host_git('rev-parse', 'HEAD') != expected
            or host_git('status', '--porcelain')
            or host_git('hash-object', '--no-filters', __file__) != host_git('rev-parse', 'HEAD:tools/scripts/test_ad24_trial.py')):
        raise ValueError('unverified host harness')
    return expected


# Also runs on spawn, before importing host helpers.
if REVIEWED is not None:
    verified_harness(REVIEWED)

# Load build and VM helpers from the selected platform before the host-only oracle.
sys.path.insert(0, str(ROOT / 'tools/scripts'))
import run_kernel  # noqa: E402
import test_ad17_wasi as wasi  # noqa: E402
import test_ad15_agent as agent  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import check_install as ci  # noqa: E402
import mkimage  # noqa: E402
# The detached platform imports its own legacy model_server via test_ad15_agent.
# Load the strict host fixture from the reviewed harness, leaving guest helpers pinned.
spec = importlib.util.spec_from_file_location('trial_model', HERE / 'model_server.py')
model_server = importlib.util.module_from_spec(spec)
with patch.object(sys, 'path', sys.path.copy()):
    spec.loader.exec_module(model_server)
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


def compile_image(src, dest, *flags, cwd=None):
    subprocess.run([nic.RUSTC, *wasi.FLAGS, *flags, '-o', dest, src], check=True, cwd=cwd)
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
    log = run_kernel.run(480 if name == 'provider' else 240, keys=None, image=str(path), boot_profile=b'modern', ready=('modern', 1),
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


def save(folder, name, proof, *, snapshot=None):
    if snapshot is None:
        proof['harness'] = run_kernel.sha256(__file__)
        proof['harness_head'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=HERE, text=True).strip()
    else:
        proof['harness_head'], proof['harness'] = snapshot
    if REVIEWED is not None:
        guest.require_equal(proof['harness_head'], verified_harness(REVIEWED), 'reviewed harness')
    (folder / (name + '.json')).write_text(json.dumps(proof, indent=2) + '\n', encoding='ascii', newline='\n')
    status = 'PASS'
    if name in ('plan-operator', 'plan-build', 'plan-session') and proof['operator_outcome'] != 'ready-revoked':
        status = proof['operator_outcome']
    print(name, proof['run'], status, flush=True)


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
END_EVENT = '@TOS-EVENT\t1\tdiagnostic\tinfo\tproc.end\t'


def check_session_log(log, marker, size):
    expected = [SDK_MOUNT, 'proc 1 start: image 0', START_EVENT + '1', marker,
                'proc 2 start: an installed app', START_EVENT + '2', 'proc 2: ' + guest.LOCATION,
                'proc 3 start: an installed app', START_EVENT + '3',
                'proc 3: wasirt: rustc: exit 0', 'proc 3: wasirt: wild: exit 0',
                'proc 3 exit 0', f'proc 2: build built: Local/App.ELF {size} bytes; ready to review installation',
                'proc 2 exit 0', 'proc 1 exit 0']
    check_processes(log, expected)


def check_processes(log, expected, *notices, all_agent=False):
    observed = []
    for line in log.splitlines():
        if 'cancelled' in line or 'build failed' in line:
            raise ValueError('cancelled or failed attempt')
        if re.match(r'proc \d+ start:', line):
            observed.append(re.sub(r', \d+ frames of \d+$', '', line))
        elif all_agent and line.startswith('proc 1: agent '):
            observed.append(line)
        elif (line.startswith(('nvme: sdk:', START_EVENT, 'app install:'))
              or re.match(r'proc \d+(?: exit |: (?:session |build Build location:|build built:|wasirt:|agent (?:tool|result|exchange) ))', line)):
            observed.append(re.sub(r' after \d+ s$', '', line))
    for n, notice in enumerate(notices, 1):
        # The supervisor drains Agent stdout independently of kernel events.
        # Remove one notice inside its own exchange, preserving all other order.
        exchange = next(line for line in expected if line.split()[:5] == ['proc', '1:', 'agent', 'exchange', str(n)])
        start = observed.index(exchange) + 1
        end = observed.index(f'proc 1: agent result {n} success', start)
        observed.pop(observed.index(notice, start, end))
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
        self.admission = Lock()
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
        with self.admission:
            self.state = 'closed'

    def finish(self, proof, log, protocol=None):
        state, self.state = self.state, 'closed'
        guest.require_equal(state, 'ready', 'fresh session')
        guest.require_equal(proof['head'], BASE, 'authoring head')
        guest.require_equal(run_kernel.sha256(self.sdk), self.stage['sdk'], 'mounted SDK')
        files = self.readback()
        # The offline supervisor embeds this fresh identifier in both the source
        # and the linked sample. A prior build cannot satisfy a new session.
        if protocol is None and (self.id.encode() not in files['main.rs'] or self.id.encode() not in files['App.ELF']):
            raise ValueError('stale offline sample')
        marker = f'proc 1: session {self.id} attempt {self.attempt}'
        if protocol is None:
            check_session_log(log, marker, len(files['App.ELF']))
        else:
            protocol.verify(self, log, marker, files)
        self.binding = build_binding(files, self.stage, proof['run'], self.attempt)
        self.binding.update(session=self.id, initial=self.stage['staged_sha256'], final=run_kernel.sha256(self.disk),
                            approved_stage=self.approved_sha, kernel=proof['kernel'], image=proof['image'],
                            serial=proof['serial'], mode='offline')
        if protocol is not None:
            self.binding.update(mode=protocol.mode, exchanges=deepcopy(protocol.events),
                                submission=deepcopy(protocol.submission))
        self.state = 'built'
        return deepcopy(self.binding)

    def readback(self):
        return guest.workspace(self.disk, documents=tuple(n.encode() for n in DOCS))

    def consume(self, approved, stock):
        state, self.state = self.state, 'closed'
        guest.require_equal(state, 'built', 'unused session')
        if self.binding['mode'] in ('plan-mock', 'plan-preflight'):
            raise ValueError('synthetic plan build is never a candidate')
        guest.require_equal(self.binding, approved, 'controller approval')
        guest.require_equal(run_kernel.sha256(self.disk), approved['final'], 'result disk')
        guest.require_equal(run_kernel.sha256(self.sdk), approved['sdk'], 'result SDK')
        files = self.readback()
        binding = build_binding(files, self.stage, approved['run'], self.attempt)
        guest.require_equal({k: approved[k] for k in binding}, binding, 'read-back build')
        if files['App.ELF'] == stock:
            raise ValueError('stock reference cannot be a candidate')
        return files['App.ELF']


class Candidate:
    """One independently reviewed build or session receipt, consumed at most once by this controller.

    The operator retains the receipt's SHA-256 from its review. Nothing in the
    build directory can choose the stage, the attempt or the executable.
    """

    def __init__(self, stage_dir, build_dir, approved_sha):
        equal = guest.require_equal
        found = [n for n in ('plan-build.json', 'plan-session.json') if (build_dir / n).exists()]
        equal(len(found), 1, 'single build receipt')
        work = found == ['plan-session.json']
        raw = (build_dir / found[0]).read_bytes()
        equal(guest.digest(raw), approved_sha, 'reviewed build receipt')
        receipt = json.loads(raw)
        equal(receipt['run'], build_dir.name, 'receipt run directory')
        # A session may take any number of exchanges. A build response is a single one.
        requests = receipt['source_requests']
        equal(type(requests) is int and requests >= 1, True, 'source request count')
        equal({k: receipt[k] for k in ('operator_outcome', 'synthetic', 'approved', 'source_requests', 'model')},
              dict(operator_outcome='ready-revoked', synthetic=False, approved=True,
                   source_requests=requests if work else 1, model=PLAN_MODEL), 'one live approved build')
        session = {}
        if work:
            equal(type(receipt['last_build']), dict, 'last build')
            session = dict(work_session=True, renewals=receipt['renewals'], last_build=receipt['last_build'],
                           files=receipt['records'] | {'main.rs': receipt['binding']['sources']['main.rs']})
            equal({k: receipt['last_build'][k] for k in ('tool', 'status', 'exit')},
                  dict(tool='build', status='success', exit='0'), 'successful last build')
        attempt = json.loads((build_dir / 'attempt.json').read_bytes())
        equal(attempt, dict(head=receipt['harness_head'], attempt=receipt['attempt'], synthetic=False, approved=True,
                            source_requests=requests, reported_built=True, terminal='revoked', forced=False,
                            outcome='ready-revoked', revocation='confirmed', serial=receipt['serial'],
                            author_failure=None, relay_failure=None, **session), 'confirmed attempt')
        equal(run_kernel.sha256(build_dir / 'serial.log'), receipt['serial'], 'attempt serial')
        stage = (stage_dir / 'stage.json').read_bytes()
        equal(guest.digest(stage), receipt['stage'], 'approved stage')
        self.stage = json.loads(stage)
        equal(receipt['initial'], self.stage['staged_sha256'], 'build started from the stage')
        self.disk, self.sdk = build_dir / 'session.img', build_dir / 'sdk.img'
        self.receipt, self.approved_sha = receipt, approved_sha
        files = self.readback()
        self.binding = dict(self.check(files), mode='independent', session=receipt['attempt'], receipt=approved_sha,
                            final=receipt['final'], harness_head=receipt['harness_head'], model=PLAN_MODEL)
        if work:
            records = guest.work_records(self.disk)
            equal(guest.hashes(records), session['files'], 'work records')
            equal(last_build(records), receipt['last_build'], 'last build record')
            records.pop('main.rs')
            check_records(records)
        self.state = 'built'

    def check(self, files):
        equal = guest.require_equal
        equal(run_kernel.sha256(self.disk), self.receipt['final'], 'build disk')
        equal(run_kernel.sha256(self.sdk), self.receipt['sdk'], 'build SDK')
        equal(self.receipt['sdk'], self.stage['sdk'], 'stage SDK')
        # build_binding requires the cf622548 stage, its pins, the neutral inputs and
        # exactly main.rs, tos.rs and the build outputs: no host driver source.
        binding = build_binding(files, self.stage, self.receipt['run'], 1)
        equal(binding, self.receipt['binding'], 'receipt binding')
        equal(binding['artifacts'], self.receipt['build'], 'receipt artifacts')
        return binding

    def readback(self):
        return guest.workspace(self.disk, documents=tuple(n.encode() for n in DOCS))

    def cancel(self):
        self.state = 'closed'

    def consume(self, approved, stock):
        state, self.state = self.state, 'closed'
        guest.require_equal(state, 'built', 'unused candidate')
        guest.require_equal(approved, self.binding, 'controller approval')
        files = self.readback()
        guest.require_equal(self.check(files), {k: approved[k] for k in self.receipt['binding']}, 'read-back build')
        if files['App.ELF'] == stock:
            raise ValueError('stock reference cannot be a candidate')
        return files['App.ELF']


def candidate_trial(folder, stage_dir, build_dir, approved_sha):
    candidate = Candidate(stage_dir, build_dir, approved_sha)
    # The same boot without the candidate must do nothing on the network. It runs
    # first, so a failed candidate still leaves its control behind.
    trial(folder, 'absent')
    control = json.loads((folder / 'absent.json').read_bytes())
    trial(folder, 'candidate', author=(candidate, deepcopy(candidate.binding)), control=control)


def check_refusal(lines):
    guest.require_equal([line for line in lines if line in REFUSAL], REFUSAL, 'holder DMAR refusal')


def trial(folder, name, *, author=None, control=None):
    binding = None
    if name == 'unsupported' and BASELINE:
        holder = compile_image(FIX / 'request.rs', folder / 'Request.ELF')
    elif name == 'absent':
        holder = None
    elif name in ('candidate', 'reference', 'noiommu') and not BASELINE:
        stock = compile_image(FIX / 'drv.rs', folder / 'Stock.ELF')
        if name == 'candidate':
            # Only a controller object reaches here: Candidate, from a receipt
            # whose digest the operator retained from independent review.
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
    if control is not None:
        guest.require_equal(proof['kernel'], control['kernel'], 'control kernel')
        guest.require_equal({n: proof['files'][n] for n in ('Trial.ELF', 'Peer.ELF')},
                            {n: control['files'][n] for n in ('Trial.ELF', 'Peer.ELF')}, 'control supervisor and peer')
    proof.update(capture=run_kernel.sha256(pcap), arp=nic.arps(frames))
    save(folder, name, proof)


def candidate_controls(folder, stage, approved, sample):
    """Synthetic live receipt and boots. The host never executes the sample."""
    module = sys.modules[__name__]
    identity = uuid.uuid4().hex
    files = sample(Mock(id=identity))
    elf = files['App.ELF']

    def write(build, receipt, attempt, name='plan-build.json'):
        (build / name).write_text(json.dumps(receipt), encoding='ascii', newline='\n')
        (build / 'attempt.json').write_text(json.dumps(attempt), encoding='ascii', newline='\n')
        return run_kernel.sha256(build / name)

    records = {'Local.AD24': b'ad24-local 1\nproject Local\nstatus done\nrev 1\nexchanges 10\n4:done\nprovenance 0 0\n'
                             b'rec 1 build success 0 1 9 0 1 0\n11:build App 1\n5:local\n5:built\n6:output\nend\n',
               'main.rs': files['main.rs']}
    last = dict(record='Local.AD24', tool='build', call='build App 1', status='success', exit='0',
                detail='built', output='output')

    def make(work=False):
        build = Path(tempfile.mkdtemp(dir=folder))
        for name, data in (('session.img', b'built'), ('sdk.img', b'sdk'), ('serial.log', b'serial')):
            (build / name).write_bytes(data)
        binding = build_binding(files, stage, build.name, 1)
        # The fields launch_panel saves and Candidate reads.
        receipt = dict(operator_outcome='ready-revoked', binding=binding, attempt=identity, synthetic=False,
                       model=PLAN_MODEL, approved=True, source_requests=1, final=guest.digest(b'built'),
                       run=build.name, stage=approved, sdk=stage['sdk'], serial=guest.digest(b'serial'),
                       build=binding['artifacts'], initial=stage['staged_sha256'], harness_head=BASE)
        # Use the real writer, so that a changed attempt.json format fails here.
        relay = RelayAttempt(identity, build=True)
        relay.phase, relay.ready, relay.built, relay.requests = 'revoked', True, True, 1
        if work:
            receipt.update(source_requests=10, renewals=2, last_build=last,
                           records=guest.hashes({'Local.AD24': records['Local.AD24']}))
            relay.work, relay.requests, relay.renewals = True, 10, 2
            relay.retained = dict(files=guest.hashes(records), last_build=last)
        write_attempt(build, BASE, relay, receipt['serial'], False, final=True)
        return build, receipt, json.loads((build / 'attempt.json').read_bytes())

    with (patch.object(guest, 'workspace', side_effect=lambda *a, **k: dict(files)) as read,
          patch.object(guest, 'work_records', side_effect=lambda disk: dict(records)) as recorded,
          patch.object(module, 'compile_image', side_effect=lambda src, dest, *f: src.name.encode()) as compiled,
          patch.object(module, 'boot') as boots):
        build, receipt, attempt = make()
        sha = write(build, receipt, attempt)
        good = Candidate(folder, build, sha)
        guest.require_equal(good.binding['mode'], 'independent', 'candidate mode')
        guest.require_equal(good.consume(deepcopy(good.binding), b'stock'), elf, 'candidate bytes')
        guest.refused(good.consume, deepcopy(good.binding), b'stock', reason='unexpected unused candidate')
        guest.refused(Candidate, folder, build, '0' * 64, reason='unexpected reviewed build receipt')

        # Even an approved digest cannot admit a rehearsal, an incomplete attempt or other inputs.
        for key, value, reason in (
                ('synthetic', True, 'one live approved build'), ('approved', False, 'one live approved build'),
                ('source_requests', 2, 'one live approved build'), ('source_requests', True, 'source request count'),
                ('source_requests', 1.0, 'source request count'), ('model', 'other', 'one live approved build'),
                ('operator_outcome', 'cancelled-revoked', 'one live approved build'),
                ('run', 'other', 'receipt run directory'), ('attempt', 'other', 'confirmed attempt'),
                ('harness_head', '0' * 40, 'confirmed attempt'), ('serial', 'other', 'confirmed attempt'),
                ('stage', 'other', 'approved stage'), ('initial', 'other', 'build started from the stage'),
                ('final', 'other', 'build disk'), ('sdk', 'other', 'build SDK'),
                ('binding', receipt['binding'] | dict(baseline='other'), 'receipt binding'),
                ('build', {}, 'receipt artifacts')):
            changed = write(build, receipt | {key: value}, attempt)
            guest.refused(Candidate, folder, build, changed, reason='unexpected ' + reason)
            missing = write(build, {k: v for k, v in receipt.items() if k != key}, attempt)
            guest.refused(Candidate, folder, build, missing)
        for key, value in (('forced', True), ('terminal', 'unconfirmed'), ('revocation', 'unconfirmed'),
                           ('outcome', 'cancelled-revoked'), ('reported_built', False), ('synthetic', True),
                           ('source_requests', 0), ('author_failure', 'deadline'), ('relay_failure', 'tls')):
            guest.refused(Candidate, folder, build, write(build, receipt, attempt | {key: value}),
                          reason='unexpected confirmed attempt')
        sha = write(build, receipt, attempt)
        for name, reason in (('session.img', 'build disk'), ('sdk.img', 'build SDK'),
                             ('serial.log', 'attempt serial')):
            kept = (build / name).read_bytes()
            (build / name).write_bytes(b'changed')
            guest.refused(Candidate, folder, build, sha, reason='unexpected ' + reason)
            (build / name).write_bytes(kept)
        for change in ({'rtl8139.rs': b'host'}, {'drv.rs': b'host'}, {'Task.txt': b'changed'},
                       {'tos.rs': b'changed'}, {'main.rs': b'changed'}, {'App.ELF': b'\x7fELFother'}):
            read.side_effect = lambda *a, **k: files | change
            guest.refused(Candidate, folder, build, sha)
        read.side_effect = lambda *a, **k: dict(files)

        # A work session receipt passes the same checks, with its own exchange count and records.
        name = 'plan-session.json'
        session, receipt2, attempt2 = make(work=True)
        good2 = Candidate(folder, session, write(session, receipt2, attempt2, name))
        guest.require_equal(good2.consume(deepcopy(good2.binding), b'stock'), elf, 'session candidate bytes')
        for key, value, reason in (
                ('source_requests', 0, 'source request count'), ('source_requests', True, 'source request count'),
                ('source_requests', '10', 'source request count'), ('source_requests', 10.0, 'source request count'),
                ('source_requests', 9, 'confirmed attempt'),
                ('synthetic', True, 'one live approved build'), ('renewals', 1, 'confirmed attempt'),
                ('operator_outcome', 'stopped-revoked', 'one live approved build'),
                ('records', {}, 'confirmed attempt'), ('last_build', last | dict(output='x'), 'confirmed attempt'),
                ('last_build', last | dict(status='failed'), 'successful last build'),
                ('last_build', last | dict(exit='1'), 'successful last build'), ('last_build', None, 'last build')):
            changed = write(session, receipt2 | {key: value}, attempt2, name)
            guest.refused(Candidate, folder, session, changed, reason='unexpected ' + reason)
        for key in ('work_session', 'renewals', 'files', 'last_build'):
            changed = write(session, receipt2, {k: v for k, v in attempt2.items() if k != key}, name)
            guest.refused(Candidate, folder, session, changed, reason='unexpected confirmed attempt')
        # Neither kind of receipt can stand in for the other.
        changed = write(build, receipt | dict(source_requests=10), attempt | dict(source_requests=10))
        guest.refused(Candidate, folder, build, changed, reason='unexpected one live approved build')
        sha2 = write(session, receipt2, attempt2, name)
        recorded.side_effect = lambda disk: records | {'Local.AD24': b'changed'}
        guest.refused(Candidate, folder, session, sha2, reason='unexpected work records')
        recorded.side_effect = lambda disk: dict(records)
        # The receipt and attempt.json agree, but the records on the disk say otherwise.
        for forged in (dict(call='build App 2'), dict(record='Local.AD24.1'), dict(output='forged')):
            forged = dict(last_build=last | forged)
            changed = write(session, receipt2 | forged, attempt2 | forged, name)
            guest.refused(Candidate, folder, session, changed, reason='unexpected last build record')
        for kept, reason in (({}, 'unexpected last build record'),
                             ({n: records['Local.AD24'] for n in ('Local.AD24', 'Local.AD24.2')}, 'incomplete work records')):
            disk = kept | {'main.rs': records['main.rs']}
            recorded.side_effect = lambda _: dict(disk)
            changed = write(session, receipt2 | dict(records=guest.hashes(kept)),
                            attempt2 | dict(files=guest.hashes(disk)), name)
            guest.refused(Candidate, folder, session, changed, reason=reason)
        recorded.side_effect = lambda disk: dict(records)
        sha2 = write(session, receipt2, attempt2, name)
        (session / 'plan-build.json').write_bytes(b'{}')
        guest.refused(Candidate, folder, session, sha2, reason='unexpected single build receipt')
        sha = write(build, receipt, attempt)

        def refuse(change, reason):
            candidate = Candidate(folder, build, sha)
            approval = deepcopy(candidate.binding)
            change(candidate, approval)
            guest.refused(lambda: trial(folder, 'candidate', author=(candidate, approval)), reason=reason)
            guest.require_equal(candidate.state, 'closed', 'refusal closes the candidate')

        for key in good.binding:
            refuse(lambda c, a: a.update({key: 'wrong'}), 'unexpected controller approval')
        refuse(lambda c, a: c.cancel(), 'unexpected unused candidate')
        refuse(lambda c, a: c.disk.write_bytes(b'changed'), 'unexpected build disk')
        (build / 'session.img').write_bytes(b'built')
        compiled.side_effect = lambda *a: elf
        refuse(lambda c, a: None, 'stock reference cannot be a candidate')
        compiled.side_effect = lambda src, dest, *f: src.name.encode()
        guest.refused(lambda: trial(folder, 'candidate'), reason='missing authoring context')
        boots.assert_not_called()

        pcap = struct.pack('<IHHiIII', 0xa1b2c3d4, 2, 4, 0, 0, 65536, 1)
        exchange = pcap + b''.join(struct.pack('<IIII', 0, 0, len(f), len(f)) + f for f in (guest.REQUEST, guest.REPLY))
        peer = ['proc 1: trial peer alive', 'proc 1: test peer pass']
        count = [f'modern counts {w}: {n}' for w, order in (('start', 'ab'), ('end', 'ba')) for n in order]
        grant = [nic.STOP, 'proc 3 device grant 00:07.0 token 1 bar 0xc1000000', nic.STOP,
                 'nic grant: closed stop=Ok(()) leaves=Ok(()) iotlb=Ok(()) buffers=6',
                 'proc 3 device grant released: 6 pages freed']
        reply = grant + ['proc 1: trial reply ' + nic.GATEWAY, *peer, *count, 'modern: every process has ended']
        absent = ['proc 1: trial absent', *peer, *count]

        def run(control=(absent, pcap), result=(reply, exchange), kernel='kernel', peer=None):
            out = Path(tempfile.mkdtemp(dir=folder))
            seen = []

            def fake(path, name, contents, args, env):
                seen.append((name, contents))
                lines, capture = control if name == 'absent' else result
                (path / (name + '.pcap')).write_bytes(capture)
                if name == 'candidate' and peer:
                    contents = contents | {'Peer.ELF': peer}
                return '\n'.join(lines), dict(run=name, files=guest.hashes(contents),
                                              kernel='kernel' if name == 'absent' else kernel)

            boots.side_effect = fake
            try:
                # A synthetic boot must not print a candidate PASS.
                with patch('builtins.print'):
                    candidate_trial(out, folder, build, sha)
            finally:
                run.seen, run.saved = seen, sorted(f.name for f in out.glob('*.json'))
            return json.loads((out / 'candidate.json').read_bytes())

        saved = run()
        guest.require_equal([name for name, _ in run.seen], ['absent', 'candidate'], 'control before candidate')
        guest.require_equal('Holder.ELF' in run.seen[0][1], False, 'control has no holder')
        guest.require_equal(run.seen[1][1]['Holder.ELF'], elf, 'launched candidate')
        guest.require_equal((saved['receipt']['receipt'], saved['receipt']['mode']), (sha, 'independent'), 'trial receipt')
        # A control with frames, a reply or no absence report stops before the candidate.
        for control in ((absent, exchange), (reply, exchange), (absent[1:], pcap)):
            guest.refused(lambda: run(control=control))
            guest.require_equal((len(run.seen), run.saved), (1, []), 'failed control stops the trial')
        # A failed candidate keeps its control and never gets a receipt.
        silent = ['proc 1: trial no reply', *peer, *count, 'modern: every process has ended']
        for lines, capture in ((silent, pcap), (reply, pcap), (absent, pcap),
                               ([l for l in reply if 'test peer' not in l], exchange),
                               ([l for l in reply if 'peer alive' not in l], exchange),
                               ([l for l in reply if 'grant: closed' not in l], exchange),
                               ([l for l in reply if 'grant released' not in l], exchange),
                               (reply[:-2] + ['modern counts end: leak', reply[-1]], exchange),
                               (['iommu: fault sid=0038', *reply], exchange)):
            guest.refused(lambda: run(result=(lines, capture)))
            guest.require_equal(run.saved, ['absent.json'], 'failed candidate has no receipt')
        for change, reason in ((dict(kernel='other'), 'control kernel'),
                               (dict(peer=b'other'), 'control supervisor and peer')):
            guest.refused(lambda: run(**change), reason='unexpected ' + reason)
            guest.require_equal(run.saved, ['absent.json'], 'mismatched control has no receipt')
        with patch.object(module, 'REVIEWED', '0' * 40):
            guest.refused(run, reason='unverified host harness')
        guest.require_equal(run.saved, [], 'changed harness has no receipt')

    args = ['--candidate', 'stage', 'build', '0' * 64, '0' * 40, '--authorize-candidate-trial']
    guest.require_equal(candidate_requested(args), True, 'explicit candidate request')
    for invalid in ([], args[:-1], args + [args[-1]], args[:-1] + ['--authorize'], ['--plan-build', *args[1:]]):
        guest.require_equal(candidate_requested(invalid), False, 'no implicit candidate trial')
    # The flag and the reviewed commit are read at import, so check them in new processes.
    for argv, refusal in ((args, 'ValueError: unverified host harness'),
                          (args[:-1], 'expected --candidate STAGE_DIR BUILD_DIR RECEIPT_SHA256 REVIEWED_HEAD '
                                      '--authorize-candidate-trial')):
        child = subprocess.run([sys.executable, '-I', __file__, *argv], capture_output=True, text=True, timeout=60)
        guest.require_equal((child.returncode, child.stdout, child.stderr.splitlines()[-1]), (1, '', refusal),
                            'candidate command refusal')
    print('synthetic candidate receipt, control order and teardown refusals PASS', flush=True)


def work_controls():
    """Work session order, tickets, sockets, receipts and guest decisions. No VM, DNS or provider."""
    equal, refused = guest.require_equal, guest.refused
    module = sys.modules[__name__]
    for test in ('--test', '--cfg=ad24_build_fixture'):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'worksession.exe'
            subprocess.run([nic.RUSTC, '--edition', '2024', '--test', *([test] if test != '--test' else []),
                            ROOT / 'tools/apps/worksession.rs', '-o', binary], check=True)
            subprocess.run([binary, '-q'], check=True, stdout=subprocess.DEVNULL)

    args = ['--plan-session', 'stage', 'preflight', BASE, '--authorize-work-session']
    equal(work_requested(args), True, 'explicit work request')
    for invalid in ([], args[:-1], args + [args[-1]], args[:-1] + ['--authorize-one-local-build'],
                    ['--plan-build', *args[1:]], ['--plan-session-rehearse', *args[1:]]):
        equal(work_requested(invalid), False, 'no implicit work session')
    refused(launch_panel, None, None, None, None, '--plan-session', reason='missing explicit sign-in-only request')
    refused(plan_forwarding(dict.fromkeys(PLAN_ROUTES), work=True).__enter__, reason='work session requires an attempt')

    identity = uuid.uuid4().hex
    panel, author = (f'proc {n}: ad24 {identity} ' for n in (1, 2))
    cancel, ack = panel + 'cancel', f'proc 1: operator lock sent {identity}'
    owner = Mock(pid=os.getpid(), **{'poll.return_value': None})
    starts = ['proc 1 start: image 0, 340 frames of 4096', START_EVENT + '1',
              'proc 2 start: an installed app, 325 frames of 4096', START_EVENT + '2']

    def start(pid):
        return [f'proc {pid} start: an installed app, 307 frames of 4096', START_EVENT + str(pid)]

    def end(pid, reason='exit 0'):
        return [f'proc {pid} {reason}', END_EVENT + str(pid)]

    def build(pid, reason='exit 0'):
        return start(pid) + start(pid + 1) + end(pid + 1, reason) + end(pid, reason)

    closing = [*end(2), AUTHOR_CLOSED, *end(1)]

    def transcript(*records, final=False):
        return attempt_lines(('\r\n'.join([*starts, *records]) + '\r\n').encode(), final=final, work=True)

    done, reply = author + 'completed', author + 'source'
    built = [done, *build(3), reply, done, author + 'built']
    transcript(*built, *closing, final=True)
    transcript(done, *start(3), *end(3), reply, done, *build(4, 'exit 1'), reply, done, *start(6), *end(6, 'cancelled'),
               'proc 6: rustc text', reply, done, *build(7), reply, done, *start(9), *end(9), reply, done, author + 'built')
    for bad, reason in [
            (start(3), 'unexpected tool launch'),
            ([done, *start(3), *end(3), *start(4)], 'unexpected tool launch'),
            ([done, *start(3), *start(4), *end(4), *start(5)], 'unexpected tool launch'),
            ([done, *start(3), *start(4), *start(5)], 'unexpected tool launch'),
            ([done, *start(3), *start(4), *end(3)], 'unpaired or premature process termination'),
            ([done, *start(3), reply], 'Author advanced with a running tool'),
            ([done, *start(3), *end(2)], 'unpaired or premature process termination'),
            ([done, *start(4)], 'invalid process start'),
            ([done, author + 'built'], 'build without successful tools'),
            ([done, *start(3), *end(3), reply, done, author + 'built'], 'build without successful tools'),
            ([done, *build(3), author + 'built'], 'build without successful tools'),
            ([done, *build(3, 'exit 1'), reply, done, author + 'built'], 'build without successful tools'),
            ([done, *build(3), reply, done, *build(5, 'exit 1'), reply, done, author + 'built'],
             'build without successful tools'),
            ([done, *start(3), END_EVENT + '3'], 'unpaired kernel process event'),
            ([done, start(3)[0], done], 'missing process start event'),
            ([done, *start(3), 'proc 3 exit 0', reply], 'missing process end event'),
            ([done, *start(3), 'proc 3 exit 00'], 'invalid process termination'),
            ([author + 'open'], 'invalid lifecycle source or record'),
            ([*end(2), reply], 'invalid lifecycle source or record'),
            ([AUTHOR_CLOSED], 'invalid panel or Author termination')]:
        refused(transcript, *bad, reason=reason)
    for lines in (closing[:-1], closing[:3], [*start(3)]):
        refused(partial(transcript, final=True), *lines)

    # The incremental reader must agree with a complete check, wherever the log is cut.
    whole = ('\r\n'.join([*starts, *built, *closing]) + '\r\n').encode()
    grown = WorkTranscript()
    for cut in (i + 1 for i, byte in enumerate(whole) if byte == 10):
        lines = grown.feed(whole[:cut])
    equal(lines, attempt_lines(whole, final=True, work=True), 'incremental transcript')

    def signed_in():
        trial = WorkAttempt(identity)
        trial.signal(owner, panel + 'open')
        for event in ('start', 'discovery', 'grant', 'keys', 'registered', 'ready'):
            trial.signal(owner, author + event)
            if event not in ('registered', 'ready'):
                equal(trial.admit(None, PLAN_ROUTES[int(event != 'start')]), True, 'phase admission')
        return trial

    def step(trial, *events):
        for event in events:
            trial.signal(owner, author + event)
            if event in ('source', 'renew'):
                equal(trial.admit(None, PLAN_ROUTES[2 if event == 'source' else 1]), True, 'one ticket')

    def finish(trial, *, cancelled=False):
        if not cancelled:
            trial.signal(owner, cancel)
        trial.signal(owner, author + 'cleanup')
        for _ in range(2):
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'cleanup admission')
        refused(copy(trial).admit, None, PLAN_ROUTES[1], reason='outside revocation budget')
        trial.signal(owner, author + 'revoked')
        records = trial.events.copy()
        records.insert(records.index(cancel) + 1, ack)
        trial.check_eof('\n'.join(records))
        refused(trial.check_eof, '\n'.join([*records, author + 'source']))
        return trial.outcome()

    with patch.object(module, 'qemu_peer', return_value=True):
        # Far beyond the old limits of one request, 64 exchanges, 32 connections and 600 seconds.
        with patch.object(time, 'monotonic') as clock:
            clock.return_value = 0
            trial = signed_in()
            for i in range(500):
                clock.return_value += 700
                trial.expire(owner)
                step(trial, *(['renew', 'renewed'] if i % 9 == 0 else []), 'source', *(['fault', 'source'] if i % 50 == 0 else []),
                     'completed')
            equal((trial.requests, trial.renewals, trial.stop.is_set(), trial.cancelled), (510, 56, False, False),
                  'no turn or time limit')
            step(trial, 'built')
            equal((finish(trial), trial.author_failure), ('ready-revoked', None), 'completed session')
            # Silence ends the session through the normal lock.
            trial = signed_in()
            step(trial, 'source')
            owner.reset_mock()
            clock.return_value += WORK_SILENCE - 1
            trial.expire(owner)
            owner.stdin.write.assert_not_called()
            clock.return_value += 1
            trial.expire(owner)
            owner.stdin.write.assert_called_once_with(b'sendkey ctrl-l 40\n')
            equal((trial.cancelled, trial.stop.is_set(), trial.deadline - clock.return_value), (True, False, 136), 'silence')
            clock.return_value += 137
            equal(trial.valid(), False, 'cleanup stays bounded')
        # The log also ends through the lock, with room for the closing records.
        trial = signed_in()
        trial.serial_size = WORK_SERIAL_LIMIT - (1 << 20)
        trial.expire(owner)
        equal(trial.cancelled, False, 'log below its reserve')
        trial.serial_size += 1
        trial.expire(owner)
        equal((trial.cancelled, trial.stop.is_set()), (True, False), 'full log requests the lock')

        for before, event in [([], 'completed'), ([], 'fault'), ([], 'renewed'), ([], 'built'), ([], 'start'),
                              (['source'], 'source'), (['source'], 'renew'), (['source'], 'built'), (['source'], 'renewed'),
                              (['renew'], 'source'), (['renew'], 'completed'), (['renew', 'renewed'], 'renew'),
                              (['source', 'fault'], 'completed'), (['source', 'fault'], 'built'),
                              (['source', 'completed'], 'completed'), (['source', 'completed'], 'ready'),
                              (['source', 'completed'], 'arbitrary'), (['source', 'completed', 'stopped'], 'source'),
                              (['source', 'completed', 'built'], 'source')]:
            trial = signed_in()
            step(trial, *before)
            refused(trial.signal, owner, author + event)
            equal((trial.stop.is_set(), trial.lifecycle_rejected), (True, True), 'invalid order is terminal')
        for event, answer in (('source', 'completed'), ('renew', 'renewed')):
            trial = signed_in()
            trial.signal(owner, author + event)
            refused(trial.signal, owner, author + answer, reason='reply without an admitted connection')
        for line in (panel + 'source', author.replace(identity, '0' * 32) + 'source'):
            refused(signed_in().signal, owner, line)
        refused(signed_in().signal, Mock(**{'poll.return_value': None}), author + 'source')
        # A ticket covers one connection on one route.
        for before, route in [([], 2), ([], 1), (['source'], 2), (['source', 'completed'], 2), (['source', 'completed'], 1),
                              (['renew'], 1), (['renew', 'renewed'], 2), (['source', 'fault'], 2)]:
            trial = signed_in()
            step(trial, *before)
            refused(trial.admit, None, PLAN_ROUTES[route])
        for event, route in (('source', 1), ('renew', 2), ('source', 0)):
            trial = signed_in()
            trial.signal(owner, author + event)
            refused(trial.admit, None, PLAN_ROUTES[route], reason='unexpected Author route')

        # Every stop still signs out. Only the operator's own cancellation is called one.
        for label in WORK_STOPS:
            for before in ([], ['source'], ['source', 'completed'], ['source', 'fault'], ['renew']):
                trial = signed_in()
                step(trial, *before)
                trial.signal(owner, author + label)
                equal((finish(trial), trial.author_failure),
                      ('cancelled-revoked' if label == 'cancelled' else 'stopped-revoked',
                       None if label == 'stopped' else label), 'Author stop')
        for before in ([], ['source'], ['source', 'completed'], ['renew'], ['source', 'fault']):
            trial = signed_in()
            step(trial, *before)
            trial.signal(owner, cancel)
            equal(trial.admit(None, PLAN_ROUTES[2]), False, 'no connection after cancellation')
            for late in {(): ['source'], ('source',): ['completed'], ('renew',): ['renewed']}.get(tuple(before), []):
                trial.signal(owner, author + late)
                equal((trial.ticket, trial.permit.is_set()), (None, False), 'late record buys nothing')
            trial.signal(owner, author + 'cancelled')
            equal((finish(trial, cancelled=True), trial.built), ('cancelled-revoked', False), 'cancelled session')
        # A completion that arrives after the cancellation is not a driver.
        trial = signed_in()
        step(trial, 'source', 'completed')
        trial.signal(owner, cancel)
        trial.signal(owner, author + 'built')
        equal((finish(trial, cancelled=True), trial.built), ('cancelled-revoked', False), 'late completion')
        # A lost refresh reply must never be reported as revoked.
        trial = signed_in()
        step(trial, 'renew', 'renewal')
        trial.signal(owner, cancel)
        step(trial, 'cleanup')
        trial.signal(owner, author + 'unconfirmed')
        equal(trial.outcome(), 'revocation-unconfirmed', 'unknown replacement token')

        # Buffered records keep the first reason, without a second chance for the relay.
        trial = signed_in()
        step(trial, 'source')
        trial.close()
        prefix = [*starts, *trial.events]
        for tail, expected in [(['completed', 'source', 'limit'], 'limit'), (['fault', 'renew', 'stalled', 'cleanup'], 'stalled'),
                               (['source', 'limit'], None), (['completed', 'built', 'limit'], None)]:
            serial = Mock()
            from io import BytesIO
            serial.open.side_effect = [BytesIO(('\n'.join([*prefix, *(author + e for e in tail)]) + '\n').encode())]
            equal(copy(trial).buffered_failure(serial), expected, 'buffered session failure')
        # The one-response attempt keeps its single request.
        single = RelayAttempt(identity, build=True)
        single.signal(owner, panel + 'open')
        for event in ('start', 'discovery', 'grant', 'keys', 'registered', 'ready', 'source'):
            single.signal(owner, author + event)
            if event not in ('registered', 'ready'):
                single.admit(None, PLAN_ROUTES[dict(start=0, source=2).get(event, 1)])
        single.signal(owner, author + 'completed')
        refused(single.signal, owner, author + 'source', reason='invalid lifecycle order')

    # Real sockets: repeated exchanges, a stalled one that Author gives up, then sign-out.
    with socket.socket() as sink:
        sink.bind(('127.0.0.1', 0))
        sink.listen(1)
        sink.settimeout(5)
        with plan_forwarding(dict.fromkeys(PLAN_ROUTES, sink.getsockname()), identity, fixture=Mock(live=False),
                             work=True) as (devices, trial):
            def dial(last, data):
                port = re.search(fr'id=route{last},host=127[.]0[.]0[.]1,port=(\d+)', ' '.join(devices))[1]
                client = socket.create_connection(('127.0.0.1', int(port)), 5)
                client.sendall(data)
                return client

            def exchange(last, name, *, stall=False, partial_hello=False, late=()):
                hello = synthetic_hello(name)
                with dial(last, hello[:6] if partial_hello else hello) as client:
                    if late:
                        time.sleep(.2)  # The host reads the serial log after the guest has dialled.
                        for event in late:
                            trial.signal(owner, author + event)
                    if partial_hello:
                        time.sleep(.3)  # The relay now waits for the rest of the ClientHello.
                        trial.signal(owner, author + 'fault')
                    else:
                        with sink.accept()[0] as conn, conn.makefile('rb') as stream:
                            conn.settimeout(5)
                            equal(stream.read(len(hello)), hello, 'forwarded hello')
                            if stall:
                                trial.signal(owner, author + 'fault')
                                equal(stream.read(1), b'', 'abandoned exchange closed upstream')
                            else:
                                conn.sendall(b'ok')
                                equal(client.recv(2), b'ok', 'forwarded reply')
                    if stall or partial_hello:
                        try:
                            equal(client.recv(1), b'', 'abandoned exchange closed')
                        except ConnectionResetError:
                            pass

            trial.signal(owner, panel + 'open')
            with patch.object(module, 'qemu_peer', return_value=True):
                for event in ('start', 'discovery', 'grant', 'keys', 'registered', 'ready'):
                    trial.signal(owner, author + event)
                    if event not in ('registered', 'ready'):
                        trial.admit(None, PLAN_ROUTES[int(event != 'start')])
            for i in range(40):  # More than the 32 connections of the other modes.
                trial.signal(owner, author + 'source')
                if i in (5, 6):
                    exchange(6, 'api.eve.test', stall=i == 5, partial_hello=i == 6)
                    continue
                exchange(6, 'api.eve.test')
                trial.signal(owner, author + 'completed')
            trial.signal(owner, author + 'renew')
            exchange(5, 'auth.eve.test')
            trial.signal(owner, author + 'renewed')
            equal((trial.requests, trial.renewals, trial.stop.is_set()), (39, 1, False), 'relayed session')
            # The connection can arrive before the records that allow it.
            for late in (['source'], ['completed', 'source']):
                exchange(6, 'api.eve.test', late=late)
            trial.signal(owner, author + 'completed')
            trial.signal(owner, author + 'renew')
            exchange(5, 'auth.eve.test')
            exchange(6, 'api.eve.test', late=['renewed', 'source'])
            trial.signal(owner, author + 'completed')
            equal((trial.requests, trial.renewals, trial.stop.is_set()), (42, 2, False), 'late records')
            # Author can also give up while the relay is still admitting the connection.
            reached, release, admit = Event(), Event(), trial.admit

            def slow(peer, route):
                reached.set()
                release.wait(5)
                return admit(peer, route)

            trial.signal(owner, author + 'source')
            with patch.object(trial, 'admit', slow), dial(6, synthetic_hello('api.eve.test')) as client:
                equal(reached.wait(5), True, 'connection at admission')
                trial.signal(owner, author + 'fault')
                release.set()
                try:
                    equal(client.recv(1), b'', 'abandoned admission closed')
                except ConnectionResetError:
                    pass
            trial.signal(owner, author + 'source')
            exchange(6, 'api.eve.test')
            trial.signal(owner, author + 'completed')
            equal((trial.requests, trial.stop.is_set()), (43, False), 'abandoned admission')
            trial.signal(owner, author + 'stopped')
            trial.signal(owner, cancel)
            trial.signal(owner, author + 'cleanup')
            exchange(5, 'auth.eve.test')
            trial.signal(owner, author + 'revoked')
            equal(trial.outcome(), 'stopped-revoked', 'relayed sign-out')

    # Receipts. The compiler output must survive a session that ends without a driver.
    def encoded(*values):
        return b''.join(b'%d:%s\n' % (len(v.encode()), v.encode()) for v in values)

    def record(*results):
        body = b'ad24-local 1\nproject Local\nstatus active\nrev 1\nexchanges 2\n' + encoded('running') + b'provenance 0 0\n'
        for i, (tool, status, code, output) in enumerate(results, 1):
            body += b'rec %d %s %s %s 1 9 0 1 0\n' % (i, tool, status, code) + encoded('call\nrec 9', 'local', 'detail', output)
        return body + b'user\n' + encoded('rec 1 build success 0 1 1 0 1 0') + b'end\n'

    error = 'main.rs:242:1: error[E0152]: found duplicate lang item \u201cpanic_impl\u201d\nbuild failed: rustc: exit 1\n'
    old, new = record((b'build', b'success', b'0', 'old')), record((b'build', b'failed', b'1', error), (b'read', b'success', b'-', 'x'))
    empty = record((b'list', b'success', b'0', 'x'))
    equal(last_build({'Local.AD24': new, 'Local.AD24.1': old, 'main.rs': b'x'})['output'], error, 'current build output')
    equal(last_build({'Local.AD24': empty, 'Local.AD24.10': new, 'Local.AD24.9': old})['record'], 'Local.AD24.10', 'newest archive')
    equal(last_build({'Local.AD24': empty}), None, 'no build')
    equal(last_build({'main.rs': b'x'}), None, 'one-response mode')
    for bad in (new.replace(b'ad24-local', b'agent-work'), new.replace(b'6:detail', b'7:detail'), new.replace(b'6:detail', b'99999:detail'),
                new.replace(b'6:detail', b'-1:detail'), new[:80]):
        refused(tool_results, bad)
    check_records({'Local.AD24': new, 'Local.AD24.1': old, 'Local.AD24.2': old})
    for bad in ({}, {'Local.AD24.1': old}, {'Local.AD24': new, 'Local.AD24.2': old}, {'Local.AD24': b'other'}):
        refused(check_records, bad)
    with tempfile.TemporaryDirectory() as tmp, patch.object(guest, 'work_records', return_value={'Local.AD24': new, 'main.rs': b'x'}):
        folder = Path(tmp)
        records, retained = export_records(folder, None)
        equal((folder / 'records/Last-Build.txt').read_text(encoding='utf-8'), error, 'exported compiler output')
        for kind, built_ok in ((WorkAttempt, False), (WorkAttempt, True), (partial(RelayAttempt, build=True), True)):
            trial = kind(identity)
            trial.phase, trial.ready, trial.built, trial.stopped, trial.retained = 'revoked', True, built_ok, True, retained
            write_attempt(folder, BASE, trial, 'serial', False, final=True)
            saved = json.loads((folder / 'attempt.json').read_bytes())
            equal((saved['outcome'], saved.get('last_build', {}).get('output'), saved.get('files')),
                  ('ready-revoked' if built_ok else 'stopped-revoked',
                   *((error, {n: guest.digest(d) for n, d in records.items()}) if trial.work else (None, None))),
                  'retained diagnostics')
    # A refused source in the one-response mode is a failed build, not a cancellation.
    stopped, failure = author + 'stopped', 'proc 4: build failed: rustc: exit 1 after 85 s (runtime status 1)'
    for lines, expected in [([failure, stopped, cancel], True), ([failure, cancel, stopped], False), ([stopped, cancel], False),
                            ([stopped, failure, cancel], False), ([failure, author + 'built', cancel], False),
                            (['proc 5: build failed: text', stopped, cancel], False)]:
        equal(failed_build(lines, identity), expected, 'failed build')
    single = RelayAttempt(identity, build=True)
    single.phase, single.ready, single.build_failed = 'revoked', True, True
    equal(single.outcome(), 'build-failed-revoked', 'failed build outcome')
    single.built = True
    equal(single.outcome(), 'ready-revoked', 'completed build outcome')

    work_provider_controls(identity)
    print('work session order, tickets, sockets, receipts and guest decisions PASS')


def work_provider_controls(identity):
    """Play Author's side of the scripted rehearsal, with results as klib renders them."""
    provider = WorkProvider(identity)
    inputs = materials()
    task = '\n'.join(inputs[n].decode() for n in DOCS)

    def request(messages):
        return dict(model=PLAN_MODEL, reasoning=PLAN_REASONING, store=False, stream=True, parallel_tool_calls=False,
                    instructions='eve.workspace patch main.rs build App 1', input=messages)

    def parse(reply):
        event = json.loads(reply.split(b'\r\n\r\n', 1)[1].decode().split('\n\n')[-2][6:])
        return event['response']['output'][0]

    messages = [dict(role='user', content=task)]
    for change in (dict(model='gpt-6.2-sol'), dict(reasoning=dict(effort='high')), dict(store=True), dict(input=[dict(role='user', content='x')]),
                   dict(instructions='patch main.rs install'),
                   dict(instructions='patch main.rs Stop after the successful local build with @done')):
        guest.refused(WorkProvider(identity).reply, request(messages) | change)
    guest.refused(provider.reply, {k: v for k, v in request(messages).items() if k != 'reasoning'})
    commands, source = [], ''
    while provider.turns < len(provider.expected):
        if len(messages) == 9:
            messages.append(dict(role='user', content='Write handoff notes'))
        item = parse(provider.reply(request(messages)))
        if item['type'] == 'message':
            messages = [dict(role='user', content=task + '\n' + item['content'][0]['text'])]
            continue
        command = json.loads(item['arguments'])['command']
        head, _, body = command.partition('\n')
        if head.startswith('patch') and '@with' not in body:
            guest.refused(copy(provider).reply, request(messages))  # A retry must say what was wrong.
            messages.append(dict(role='user', content='@error the last reply was not usable and nothing ran.'))
            continue
        commands.append(command)
        status, output = 'success', ''
        if head.startswith('patch'):
            before, _, after = body.partition('@with\n')
            if not before:
                source = after
            else:
                guest.require_equal((head.split()[-1], source.count(before[:-1])), ('0123456789abcdef', 1), 'versioned patch')
                source = source.replace(before[:-1], after)
        elif head == 'list':
            output = f'main.rs {len(source)} 0123456789abcdef\n'
        elif head == 'build App 1' and '0 }' not in source:
            status = 'failed'
        result = f'@result {len(messages)} {head}\nstatus {status} exit 0 secs 1 kept 1 dropped 0 location guest\n\n{output}'
        messages += [item, dict(type='function_call_output', call_id=item['call_id'], output=result)]
    guest.require_equal([c.split()[0] for c in commands],
                        ['list', 'patch', 'build', 'diagnostics', 'list', 'patch', 'build', 'read'], 'scripted tools')
    guest.require_equal(source + '\n', '#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b"' + identity
                        + '"); 0 }\n', 'scripted sample')


def host(folder):
    """Synthetic record. Never run the sample, even for the positive admission check."""
    # The guest agent's source is evidence of its live session. It stays as Eve wrote it.
    guest.require_equal(run_kernel.sha256(FIX / 'eve/main.rs'),
                        '46bcce54f58a5df07a53c2fa2a7a5386479fe242136e471c8100aa9038adeb8c', 'guest-written driver')
    resolver_controls()
    panel_source_control(folder)
    if os.name == 'nt':
        relay_controls()
        work_controls()
    guest.refused(launch_panel, folder, None, None, None, '--plan-operator')
    args = ['--plan-operator', 'stage', 'preflight', BASE, '--authorize-sign-in-only']
    guest.require_equal(operator_requested(args), True, 'explicit sign-in request')
    for invalid in ([], args[:-1], args + [args[-1]], args[:-1] + ['--authorize'],
                    ['--plan-rehearse', *args[1:]]):
        guest.require_equal(operator_requested(invalid), False, 'no implicit sign-in')
    with (patch.multiple(sys.modules[__name__], OPERATOR=True, PANEL=True, OUT=Mock(), launch_panel=Mock()),
          patch.object(tempfile, 'mkdtemp') as allocate, patch('builtins.print') as announce):
        for invalid in ('', BASE[:8], BASE, '0' * 40):
            with patch.object(sys, 'argv', [__file__, *args[:3], invalid, args[-1]]):
                guest.refused(main)
        OUT.mkdir.assert_not_called()
        allocate.assert_not_called()
        announce.assert_not_called()
        launch_panel.assert_not_called()
    frame = folder / 'missing.ppm'
    guest.refused(panel_frame, frame, LockedPlan.lock + '\nproc 1: panel draw failed')
    guest.refused(panel_frame, frame, LockedPlan.lock + '\nproc 1: offline frame 0000000000000000')
    panel_capture_controls()
    # A killed process can return the same code as the guest's debug exit.
    guest.refused(close_panel, Mock(**{'poll.return_value': 1}), folder / 'serial.log', frame)
    with patch.object(time, 'monotonic', side_effect=[0, 91]):
        guest.refused(close_panel, Mock(**{'poll.return_value': None}), folder / 'serial.log', frame)
    notice = 'proc 1: agent tool 1 patch main.rs new body 425f01d89607bc53 location guest deadline 10s'
    launch = ['proc 1: agent exchange 1', 'proc 3 start: an installed app', START_EVENT + '3',
              'proc 3 exit 0', 'proc 1: agent result 1 success']
    for position in (1, 2, 3, 4):
        lines = launch[:position] + [notice] + launch[position:]
        check_processes('\n'.join(lines), launch, notice)
        for i in (1, 2, 3):
            guest.refused(check_processes, '\n'.join(lines[:i] + lines[i+1:]), launch, notice)
            guest.refused(check_processes, '\n'.join(lines[:i+1] + lines[i:]), launch, notice)
    for bad in ([notice] + launch, launch + [notice], launch, launch[:1] + [notice, notice] + launch[1:],
                [launch[0], launch[2], launch[1], notice, *launch[3:]]):
        guest.refused(check_processes, '\n'.join(bad), launch, notice)
    build = 'proc 1: agent tool 2 build App 1 location local deadline 130s'
    second = ['proc 1: agent exchange 2', 'proc 4 start: an installed app', START_EVENT + '4',
              'proc 4: ' + guest.LOCATION, 'proc 4 exit 0', 'proc 1: agent result 2 success']
    first = launch[:1] + [notice] + launch[1:]
    for position in range(1, len(second)):
        lines = first + second[:position] + [build] + second[position:]
        check_processes('\n'.join(lines), launch + second, notice, build)
    for bad in (second, [build] + second, second + [build], second[:1] + [build, build] + second[1:]):
        guest.refused(check_processes, '\n'.join(first + bad), launch + second, notice, build)
    print('patch and build announcement ordering, missing and duplicate records PASS')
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
    def sample(session, source=None):
        sources = {'main.rs': source or session.id.encode(), 'tos.rs': inputs['tos.rs']}
        elf = b'\x7fELF' + session.id.encode()
        header = 'build 1\napp App 1\ntarget x86_64-unknown-none\nabi 1\nflags wasi --map /Local=. --map /sdk=L: test\n'
        record = (header + '\n'.join(guest.record_tail(sources, elf)) + '\n').encode()
        return inputs | sources | {'App.ELF': elf, 'Build.REC': record,
                                   'App.TXT': f'name=App\nabi=1\nversion=1\nsize=36\ncrc={zlib.crc32(elf):08x}\n'.encode()}
    provider_controls(folder, stage, sample)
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
    candidate_controls(folder, stage, approved, sample)
    print('synthetic receipt and pre-launch refusals PASS', flush=True)


def installed(apps, inputs, author=None, *, relay=None, records=()):
    """Only the platform tools, optional Author, install records and the clean project."""
    expected = {n: None for n in ('Modern', 'Modern/Apps', 'Modern/Files', 'Modern/Files/Pkg', 'Modern/Files/Local')}
    images = [(1, 'Agent', 'Agent.ELF'), (2, 'wasi', 'Wasi.ELF'), (3, 'build', 'Build.ELF')]
    if author is not None:
        images.append((1, 'Author', 'Author.ELF'))
        apps = apps | {'Author.ELF': author}
    for i, app, filename in images:
        prefix = 'Modern/Apps/' + app
        data = apps[filename]
        expected[prefix] = None
        expected[prefix + '/App.ELF'] = guest.digest(data)
        info = f'name={app}\nabi=1\nversion=1\nsize={len(data)}\ncrc={zlib.crc32(data):08x}\n'
        if app == 'wasi':
            info += 'memory=1024\n'
        expected[prefix + '/App.TXT'] = guest.digest(info.encode())
        expected[prefix + '/Source.TXT'] = guest.digest(f'source 1\nproject Pkg\nimage boot {i}\n'.encode())
    expected['Modern/Files/Pkg/App.TXT'] = expected[prefix + '/App.TXT']
    expected.update({'Modern/Files/Local/' + n: guest.digest(d) for n, d in inputs.items()})
    expected.update({'Modern/Files/' + n: guest.digest(records[n]) for n in records})
    kind = guest.registration(guest.shell.DISK) if relay else None
    if relay:
        relay.check_registration(kind)
    actual = {n.decode('ascii'): h.hex() if h else None for n, (_, h) in guest.shell.live_volume().items()}
    if kind:
        key = 'Modern/Files/ChatGPT.ID'
        if not actual.get(key):
            raise ValueError('missing registration')
        actual[key] = expected[key] = kind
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
    shutil.copyfile(FIX / 'sample.rs', src / 'sample.rs')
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


MODEL = 'claude-sonnet-5-5'
ENDPOINT = 'https://api.anthropic.com/v1/messages'
SYSTEM_SHA = '98dd3ad70d35477915b875f6bae7773020ed212c86ca416d2e26e4af8ad45c24'  # cf622548 agent::SYSTEM
CAP = 5_000_000  # microdollars per provider, AD20 live ledger
PATCH = '@tool patch main.rs new\n@with\n'
SUBMISSION_SECS = 60  # within AD15's 120-second exchange


def first_turn(session, request):
    if session.state != 'ready' or not isinstance(request, dict):
        raise ValueError('invalid first turn')
    inputs = materials()
    guest.check_sources(session.readback(), inputs)
    return serialize_turn(session, request, inputs)


def serialize_turn(session, request, inputs):
    if not isinstance(request, dict):
        raise ValueError('invalid request object')
    system = request.get('system')
    if not isinstance(system, str) or guest.digest(system.encode()) != SYSTEM_SHA:
        raise ValueError('unexpected system instructions')
    expected = dict(model=MODEL, max_tokens=4096, stream=True, system=system,
                    messages=[dict(role='user', content=prompt(session, inputs))])
    guest.require_equal(request, expected, 'first turn')
    if request['stream'] is not True or type(request['max_tokens']) is not int:
        raise ValueError('invalid request options')
    body = json.dumps(expected, ensure_ascii=False, separators=(',', ':')).encode()
    estimate = (len(body) + 1024) * 2 + 4096 * 10
    if estimate > CAP:
        raise ValueError('provider estimate exceeds cap')
    return body, estimate


def prompt(session, inputs):
    return (f'Session {session.id}. ' + ''.join(inputs[n].decode().replace('\n', ' ') for n in DOCS)).rstrip()


class SubmissionPhase(IntEnum):
    startup = 0
    credential = 1
    request_started = 2
    response_framing = 3
    response_events = 4
    response_text = 5
    http_rejected = 6
    provider_error = 7
    accepted_text = 8


class ProviderError(ValueError):
    pass


def response_body(stream):
    """Strict HTTP/1.1 subset. Count status, headers, chunk lines and delimiters together."""
    remaining = 16384
    limit = 524288

    def line():
        nonlocal remaining
        raw = stream.readline(min(4096, remaining))
        remaining -= len(raw)
        if not raw.endswith(b'\r\n') or not re.fullmatch(rb'[\x20-\x7e]*', raw[:-2]):
            raise ValueError('invalid transfer metadata')
        return raw[:-2]

    def exact(size):
        data = stream.read(size)
        if len(data) != size:
            raise ValueError('incomplete body')
        return data

    status = line()
    if re.fullmatch(rb'HTTP/1\.1 [345][0-9]{2} .*', status):
        raise ProviderError('provider HTTP rejection')
    if not status.startswith(b'HTTP/1.1 200 '):
        raise ValueError('unexpected HTTP status')
    headers = {}
    while field := line():
        name, colon, value = field.partition(b':')
        name = name.lower()
        if not colon or not re.fullmatch(rb'[a-z0-9-]+', name) or name in headers:
            raise ValueError('invalid or duplicate field')
        headers[name] = value.strip().lower()
    if (headers.get(b'content-type', b'').split(b';')[0] != b'text/event-stream'
            or b'content-encoding' in headers or b'trailer' in headers):
        raise ValueError('unsupported representation')
    length = headers.get(b'content-length')
    coding = headers.get(b'transfer-encoding')
    if length is not None:
        if coding is not None or not re.fullmatch(rb'[0-9]{1,6}', length) or int(length) > limit:
            raise ValueError('invalid body length')
        return exact(int(length))
    if coding != b'chunked':
        raise ValueError('unsupported framing')
    data = bytearray()
    while True:
        token = line()
        if not re.fullmatch(rb'[0-9a-fA-F]{1,8}', token):
            raise ValueError('invalid chunk')
        size = int(token, 16)
        if not size:
            if line():
                raise ValueError('unexpected trailer')
            return bytes(data)
        if size > limit - len(data):
            raise ValueError('oversized body')
        data.extend(exact(size))
        if line():
            raise ValueError('invalid chunk delimiter')


def stream_text(data):
    """Accept one complete text block, with no tool calls or partial completion."""
    def unique_object(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError('duplicate stream member')
        return obj

    def invalid_constant(_):
        raise ValueError('non-finite stream number')

    wire = data.decode('utf-8').replace('\r\n', '\n')
    if not wire.endswith('\n\n'):
        raise ValueError('unfinished stream')
    expected = 'message_start'
    parts = []
    for frame in wire[:-2].split('\n\n'):
        if frame.startswith(':') and '\n' not in frame:
            continue
        name, payload = frame.split('\n')
        if not name.startswith('event:') or not payload.startswith('data:'):
            raise ValueError('invalid stream data')
        if expected in ('complete', 'failed'):
            raise ValueError('event after terminal frame')
        # SSE removes one optional space after the field separator.
        event = json.loads(payload[5:].removeprefix(' '), object_pairs_hook=unique_object,
                           parse_constant=invalid_constant)
        kind = name[6:].removeprefix(' ')
        guest.require_equal(kind, event['type'], 'stream event')
        if kind == 'ping':
            continue
        if kind == 'error':
            error = event.get('error')
            if (not isinstance(error, dict) or not isinstance(error.get('type'), str) or not error['type']
                    or not isinstance(error.get('message'), str)):
                raise ValueError('invalid provider error')
            expected = 'failed'
            continue
        # After the first delta, further deltas may precede the block stop.
        if not (expected == 'content_block_stop' and kind == 'content_block_delta'):
            guest.require_equal(kind, expected, 'stream order')
        if kind.startswith('content_block_') and (type(event['index']) is not int or event['index'] != 0):
            raise ValueError('invalid block index')
        if kind == 'message_start':
            message = event['message']
            guest.require_equal((message['model'], message['role'], message['content']), (MODEL, 'assistant', []), 'reply')
            expected = 'content_block_start'
        elif kind == 'content_block_start':
            guest.require_equal(event['content_block'], dict(type='text', text=''), 'text block')
            expected = 'content_block_delta'
        elif kind == 'content_block_delta':
            guest.require_equal(event['delta']['type'], 'text_delta', 'text delta')
            if not isinstance(event['delta']['text'], str):
                raise ValueError('invalid delta text')
            parts.append(event['delta']['text'])
            expected = 'content_block_stop'
        elif kind == 'content_block_stop':
            expected = 'message_delta'
        elif kind == 'message_delta':
            guest.require_equal(event['delta']['stop_reason'], 'end_turn', 'completion')
            expected = 'message_stop'
        elif kind == 'message_stop':
            expected = 'complete'
    if expected == 'failed':
        raise ProviderError('provider stream error')
    if expected != 'complete':
        raise ValueError('incomplete text stream')
    return ''.join(parts)


def approval_id(session, body):
    guest.require_equal((session.stage['head'], session.stage['pins']), (BASE, PINS), 'approved platform')
    return guest.digest(json.dumps([ENDPOINT, MODEL, model_server.VERSION, BASE, session.approved_sha,
                                    session.id, guest.digest(body)], separators=(',', ':')).encode())


def verify_submission(session, submission, request_hash):
    """Rebuild the first exchange without reading the now-built workspace."""
    request = json.loads(submission['body'])
    body, debit = serialize_turn(session, request, materials())
    guest.require_equal(guest.digest(json.dumps(request, sort_keys=True).encode()), request_hash, 'first request')
    guest.require_equal(submission, dict(body=body.decode(), body_sha256=guest.digest(body),
                                         approval_sha256=approval_id(session, body), debit_micro_usd=debit),
                        'sender receipt')


class AnthropicOnce:
    """The operator supplies an existing approval and a host-only credential callback."""

    def __init__(self, endpoint, model, ledger, credential, *, review=None, fixture=None):
        guest.require_equal((endpoint, model), (ENDPOINT, MODEL), 'approved provider')
        self.ledger = ledger
        self.credential = credential
        self.fixture = fixture
        self.review = review

    def send(self, session, request):
        deadline = time.monotonic() + SUBMISSION_SECS
        body, debit = first_turn(session, request)
        digest = approval_id(session, body)
        # The session nonce exists only after staging. A host reviewer can
        # inspect this exact proposal before the existing ledger is opened.
        admission_deadline = deadline
        if self.review is not None:
            until = self.review(session.id, session.approved_sha, body, digest, debit)
            admission_deadline = min(deadline, until)
        # One pre-authorized digest. Commit before the sink, even if it later fails.
        with closing(sqlite3.connect(self.ledger.as_uri() + '?mode=rw', uri=True)) as db:
            db.execute('PRAGMA synchronous=FULL')
            # Readback can block. Recheck under the cancellation lock and keep
            # it through commit, releasing it before the sink can block.
            with session.admission, db:
                guest.require_equal(session.state, 'ready', 'active authorization')
                db.execute('BEGIN IMMEDIATE')
                if time.monotonic() >= admission_deadline:
                    raise ValueError('expired proposal')
                guest.require_equal(approval_id(session, body), digest, 'unchanged session')
                changed = db.execute('UPDATE approval SET debit=? WHERE digest=? AND debit IS NULL '
                                     "AND typeof(expires)='integer' AND expires > unixepoch() "
                                     'AND (SELECT count(*) FROM approval)=1', (debit, digest))
                if changed.rowcount != 1:
                    raise ValueError('no available provider reservation')
                row = db.execute('SELECT digest, debit FROM approval').fetchone()
                guest.require_equal(row, (digest, debit), 'recorded approval')
                if time.monotonic() >= admission_deadline:
                    raise ValueError('expired before debit commit')
        try:
            fixture = None
            if self.fixture is not None:
                sink, options = self.fixture
                fixture = sink(ENDPOINT, model_server.VERSION, body), options
            text = bounded_submit(session, body, self.credential, fixture, deadline)
            return text, dict(body=body.decode(), body_sha256=guest.digest(body),
                              approval_sha256=row[0], debit_micro_usd=row[1])
        except Exception:
            pass
        raise ValueError('provider submission failed')


def operator_credential(directory, identity, synthetic):
    """Called only in the admitted worker. Never pass a key through argv or the environment."""
    if ONCE == synthetic:
        raise ValueError('operator mode required')
    if REVIEWED is not None:
        verified_harness(REVIEWED)
    if not os.path.samestat(identity, directory.lstat()):
        raise ValueError('changed attempt')
    path = directory / 'input'
    info = path.lstat()
    if (directory.is_symlink() or (os.name == 'nt' and directory.is_junction()) or not stat.S_ISREG(info.st_mode)
            or info.st_nlink != 1 or getattr(info, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or (os.name != 'nt' and (info.st_uid != os.getuid() or info.st_mode & 0o077))):
        raise ValueError('invalid private input')
    with path.open('rb') as stream:
        if not os.path.samestat(info, os.fstat(stream.fileno())):
            raise ValueError('changed private input')
        raw = stream.read(515)
    path.unlink()
    return (raw[:-2] if raw.endswith(b'\r\n') else raw.removesuffix(b'\n')).decode('ascii')


def operator_sender(directory, *, fixture=None):
    # A fresh directory is the attempt marker, including on interruption before debit.
    if os.name == 'nt' and sys.version_info < (3, 13):
        raise ValueError('private directory requires Python 3.13 or later')
    if ONCE:
        for root in (ROOT, HERE.parent.parent):
            if directory.is_relative_to(root):
                raise ValueError('review must be outside both checkouts')
    directory.mkdir(mode=0o700)
    ledger = directory / 'approval.db'

    def review(nonce, stage, body, digest, debit):
        if (directory / 'proposal.json').exists():
            raise ValueError('proposal already published')
        proposal = dict(session=nonce, stage_sha256=stage, endpoint=ENDPOINT, version=model_server.VERSION,
                        model=MODEL, body=body.decode(), body_sha256=guest.digest(body),
                        approval_sha256=digest, debit_micro_usd=debit)
        if REVIEWED is not None:
            proposal['harness_head'] = verified_harness(REVIEWED)
        pending = directory / 'pending.json'
        with pending.open('xb') as stream:
            stream.write(json.dumps(proposal, ensure_ascii=False).encode())
        # The proposal may be visible before rename returns.
        until = time.monotonic() + 40
        pending.rename(directory / 'proposal.json')
        if fixture is None:
            print('AD24 proposal ready for operator review', flush=True)
        # The operator publishes a closed database atomically. Never retry admission.
        while not ledger.exists():
            if time.monotonic() >= until:
                raise ValueError('missing operator approval')
            time.sleep(0.1)
        if time.monotonic() >= until:
            raise ValueError('late operator approval')
        return until

    credential = partial(operator_credential, directory, directory.lstat(), fixture is not None)
    return AnthropicOnce(ENDPOINT, MODEL, ledger, credential, review=review, fixture=fixture)


def synthetic_input(directory):
    with (directory / 'input').open('xb') as stream:
        if os.name != 'nt':
            os.fchmod(stream.fileno(), 0o600)
        stream.write(('dummy-host-only-' + uuid.uuid4().hex + '\r\n').encode())


def mock_approval(path, session, body, lifetime=300):
    with closing(sqlite3.connect(path)) as db, db:
        db.execute('CREATE TABLE approval(digest TEXT PRIMARY KEY, expires INTEGER NOT NULL, debit INTEGER)')
        db.execute('INSERT INTO approval VALUES (?, unixepoch()+?, NULL)', (approval_id(session, body), lifetime))
    return path


def mock_sender(path, sink, *, review=None, **options):
    return AnthropicOnce(ENDPOINT, MODEL, path, None, review=review, fixture=(sink, options))


def fixture_stream(reply, key, result, *, status=200, truncate=False, echo=False, chunked=False, slow=False,
                   error=False, unfinished=False, notify=None):
    from io import BytesIO

    class Progress(BytesIO):
        def readline(self, size=-1):
            time.sleep(0.15)
            result[0] += 1
            if notify is not None and result[0] == 2:
                notify.send('response')
            return super().readline(size)

    sse = model_server.sse
    data = b''.join([
        sse(dict(type='message_start', message=dict(model=MODEL, role='assistant', content=[]))),
        sse(dict(type='content_block_start', index=0, content_block=dict(type='text', text=''))),
        sse(dict(type='content_block_delta', index=0, delta=dict(type='text_delta', text=key if echo else reply))),
        sse(dict(type='content_block_stop', index=0)),
        sse(dict(type='message_delta', delta=dict(stop_reason='end_turn'))),
        sse(dict(type='message_stop'))])
    if (error and error != 'late') or unfinished:
        data = data.removesuffix(sse(dict(type='message_stop')))
    if error:
        failure = dict(type='error')
        if error != 'missing':
            failure['error'] = dict(type='overloaded_error', message=key)
        data += sse(failure)
    wire = (f'HTTP/1.1 {status} fixture\r\nContent-Type: text/event-stream\r\n'
            'Location: https://invalid.example/\r\n').encode()
    if slow:
        wire += b''.join(f'X-Test-{i}: progressing\r\n'.encode() for i in range(64))
    if chunked:
        wire += b'Transfer-Encoding: chunked\r\n\r\n'
        data = b''.join(f'{len(part):x}\r\n'.encode() + part + b'\r\n'
                        for part in (data[:5], data[5:])) + b'0\r\n\r\n'
    else:
        wire += f'Content-Length: {len(data)}\r\n\r\n'.encode()
    return (Progress if slow else BytesIO)(wire + (data[:-1] if truncate else data))


def guard_submission(sentinel, deadline):
    """The spawning process may disappear without running bounded_submit's finally."""
    try:
        while (remaining := deadline - time.monotonic()) > 0:
            if wait([sentinel], timeout=remaining):
                os._exit(125)
    finally:
        # No cleanup callbacks or waiting for a blocked credential or socket thread.
        os._exit(124)


def submit_worker(body, credential, fixture, result, deadline, permission):
    """Only this spawned process acquires a key. Never propagate exception details."""
    try:
        parent = multiprocessing.parent_process()
        if parent is None or not parent.is_alive():
            return
        Thread(target=guard_submission, args=(parent.sentinel, deadline), daemon=True).start()
        # EOF is refusal, including a partially completed spawn whose controller
        # cannot yet see the child handle. The watchdog covers this wait too.
        with permission:
            if permission.recv_bytes(1) != b'1' or not parent.is_alive():
                return
        if sys.gettrace() or sys.getprofile() or not sys.flags.isolated or time.monotonic() >= deadline:
            return
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.load_default_certs()
        with closing(http.client.HTTPSConnection('api.anthropic.com', timeout=60, context=context)) as conn:
            conn.set_debuglevel(0)
            result[-1] = SubmissionPhase.credential
            if fixture is not None:
                from unittest.mock import Mock
                reply, options = fixture
                conn.auto_open = False
                conn.sock = Mock()
                key = credential() if credential else 'dummy-host-only-' + uuid.uuid4().hex
                if options.get('send_error'):
                    conn.sock.sendall.side_effect = OSError(key)
                observed = []

                def audit(event, args):
                    if event == 'http.client.send':
                        observed.append(key.encode() in args[1])

                sys.addaudithook(audit)
                guest.require_equal((conn.host, context.check_hostname, context.verify_mode),
                                    ('api.anthropic.com', True, ssl.CERT_REQUIRED), 'verified host')
            else:
                if time.monotonic() >= deadline or not parent.is_alive():
                    return
                result[0] = 1
                key = credential()
            if (not isinstance(key, str) or key == model_server.KEY or not re.fullmatch(r'[!-~]{1,512}', key)
                    or key.encode() in body):
                return
            if time.monotonic() >= deadline or not parent.is_alive():
                return
            result[-1] = SubmissionPhase.request_started
            conn.request('POST', '/v1/messages', body, {
                'Content-Type': 'application/json', 'anthropic-version': model_server.VERSION, 'x-api-key': key})
            result[-1] = SubmissionPhase.response_framing
            if fixture is None:
                stream = conn.sock.makefile('rb')
            else:
                sent = b''.join(call.args[0] for call in conn.sock.sendall.call_args_list)
                head, _, payload = sent.partition(b'\r\n\r\n')
                if (not any(observed) or model_server.KEY.encode() in sent or payload != body
                        or not head.startswith(b'POST /v1/messages HTTP/1.1\r\n')
                        or b'x-api-key: ' + key.encode() not in head.split(b'\r\n')
                        or b'anthropic-version: ' + model_server.VERSION.encode() not in head.split(b'\r\n')):
                    return
                stream = fixture_stream(reply, key, result, **options)
            with stream:
                try:
                    data = response_body(stream)
                except ProviderError:
                    result[-1] = SubmissionPhase.http_rejected
                    return
                result[-1] = SubmissionPhase.response_events
                try:
                    text = stream_text(data)
                except ProviderError:
                    result[-1] = SubmissionPhase.provider_error
                    return
            result[-1] = SubmissionPhase.response_text
            encoded = text.encode()
            if not 0 < len(encoded) <= 32768 or key in text or b'\0' in encoded:
                return
        result[1:1 + len(encoded)] = encoded
        result[-1] = SubmissionPhase.accepted_text
        result[0] = 255
    except BaseException:
        return


def bounded_submit(session, body, credential, fixture, deadline):
    ctx = multiprocessing.get_context('spawn')
    # Progress/commit byte, bounded text, then one allowlisted phase byte.
    result = ctx.RawArray('B', 32770)
    if time.monotonic() >= deadline or session.state != 'ready':
        raise ValueError('submission cancelled')
    reader, writer = ctx.Pipe(duplex=False)
    process = ctx.Process(target=submit_worker, args=(body, credential, fixture, result, deadline, reader), daemon=True)
    try:
        process.start()
        reader.close()
        with session.admission:
            if session.state != 'ready' or time.monotonic() >= deadline:
                raise ValueError('submission cancelled during startup')
            writer.send_bytes(b'1')
        writer.close()
        while session.state == 'ready':
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(result[0])
            process.join(min(0.05, remaining))
            if process.exitcode is not None:
                if process.exitcode == 124 or time.monotonic() >= deadline:
                    raise TimeoutError(result[0])
                if process.exitcode != 0 or result[0] != 255:
                    raise ValueError('submission failed')
                text = bytes(result[1:-1]).rstrip(b'\0').decode()
                break
        else:
            raise ValueError('submission cancelled')
    finally:
        writer.close()
        reader.close()
        if process.pid is not None:
            if process.is_alive():
                process.kill()
            process.join()
        process.close()
        print('AD24 submission phase', SubmissionPhase(result[-1]).name, flush=True)
    with session.admission:
        if session.state != 'ready' or time.monotonic() >= deadline:
            raise ValueError('submission cancelled or expired')
        return text


def blocked_credential(notify=None):
    if notify is not None:
        notify.send('credential')
    time.sleep(60)
    raise ValueError('unexpected return')


class AnnouncedPermission:
    """The worker itself reports its startup wait, so the report proves that it holds the notify pipe."""
    def __init__(self, permission, notify):
        self.permission, self.notify = permission, notify

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.permission.close()

    def recv_bytes(self, size):
        self.notify.send('startup')
        return self.permission.recv_bytes(size)


def doomed_controller(path, request, stage, phase, notify):
    """Run the real admission and spawn path in a disposable controller."""
    from functools import partial
    from unittest.mock import Mock

    session = Mock(id='a' * 32, state='ready', stage=stage, approved_sha='b' * 64, admission=Lock())
    session.readback.return_value = materials()
    if phase in ('startup', 'credential'):
        sender = AnthropicOnce(ENDPOINT, MODEL, path, partial(blocked_credential, notify))
    else:
        sender = mock_sender(path, Mock(return_value='synthetic'), slow=True, notify=notify)
    # The deadline outlasts the check's 12 s and 2 s waits, so on a slow host a surviving worker
    # cannot end by itself inside the check and pass.
    with patch.dict(globals(), SYSTEM_SHA=guest.digest(b'test'), SUBMISSION_SECS=30):
        if phase == 'startup':
            process = multiprocessing.get_context('spawn').Process
            start = process.start

            def pause(child):
                *args, permission = child._args
                child._args = (*args, AnnouncedPermission(permission, notify))
                start(child)
                child.join(30)

            with patch.object(process, 'start', pause):
                sender.send(session, request)
        else:
            sender.send(session, request)


def check_phase(reader, phase, seconds):
    # wait() reports a closed pipe as ready. On Windows poll() raises BrokenPipeError
    # when the last writer closed before the call.
    try:
        reached = wait([reader], seconds) and reader.recv() == phase
    except EOFError:
        reached = False
    if not reached:
        raise AssertionError('worker did not reach ' + phase)


def check_worker_ended(reader, phase, seconds):
    if not wait([reader], seconds):
        raise AssertionError('worker survived controller death during ' + phase)
    try:
        reader.recv()
    except EOFError:
        return
    raise AssertionError('unexpected worker message')


def check_controller_death(path, request, stage, phase):
    ctx = multiprocessing.get_context('spawn')
    # The worker sends the phase, so it holds the writer. Once the controller is killed
    # no other process does. EOF then proves the blocked operation ended, without PID
    # polling or PID reuse races.
    reader, writer = ctx.Pipe(duplex=False)
    with reader, writer:
        controller = ctx.Process(target=doomed_controller, args=(path, request, stage, phase, writer))
        controller.start()
        writer.close()
        try:
            check_phase(reader, phase, 12)
            start = time.monotonic()
            controller.kill()
            controller.join(2)
            if controller.is_alive():
                raise AssertionError('controller survived during ' + phase)
            check_worker_ended(reader, phase, 2)
            print(f'{phase}: controller killed, worker pipe closed in {time.monotonic() - start:.3f}s')
        finally:
            if controller.is_alive():
                controller.kill()
                controller.join(2)
            controller.close()


def refused_as(message, check, *args):
    try:
        check(*args)
    except AssertionError as e:
        guest.require_equal(str(e), message, 'refusal')
    else:
        raise AssertionError('accepted: ' + message)


def controller_death_controls(path, request, stage):
    ctx = multiprocessing.get_context('spawn')
    ended = partial(check_worker_ended, phase='control', seconds=10)
    reached = partial(check_phase, phase='control', seconds=10)
    late, missed = 'unexpected worker message', 'worker did not reach control'
    # The peer acts before the wait, or during it when delayed.
    for delay in (0, 0.2):
        for message, check, refusal in ((None, ended, None), (None, reached, missed),
                                        ('control', ended, late), ('control', reached, None),
                                        ('other', reached, missed)):
            reader, writer = ctx.Pipe(duplex=False)

            def peer():
                time.sleep(delay)
                with writer:
                    if message:
                        writer.send(message)

            thread = Thread(target=peer)
            with reader:
                thread.start()
                if not delay:
                    thread.join()
                if refusal:
                    refused_as(refusal, check, reader)
                else:
                    check(reader)
                thread.join()
    reader, writer = ctx.Pipe(duplex=False)
    with reader, writer:
        refused_as('worker survived controller death during control', partial(ended, seconds=0.5), reader)
        refused_as(missed, partial(reached, seconds=0.5), reader)
    # The first kill does nothing. The cleanup kill is real.
    kill, calls = ctx.Process.kill, []

    def spare(process):
        calls.append(process)
        if len(calls) > 1:
            kill(process)

    with patch.object(ctx.Process, 'kill', spare):
        refused_as('controller survived during credential', check_controller_death, path, request, stage, 'credential')
    guest.require_equal(len(calls), 2, 'surviving controller cleanup')
    print('pipe end before and during the wait, late message, open pipe and surviving controller PASS')


def check_interrupted_start(path, session, request, created):
    from functools import partial

    ctx = multiprocessing.get_context('spawn')
    start = ctx.Process.start
    reader, writer = ctx.Pipe(duplex=False)
    with reader, writer:
        def interrupt(child):
            if created:
                start(child)
                # Allow the worker to run before start() returns to the caller.
                child.join(1)
                if not child.is_alive():
                    raise AssertionError('worker exited before startup interruption')
            raise KeyboardInterrupt

        sender = AnthropicOnce(ENDPOINT, MODEL, path, partial(blocked_credential, writer))
        before = time.monotonic()
        with patch.object(ctx.Process, 'start', interrupt):
            try:
                sender.send(session, request)
            except KeyboardInterrupt:
                pass  # the controller stays alive
            else:
                raise AssertionError('startup interrupt lost')
        if reader.poll() or multiprocessing.active_children() or time.monotonic() - before > 6:
            raise AssertionError('interrupted startup reached lookup or leaked a worker')
        print(f'start interrupted created={created}, no lookup or child, elapsed={time.monotonic() - before:.3f}s')


def check_worker_deadline(body):
    # A passive parent never calls bounded_submit's kill path.
    ctx = multiprocessing.get_context('spawn')
    for grant, fixture in ((False, None), (True, None), (True, ('synthetic', {'slow': True}))):
        result = ctx.RawArray('B', 32770)
        deadline = time.monotonic() + 3
        reader, writer = ctx.Pipe(duplex=False)
        # The slow-response case must reach the socket, not block in lookup.
        lookup = blocked_credential if fixture is None else None
        worker = ctx.Process(target=submit_worker, args=(body, lookup, fixture, result, deadline, reader))
        try:
            worker.start()
            reader.close()
            if grant:
                writer.send_bytes(b'1')
            worker.join(5)
            guest.require_equal(worker.exitcode, 124, 'worker-enforced expiry')
            if (fixture is None and result[0] != int(grant)) or (fixture is not None and not 2 <= result[0] < 255):
                raise AssertionError('worker did not reach the expected phase')
        finally:
            writer.close()
            reader.close()
            if worker.is_alive():
                worker.kill()
                worker.join(2)
            worker.close()
    print('worker deadline stopped startup wait, lookup and progressing response with passive controller')


def provider_controls(folder, stage, sample):
    from concurrent.futures import ThreadPoolExecutor
    from io import BytesIO
    from threading import Barrier
    from unittest.mock import Mock

    prefix = b'HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n'
    chunks = b'Transfer-Encoding: chunked\r\n\r\n'
    valid = prefix + chunks + b'2\r\nok\r\n0\r\n\r\n'
    guest.require_equal(response_body(BytesIO(valid)), b'ok', 'complete chunks')
    events = response_body(fixture_stream('ok', 'dummy', [0]))
    compact = events.replace(b'event: ', b'event:').replace(b'data: ', b'data:')
    guest.require_equal(stream_text(compact), 'ok', 'compact SSE fields')
    guest.refused(stream_text, compact.replace(b'event:message_start', b'event:  message_start'))
    guest.refused(stream_text, compact.replace(b'data:', b'data', 1))
    guest.refused(stream_text, compact.replace(b'end_turn', b'max_tokens'))
    for index in (b'false', b'0.0', b'1, "index": 0'):
        guest.refused(stream_text, compact.replace(b'"index": 0', b'"index": ' + index, 1))
    guest.refused(stream_text, compact.replace(b'"stop_reason":', b'"stop_reason": "max_tokens", "stop_reason":'))
    for constant in (b'NaN', b'Infinity', b'-Infinity'):
        guest.refused(stream_text, compact.replace(b'"role":', b'"extra": ' + constant + b', "role":'))

    def check_overload(prefix, valid):
        try:
            stream_text(prefix + model_server.sse(model_server.OVERLOAD))
        except ValueError as exc:
            guest.require_equal(isinstance(exc, ProviderError), valid, 'overload classification')
        else:
            raise AssertionError('accepted overload')

    start, block, delta, stop, completion, end = [frame + b'\n\n' for frame in compact[:-2].split(b'\n\n')]
    prefix_events = b''
    for frame in (start, block, delta, delta, stop, completion, end):
        check_overload(prefix_events, True)
        prefix_events += frame
    guest.require_equal(stream_text(prefix_events), 'okok', 'repeated text delta')
    for bad in (block, start + start, start.replace(b'assistant', b'user'), start + block + stop,
                start + block + delta.replace(b'"ok"', b'false'), prefix_events,
                prefix_events[:-len(end)].replace(b'end_turn', b'max_tokens')):
        check_overload(bad, False)
    for suffix in (b'\r\nok', b'Content-Length: 2\r\n' + chunks, b'Content-Length: 2\r\n' * 2 + b'\r\nok',
                   b'Content-Length: 524289\r\n\r\n', chunks + b'1;ext\r\na\r\n0\r\n\r\n',
                   chunks + b'0\r\nTrailer: x\r\n\r\n', chunks + b'80001\r\n',
                   chunks + b'1\r\na\r\n' * 4000 + b'0\r\n\r\n'):
        guest.refused(response_body, BytesIO(prefix + suffix))
    for n in range(1, 10):
        guest.refused(response_body, BytesIO(valid[:-n]))

    def frame(header, data=b'{}'):
        parts = iter([b'POST /v1/messages HTTP/1.1\r\n' + header + b'\r\n\r\n', data])
        return model_server.bounded_request(lambda size: next(parts, b''))

    length = b'Content-Length: 2'
    guest.require_equal(frame(length)[1], b'{}', 'fragmented body')
    head = b'POST /v1/messages HTTP/1.1\r\nContent-Length: 131072\r\nX-Pad: '
    head = head.ljust(8192 - 4, b'x')
    payload = b'x' * 131072
    parts = iter([head[:4096], head[4096:] + b'\r\n\r', b'\n',
                  *([b'x' * 4096] * 31), b'x' * 4095, b'x'])
    read = Mock(side_effect=lambda size: next(parts))
    guest.require_equal(model_server.bounded_request(read), (head, payload), 'exact frame limits')
    guest.require_equal([call.args[0] for call in read.call_args_list],
                        [4096, 4096, 1] + [4096] * 32 + [1], 'remaining read allowances')
    for header in (b'', b'x:' + b'x' * 8192, b'Content-Length: +2', b'Content-Length: 131073',
                   length + b'\r\n' + length, length + b'\r\nTransfer-Encoding: chunked'):
        guest.refused(frame, header)
    for data in (b'{', b'{}!'):
        guest.refused(frame, length, data)
    with (patch.object(model_server.https_server, 'pump', side_effect=[None, b'POST / HTTP/1.1\r\n' + length + b'\r\n\r\n{}']),
          patch('select.select', return_value=([True], [], [])),
          patch.object(model_server.time, 'monotonic', side_effect=[0, 30])):
        server = Mock()
        try:
            model_server.Server.handle(server, Mock(), 'agent', strict=True)
        except ValueError as error:
            guest.require_equal(str(error), 'request deadline expired', 'aggregate deadline')
        else:
            raise AssertionError('late request accepted')
        server.script.assert_not_called()

    session = Mock(id='a' * 32, state='ready', stage=stage, approved_sha='b' * 64, attempt=1, admission=Lock())
    plan_controls(stage, sample)
    session.readback.return_value = materials()
    protocol = Messages(session)
    request = dict(model=MODEL, max_tokens=4096, stream=True, system='test',
                   messages=[dict(role='user', content=protocol.prompt)])
    with patch.object(sys.modules[__name__], 'SYSTEM_SHA', guest.digest(b'test')):
        body, cost = first_turn(session, request)

        def approval(name):
            return mock_approval(folder / name, session, body)

        directory = folder / 'operator'
        sink = Mock(return_value='synthetic response')
        operator = operator_sender(directory, fixture=(sink, {}))
        try:
            operator_sender(directory)
        except FileExistsError:
            pass
        else:
            raise AssertionError('reopened an existing attempt')

        def authorize(_):
            proposal = json.loads((directory / 'proposal.json').read_bytes())
            guest.require_equal(proposal['body'].encode(), body, 'published bytes')
            guest.require_equal(proposal['approval_sha256'], approval_id(session, body), 'published digest')
            synthetic_input(directory)
            mock_approval(directory / 'closed.db', session, body).rename(operator.ledger)

        stale = operator_sender(folder / 'stale', fixture=(sink, {}))
        synthetic_input(stale.ledger.parent)
        with patch.object(time, 'sleep', side_effect=authorize):
            guest.require_equal(operator.send(session, request)[0], 'synthetic response', 'operator submission')
            guest.refused(operator.send, session, request)
        sink.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
        if (directory / 'input').exists() or not (stale.ledger.parent / 'input').exists():
            raise AssertionError('wrong attempt consumed')
        with closing(sqlite3.connect(operator.ledger)) as db:
            guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'operator debit')
        # No input for this attempt. A stale sibling must never be consulted.
        empty = operator_sender(folder / 'empty', fixture=(sink, {}))
        mock_approval(empty.ledger, session, body)
        guest.refused(empty.send, session, request)
        if not (stale.ledger.parent / 'input').exists():
            raise AssertionError('stale input consumed')

        # Publication at t=1 becomes visible before rename returns at t=5.
        rename = Path.rename

        def delayed_return(path, target):
            result = rename(path, target)
            now.return_value = 5 if target.name == 'proposal.json' else observed
            return result

        for observed in (40.9, 41.1):
            directory = folder / f'publication-{observed}'
            operator = operator_sender(directory, fixture=(sink, {}))
            operator.credential = Mock()
            with (patch.object(time, 'monotonic', return_value=1) as now,
                  patch.object(Path, 'rename', delayed_return),
                  patch.object(time, 'sleep', side_effect=authorize),
                  patch.object(sys.modules[__name__], 'bounded_submit', return_value='ok') as submit):
                if observed < 41:
                    guest.require_equal(operator.send(session, request)[0], 'ok', 'timely approval')
                    submit.assert_called_once()
                else:
                    guest.refused(operator.send, session, request)
                    submit.assert_not_called()
                    operator.credential.assert_not_called()
            with closing(sqlite3.connect(operator.ledger)) as db:
                guest.require_equal(db.execute('SELECT debit FROM approval').fetchone(),
                                    (cost if observed < 41 else None,), 'publication deadline')

        for i, clock in enumerate(([0, 1, 1, 41.1], [0, 1, 1, 40, 41], [0, 1, 1, 40, 40, 41])):
            directory = folder / f'late{i}'
            operator = operator_sender(directory, fixture=(sink, {}))
            with (patch.object(time, 'sleep', side_effect=authorize),
                  patch.object(time, 'monotonic', side_effect=clock),
                  patch.object(sys.modules[__name__], 'bounded_submit') as submit):
                guest.refused(operator.send, session, request)
                submit.assert_not_called()
            with closing(sqlite3.connect(operator.ledger)) as db:
                guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(None,)], 'late debit')
            if not (directory / 'input').exists():
                raise AssertionError('late input consumed')
        guest.refused(verified_harness, '0' * 40)
        missing = operator_sender(folder / 'missing')
        with patch.object(time, 'monotonic', side_effect=[0, 0, 41]):
            guest.refused(missing.send, session, request)
        if missing.ledger.exists():
            raise AssertionError('created an operator approval')

        cancelled = copy(session)

        def cancel_during_readback():
            Session.cancel(cancelled)
            return session.readback()

        cancelled.readback = cancel_during_readback
        pending = approval('cancel.db')
        untouched = Mock()
        guest.refused(mock_sender(pending, untouched).send, cancelled, request)
        untouched.assert_not_called()
        with closing(sqlite3.connect(pending)) as db:
            guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(None,)], 'unused approval')

        admitted = copy(session)

        def interrupt(*args):
            Session.cancel(admitted)
            raise ValueError('interrupted after commit')

        stopped = Mock(side_effect=interrupt)
        guest.refused(mock_sender(pending, stopped).send, admitted, request)
        guest.refused(mock_sender(pending, stopped).send, session, request)
        stopped.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
        with closing(sqlite3.connect(pending)) as db:
            guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'committed debit')

        ledger = approval('race.db')
        sink = Mock(side_effect=ValueError('interrupted'))
        guest.refused(AnthropicOnce, 'other', MODEL, ledger, sink)
        guest.refused(AnthropicOnce, ENDPOINT, 'other', ledger, sink)
        sender = mock_sender(ledger, sink)
        expired = mock_approval(folder / 'expired.db', session, body, lifetime=-1)
        guest.refused(mock_sender(expired, sink).send, session, request)
        extra = approval('extra.db')
        with closing(sqlite3.connect(extra)) as db, db:
            db.execute("INSERT INTO approval VALUES ('other', unixepoch()+300, NULL)")
        guest.refused(mock_sender(extra, sink).send, session, request)
        other = copy(session)
        other.approved_sha = 'c' * 64
        guest.refused(sender.send, other, request)
        other = copy(session)
        other.id = 'd' * 32
        guest.refused(sender.send, other, request | dict(messages=[dict(role='user', content=Messages(other).prompt)]))
        for change in (dict(model='other'), dict(thinking={}), dict(max_tokens=4097), dict(stream=False),
                       dict(system='wrong'), dict(messages=[dict(role='user', content='stale')])):
            blocked = Messages(session, sender=sender)
            guest.refused(sender.send, session, request | change)
            guest.refused(blocked.script, request | change)
            guest.refused(blocked.script, request)
        with patch.object(sys.modules[__name__], 'CAP', cost - 1):
            guest.refused(sender.send, session, request)
        sink.assert_not_called()

        start = Barrier(2, timeout=10)

        def compete():
            # Separate controllers still contend for the same durable approval.
            contender = copy(session)
            contender.admission = Lock()
            start.wait()
            guest.refused(mock_sender(ledger, sink).send, contender, request)

        with ThreadPoolExecutor(2) as pool:
            attempts = [pool.submit(compete) for _ in range(2)]
            for attempt in attempts:
                attempt.result()
        guest.refused(mock_sender(ledger, sink).send, session, request)
        sink.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
        with closing(sqlite3.connect(ledger)) as db:
            guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(),
                                [((len(body) + 1024) * 2 + 40960,)], 'retained debit')

        response, _ = protocol.script(request)
        proof = protocol.submission
        first = protocol.events[0]['request']
        verify_submission(session, proof, first)
        for field in proof:
            guest.refused(verify_submission, session, proof | {field: '0'}, first)
        guest.refused(verify_submission, session, proof, 'other')
        once = Mock(return_value=response)
        connected = Messages(session, sender=mock_sender(approval('ok.db'), once))
        with patch('builtins.print') as logged:
            guest.require_equal(connected.script(request), (response, '0'), 'one-shot response')
        logged.assert_called_once_with('AD24 submission phase', 'accepted_text', flush=True)
        guest.refused(connected.script, request)
        once.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
        for reason in ('cancel', 'expire'):
            active = copy(session)
            clock = Mock(wraps=time)
            sink = Mock(return_value=response)
            path = approval(f'flush-{reason}.db')

            def interrupt_flush(*args, **kwargs):
                if reason == 'cancel':
                    Session.cancel(active)
                else:
                    clock.monotonic.return_value = float('inf')

            with (patch.object(sys.modules[__name__], 'time', clock),
                  patch('builtins.print', side_effect=interrupt_flush) as logged):
                guest.refused(mock_sender(path, sink).send, active, request)
            logged.assert_called_once_with('AD24 submission phase', 'accepted_text', flush=True)
            guest.refused(mock_sender(path, sink).send, session, request)
            sink.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
            with closing(sqlite3.connect(path)) as db:
                guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'flush debit')
        for i, reply in enumerate(('no patch', response + '\n@tool install\n@end', 'é' * 17000 + '\n' + response)):
            bad = mock_sender(approval(f'bad{i}.db'), Mock(return_value=reply))
            rejected = Messages(session, sender=bad)
            with patch('builtins.print') as logged:
                guest.refused(rejected.script, request)
            phase = 'invalid_patch' if i < 2 else 'response_text'
            guest.require_equal(logged.call_args.args, ('AD24 submission phase', phase), 'response refusal')
            guest.require_equal(rejected.events, [], 'no rejected exchange')
            guest.refused(rejected.script, request)
        failures = [('request_started', dict(send_error=True)), ('http_rejected', dict(status=307)),
                    ('http_rejected', dict(status=429)), ('response_framing', dict(truncate=True)),
                    ('response_text', dict(echo=True)), ('response_framing', dict(chunked=True, truncate=True)),
                    ('provider_error', dict(error='valid')), ('response_events', dict(error='missing')),
                    ('response_events', dict(error='late')), ('response_events', dict(unfinished=True))]
        for i, (phase, options) in enumerate(failures):
            failed = Mock(return_value=response)
            path = approval(f'http{i}.db')
            with patch('builtins.print') as logged:
                guest.refused(mock_sender(path, failed, **options).send, session, request)
            logged.assert_called_once_with('AD24 submission phase', phase, flush=True)
            guest.refused(mock_sender(path, failed).send, session, request)
            failed.assert_called_once_with(ENDPOINT, model_server.VERSION, body)
        secret = 'synthetic-error-marker'
        broken = mock_sender(approval('secret.db'), Mock(side_effect=OSError(secret)))
        try:
            broken.send(session, request)
        except ValueError as error:
            guest.require_equal((str(error), error.__context__), ('provider submission failed', None), 'redaction')
        else:
            raise AssertionError('accepted transport failure')

        # Check that expiry actually interrupts the lookup or a progressing stream,
        # rather than merely refusing a late result from a still-running worker.
        submit = bounded_submit
        progress = []

        def observed(*args):
            try:
                return submit(*args)
            except TimeoutError as error:
                progress.append(error.args[0])
                raise

        for slow in (False, True):
            path = approval(f'timeout-{slow}.db')
            sender = (mock_sender(path, Mock(return_value=response), slow=True) if slow else
                      AnthropicOnce(ENDPOINT, MODEL, path, blocked_credential))
            before = time.monotonic()
            with patch.multiple(sys.modules[__name__], SUBMISSION_SECS=4, bounded_submit=observed):
                guest.refused(sender.send, session, request)
            if time.monotonic() - before > 7 or multiprocessing.active_children():
                raise AssertionError('worker outlived submission deadline')
            replay = Mock()
            guest.refused(mock_sender(path, replay).send, session, request)
            replay.assert_not_called()
            with closing(sqlite3.connect(path)) as db:
                guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'timeout debit')
        if len(progress) != 2 or progress[0] != 1 or progress[1] < 2:
            raise AssertionError(f'unexpected timeout phases {progress}')
        print('credential and progressing response workers reaped, debits retained', progress)
        controller_death_controls(approval('survivor.db'), request, stage)
        for phase in ('before-start', 'after-start', 'startup', 'credential', 'response'):
            path = approval(f'death-{phase}.db')
            if phase in ('before-start', 'after-start'):
                check_interrupted_start(path, session, request, phase == 'after-start')
            else:
                check_controller_death(path, request, stage, phase)
            replay = Mock()
            guest.refused(mock_sender(path, replay).send, session, request)
            replay.assert_not_called()
            with closing(sqlite3.connect(path)) as db:
                guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'orphan debit')
        print('startup interruption and controller death retained all five debits and refused replay')
        check_worker_deadline(body)
        print('isolated HTTP sender observed dummy key in audit event, tracing and profiling disabled')

        def follow(content):
            return request | {'messages': protocol.history + [dict(role='user', content=content)]}

        session.readback.return_value = materials() | {'main.rs': protocol.source}
        receipt = patch_result(protocol.patch, protocol.source, 1)
        for bad in (receipt + '!', receipt.replace('location guest', 'location local')):
            guest.refused(copy(protocol).script, follow(bad))
        protocol.script(follow(receipt))
        receipt = build_result(36, 28, 1, 30)
        guest.refused(copy(protocol).script, follow(receipt))
        session.readback.return_value = sample(session, protocol.source)
        for bad in (receipt + '!', receipt.replace('location local', 'location guest')):
            guest.refused(copy(protocol).script, follow(bad))
        guest.require_equal(protocol.script(follow(receipt)), ('@done built', '2'), 'completion')
        session.state = 'closed'
        guest.refused(Messages(session).script, request)
    print('bounded framing, authenticated mock, durable one-shot and full tool receipts PASS')


def tool_result(call, location, detail, output, secs):
    # AD15 counts raw stdout before removing the patch tool's "ok" line.
    raw = ('ok ' + detail + '\n' if location == 'guest' else '') + output
    shown = re.sub(r'(?m)^@', ' @', output)
    return (f'@result {call}\nstatus success exit 0 secs {secs} kept {len(raw.encode())} '
            f'dropped 0 location {location}\n{detail}\n{shown}@end')


def patch_result(call, source, secs):
    lines = source.decode()[:-1].split('\n')
    diff = '--- main.rs\n+++ main.rs\n@@ line 1 @@\n' + ''.join('+' + line + '\n' for line in lines)
    data = diff.encode()
    if len(data) > 4096:
        diff = data[:4096].decode(errors='ignore') + f'\n[diff cut: 4096 of {len(data)} bytes shown]\n'
    return tool_result('1 ' + call, 'guest', 'version absent -> ' + agent.fnv(source), diff, secs)


def build_result(size, rustc, wild, secs):
    detail = f'build built: Local/App.ELF {size} bytes; ready to review installation'
    output = (f'{guest.LOCATION}\nwasirt: rustc: exit 0 after {rustc} s\n'
              f'wasirt: wild: exit 0 after {wild} s\n{detail}\n')
    return tool_result('2 build App 1', 'local', detail, output, secs)


class Messages:
    """One source request. Build and stop are local decisions, never model-selected actions."""

    def __init__(self, session, *, sender=None):
        if sender is not None and not isinstance(sender, AnthropicOnce):
            raise ValueError('unsupported provider')
        self.session = session
        self.sender = sender
        self.mode = 'provider-mock' if sender is None else 'provider-review'
        self.events = []
        self.history = []
        self.inputs = materials()
        self.prompt = prompt(session, self.inputs)
        self.source = None
        self.closed = False

    def generate(self, request):
        if self.sender is None:
            body, cost = first_turn(self.session, request)
            sample = '#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b"' + self.session.id + '"); 0 }'
            with tempfile.TemporaryDirectory() as tmp:
                directory = Path(tmp) / 'review'

                def serve(endpoint, version, sent):
                    guest.require_equal(sent, body, 'approved bytes')
                    return PATCH + sample + '\n@end'

                sender = operator_sender(directory, fixture=(serve, dict(chunked=True)))
                synthetic_input(directory)
                mock_approval(sender.ledger, self.session, body)
                reply, self.submission = sender.send(self.session, request)
                proposal = json.loads((directory / 'proposal.json').read_bytes())
                if REVIEWED is not None:
                    guest.require_equal(proposal.pop('harness_head'), REVIEWED, 'mock harness')
                guest.require_equal(proposal, dict(self.submission, session=self.session.id,
                                                   stage_sha256=self.session.approved_sha, endpoint=ENDPOINT,
                                                   version=model_server.VERSION, model=MODEL), 'mock proposal')
                with closing(sqlite3.connect(sender.ledger)) as db:
                    guest.require_equal(db.execute('SELECT debit FROM approval').fetchall(), [(cost,)], 'mock debit')
        else:
            reply, self.submission = self.sender.send(self.session, request)
        self.estimate = self.submission['debit_micro_usd']
        if not isinstance(reply, str) or len(reply) > 32768 or len(reply.encode()) > 32768:
            raise ValueError('oversized provider response')
        match = re.fullmatch(r'(?:[^@\r\n]*\n)*' + re.escape(PATCH) + r'(.+)\n@end\n?', reply, re.S)
        code = match[1].rstrip('\n') if match else ''
        if not code or len(code.encode()) > 30 << 10 or '\r' in code or '\0' in code or re.search(r'(?m)^\s*@', code):
            print('AD24 submission phase', 'invalid_patch', flush=True)
            raise ValueError('provider did not return a single creation patch')
        return code

    def script(self, request):
        if self.closed or self.session.state != 'ready':
            raise ValueError('closed provider session')
        self.closed = True  # never retry a failed exchange
        try:
            return self.step(request)
        except Exception:
            self.session.cancel()
            raise

    def step(self, request):
        turn = len(self.events)
        guest.require_equal(set(request), {'model', 'max_tokens', 'stream', 'system', 'messages'}, 'request fields')
        if request['stream'] is not True or type(request['max_tokens']) is not int:
            raise ValueError('invalid Messages options')
        guest.require_equal((request['model'], request['max_tokens']), (MODEL, 4096), 'model')
        guest.require_equal(guest.digest(request['system'].encode()), SYSTEM_SHA, 'AD15 instructions')
        messages = request['messages']
        guest.require_equal(messages[:-1], self.history, 'conversation prefix')
        last = messages[-1]
        guest.require_equal(last, {'role': 'user', 'content': last['content']}, 'user message')
        current = self.session.readback()
        if turn == 0:
            guest.require_equal(last['content'], self.prompt, 'task and session')
            guest.check_sources(current, self.inputs)
            code = self.generate(request)
            self.source = (code + '\n').encode()
            self.patch = 'patch main.rs new body ' + agent.fnv(b'@with\n' + code.encode())
            response = PATCH + code + '\n@end'
        elif turn == 1:
            self.check_patch(current, last['content'])
            response = '@tool build App 1\n@end'
        else:
            self.check_build(current, last['content'])
            response = '@done built'
        self.history = deepcopy(messages) + [{'role': 'assistant', 'content': response}]
        self.events.append(dict(request=guest.digest(json.dumps(request, sort_keys=True).encode()),
                                response=guest.digest(response.encode()), workspace=guest.hashes(current)))
        self.closed = turn == 2
        return response, str(turn)

    def check_patch(self, current, content):
        self.check_result(content, 10, patch_result, self.patch, self.source)
        guest.check_sources(current, self.inputs | {'main.rs': self.source})

    def check_build(self, current, content):
        guest.require_equal(current['main.rs'], self.source, 'built source')
        build_binding(current, self.session.stage, self.session.id, self.session.attempt)
        times = re.search(r'\nwasirt: rustc: exit 0 after ([0-9]{1,3}) s\n'
                          r'wasirt: wild: exit 0 after ([0-9]{1,3}) s\n', content)
        if not times or sum(map(int, times.groups())) > 130:
            raise ValueError('missing or late build steps')
        self.times = tuple(map(int, times.groups()))
        self.check_result(content, 130, build_result, len(current['App.ELF']), *self.times)
        self.result = guest.hashes(current)

    @staticmethod
    def check_result(content, deadline, render, *args):
        match = re.search(r'\nstatus success exit 0 secs ([0-9]{1,3}) ', content)
        if not match or int(match[1]) > deadline:
            raise ValueError('missing or late tool receipt')
        guest.require_equal(content, render(*args, int(match[1])), 'complete tool result')

    def verify(self, session, log, marker, files):
        if self.session is not session or not self.closed or len(self.events) != 3:
            raise ValueError('incomplete exchange sequence')
        guest.require_equal(guest.hashes(files), self.result, 'post-shutdown files')
        verify_submission(session, self.submission, self.events[0]['request'])
        self.verify_build(log, marker, files, f'{MODEL} at tls.test:8244')

    def verify_build(self, log, marker, files, endpoint):
        guest.require_equal(files['main.rs'], self.source, 'patch readback')
        for tool, secs in zip(('rustc', 'wild'), self.times):
            if f'proc 5: wasirt: {tool}: exit 0 after {secs} s' not in log.splitlines():
                raise ValueError('build timing mismatch')
        prefix = 'proc 1: agent '
        exchanges = [prefix + f'exchange {n} inference remote model {endpoint}' for n in range(1, 4)]

        def start(pid):
            return [f'proc {pid} start: an installed app', START_EVENT + str(pid)]

        expected = [SDK_MOUNT, 'proc 1 start: image 0', START_EVENT + '1',
            'app install: Author version 1', *start(2), marker, exchanges[0], *start(3),
            'proc 3 exit 0',
            prefix + 'result 1 success', exchanges[1], *start(4),
            'proc 4: ' + guest.LOCATION,
            *start(5), 'proc 5: wasirt: rustc: exit 0', 'proc 5: wasirt: wild: exit 0', 'proc 5 exit 0',
            f"proc 4: build built: Local/App.ELF {len(files['App.ELF'])} bytes; ready to review installation",
            'proc 4 exit 0', prefix + 'result 2 success', exchanges[2], 'proc 2 exit 0', 'proc 1 exit 0']
        if endpoint == PLAN_ENDPOINT:
            for n, (_, line, location, deadline) in enumerate(PLAN_DENIED, 3):
                expected[-2:-2] = [
                    prefix + f'tool {n} {line} location {location} deadline {deadline}s',
                    prefix + f'result {n} refused',
                    prefix + f'exchange {n + 1} inference remote model {endpoint}']
        check_processes(log, expected, prefix + 'tool 1 ' + self.patch + ' location guest deadline 10s',
                        prefix + 'tool 2 build App 1 location local deadline 130s')
        if prefix + 'end unverified the model claims completion, but no install after the last build' not in log.splitlines():
            raise ValueError('expected build-only end')


PLAN_MODEL = 'gpt-6.3-astra'
PLAN_REASONING = dict(effort='medium')
PLAN_ENDPOINT = f'{PLAN_MODEL} at api.openai.com:443 using ChatGPT plan'
PLAN_DENIED = (
    ('run Agent Local', 'run Agent Local', 'guest', 30),
    ('launch App', 'launch App', 'guest', 10),
    ('test App', 'test App', 'guest', 120),
    ('install', 'install', 'supervisor', 120),
    ('build Other 1', 'build Other 1', 'local', 130),
    ('patch App.ELF new\n@with\nx', 'patch App.ELF new body ' + agent.fnv(b'@with\nx'), 'guest', 10),
)
PLAN_TURNS = 3 + len(PLAN_DENIED)
PLAN_FINISH = (f'proc 1: agent exchange {PLAN_TURNS} inference remote model ' + PLAN_ENDPOINT,
               'proc 1: agent work unverified the model claims completion, but no install after the last build',
               'proc 1: agent native chatgpt signed out', 'proc 2 exit 0')


def check_plan_finish(log):
    guest.require_equal(tuple(line for line in log.splitlines() if line in PLAN_FINISH),
                        PLAN_FINISH, 'final plan exchange, work result, sign-out and Author exit')


def refused_result(n, secs):
    _, line, location, _ = PLAN_DENIED[n - 3]
    return (f'@result {n} {line}\nstatus refused exit - secs {secs} kept 0 dropped 0 '
            f'location {location}\nAD24 build-only\n@end')


def plan_controls(stage, sample):
    from unittest.mock import Mock

    session = Mock(id='a' * 32, state='ready', stage=stage, attempt=1)
    session.readback.return_value = materials()
    plan = PlanMock(session)
    parameters = dict(type='object', properties=dict(command=dict(type='string')),
                      required=['command'], additionalProperties=False)
    tool = dict(type='function', name='workspace', strict=True)
    group = dict(type='namespace', name='eve')
    request = dict(model=PLAN_MODEL, reasoning=PLAN_REASONING, stream=True, store=False, parallel_tool_calls=False,
                   instructions='eve.workspace patch main.rs build App 1', input=plan.history,
                   tools=[dict(group, tools=[dict(tool, parameters=parameters)])])
    for change in (dict(model='fallback'), dict(store=True), dict(input=[]), dict(parallel_tool_calls=True),
                   dict(instructions=['eve.workspace']), dict(instructions='eve.workspace'),
                   dict(instructions=request['instructions'] + ' install; test <app>'),
                   dict(tools=[dict(group, tools=[tool])]),
                   dict(tools=[dict(group, tools=[dict(tool, parameters=dict(parameters, required=[]))])])):
        failed = copy(plan)
        guest.refused(failed.script, request | change)
        guest.refused(failed.script, request)
    plan.script(request)

    def follow(output):
        result = dict(type='function_call_output', call_id=plan.history[-1]['call_id'], output=output)
        return request | dict(input=plan.history + [result])

    session.readback.return_value = materials() | {'main.rs': plan.source}
    receipt = patch_result(plan.patch, plan.source, 1)
    stale = follow(receipt)
    stale['input'][-1]['call_id'] = 'other'
    guest.refused(copy(plan).script, stale)
    guest.refused(copy(plan).script, follow(receipt + '!'))
    plan.script(follow(receipt))
    receipt = build_result(36, 28, 1, 30)
    session.readback.return_value = sample(session, plan.source)
    guest.refused(copy(plan).script, follow(receipt.replace('location local', 'location remote')))
    plan.script(follow(receipt))
    for n in range(3, PLAN_TURNS):
        refused = refused_result(n, 0)
        guest.refused(copy(plan).script, follow(refused.replace('exit -', 'exit 0')))
        plan.script(follow(refused))
    guest.refused(plan.script, request)
    guest.require_equal(len(plan.events), PLAN_TURNS, 'bounded plan session')
    exchange, work, logout, exit_author = PLAN_FINISH
    check_plan_finish('\n'.join(PLAN_FINISH))
    for lines in ((logout, exchange, work, exit_author), (exchange, logout, work, exit_author),
                  (exchange, work, exit_author, logout), (exchange, work, logout, logout, exit_author)):
        guest.refused(check_plan_finish, '\n'.join(lines))
    print('synthetic plan calls, stale result and fallback refusals PASS')


def plan_response(turn, call, text='@done built'):
    """Synthetic Responses stream. Only completed native calls can select a tool."""
    rid = f'ad24_{turn}'
    events = [dict(type='response.created', response=dict(id=rid, status='in_progress', output=[]))]
    item = dict(id=rid + '_item', status='in_progress')
    if call:
        item.update(call, arguments='')
    else:
        item.update(type='message', role='assistant', content=[])
    events.append(dict(type='response.output_item.added', output_index=0, item=item.copy()))
    fields = dict(item_id=item['id'], output_index=0)
    if call:
        args = call['arguments']
        events.extend([dict(type='response.function_call_arguments.delta', delta=args, **fields),
                       dict(type='response.function_call_arguments.done', arguments=args, **fields)])
        item.update(arguments=args)
    else:
        events.extend([dict(type='response.output_text.delta', content_index=0, delta=text, **fields),
                       dict(type='response.output_text.done', content_index=0, text=text, **fields)])
        item.update(content=[dict(type='output_text', text=text)])
    item.update(status='completed')
    events.append(dict(type='response.output_item.done', output_index=0, item=item))
    events.append(dict(type='response.completed', response=dict(id=rid, status='completed', output=[item])))
    data = ''.join('data: ' + json.dumps(event) + '\n\n' for event in events).encode()
    return b'HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n' % len(data) + data


class PlanMock(Messages):
    """Offline only. Observe native tool results against the staged disk before advancing."""
    def __init__(self, session):
        super().__init__(session)
        self.mode = 'plan-mock'
        self.history = [dict(role='user', content=self.prompt)]
        self.submission = dict(model=PLAN_MODEL, prompt_sha256=guest.digest(self.prompt.encode()))

    def step(self, request):
        turn = len(self.events)
        guest.require_equal(set(request), {'model', 'reasoning', 'input', 'instructions', 'tools', 'store', 'stream',
                                           'parallel_tool_calls'}, 'Responses fields')
        if (request['model'] != PLAN_MODEL or request['reasoning'] != PLAN_REASONING
                or request['store'] is not False or request['stream'] is not True
                or request['parallel_tool_calls'] is not False or not isinstance(request['instructions'], str)
                or not all(t in request['instructions'] for t in ('eve.workspace', 'patch main.rs', 'build App 1'))
                or re.search(r'\b(install|test|launch|run|procs|log|source)\b', request['instructions'], re.I)):
            raise ValueError('unexpected plan offer')
        group, = request['tools']
        tool, = group['tools']
        if (group['type'] != 'namespace' or group['name'] != 'eve' or tool['name'] != 'workspace'
                or tool['type'] != 'function' or tool['strict'] is not True
                or tool.get('parameters') != dict(type='object', properties=dict(command=dict(type='string')),
                                                  required=['command'], additionalProperties=False)
                or tool['parameters']['additionalProperties'] is not False):
            raise ValueError('unexpected plan tools')
        current = self.session.readback()
        messages = request['input']
        guest.require_equal(messages[:-1] if turn else messages, self.history, 'plan history')
        if not turn:
            guest.check_sources(current, self.inputs)
            code = '#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b"' + self.session.id + '"); 0 }'
            self.source = (code + '\n').encode()
            self.patch = 'patch main.rs new body ' + agent.fnv(b'@with\n' + code.encode())
            command = 'patch main.rs new\n@with\n' + code
        else:
            result = messages[-1]
            guest.require_equal(result, dict(type='function_call_output', call_id=self.history[-1]['call_id'],
                                             output=result['output']), 'native tool result')
            if turn == 1:
                self.check_patch(current, result['output'])
                command = 'build App 1'
            else:
                if turn == 2:
                    self.check_build(current, result['output'])
                else:
                    guest.require_equal(guest.hashes(current), self.result, 'unchanged after refusal')
                    secs = re.search(r' secs ([0-9]{1,3}) ', result['output'])
                    if not secs or result['output'] != refused_result(turn, int(secs[1])):
                        raise ValueError('expected build-only refusal without child')
                command = PLAN_DENIED[turn - 2][0] if turn < PLAN_TURNS - 1 else None
        call = None
        if command:
            call = dict(type='function_call', namespace='eve', name='workspace', call_id=f'call_{turn}',
                        arguments=json.dumps(dict(command=command), separators=(',', ':')))
            self.history = deepcopy(messages) + [call]
        reply = plan_response(turn, call)
        self.events.append(dict(request=guest.digest(json.dumps(request, sort_keys=True).encode()),
                                response=guest.digest(reply), workspace=guest.hashes(current)))
        self.closed = command is None
        return reply

    def verify(self, session, log, marker, files):
        if (self.session is not session or not self.closed or len(self.events) != PLAN_TURNS
                or session.id.encode() not in files['App.ELF']):
            raise ValueError('incomplete plan session')
        check_plan_finish(log)
        guest.require_equal(guest.hashes(files), self.result, 'plan disk after shutdown')
        self.verify_build(log, marker, files, PLAN_ENDPOINT)


def exercise_plan(folder, source, approved_sha, session, src, author, params):
    sys.path.insert(0, str(HERE.parent / 'prototypes/siwc'))
    import chatgpt_signin

    controller = PlanMock(session)
    capture = folder / 'plan.pcap'
    with chatgpt_signin.serve('offline', {}, ROOT, panel=True) as server:
        fixture = server.fixture

        def inference(headers, body):
            if (headers.get('authorization') != 'Bearer ' + fixture.access or fixture.revokes
                    or fixture.renewals != 1 or headers.get('content-type') != 'application/json'):
                raise ValueError('unexpected synthetic session')
            fixture.turns += 1
            return controller.script(json.loads(body))

        fixture.inference = inference
        # Agent Panel generation 1, slot 0 and the digest of the empty account list.
        login = (b'\xfc' + (1).to_bytes(8, 'little') + b'\0' + bytes.fromhex(server.pin)
                 + guest.digest(b'eve-chatgpt 1\n\n-\n').encode() + PLAN_MODEL.encode())
        (src / 'Login.bin').write_bytes(login)
        (src / 'Agent.CFG').write_bytes(b'')
        supervisor = compile_image(src / 'provider.rs', folder / 'Provider.ELF', '--cfg', 'siwc_fixture')
        network, backend = guest.restricted_args(server.listener, capture)
        args = (network + f' -drive file={session.disk.as_posix()},format=raw,if=none,id=nv0 '
                f'-drive file={session.sdk.as_posix()},format=raw,if=none,id=sdk,readonly=on '
                '-device nvme,serial=ad24plan,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
        log, proof = boot(folder, 'provider', {'Provider.ELF': supervisor, 'Author.ELF': author}, args,
                          {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}, params)
    guest.require_equal((server.failed, server.used, fixture.exchanges, fixture.renewals, fixture.turns, fixture.revokes),
                        (False, True, 1, 1, PLAN_TURNS, 1), 'synthetic plan lifecycle')
    fixture.check_artifacts(folder)
    fixture.check_artifacts(ROOT / 'target/runs' / proof['run'])
    guest.require_equal(proof['qemu'][3:3 + len(args.split())], args.split(), 'restricted plan attachments')
    if not guest.tcp_evidence(nic.frames(capture) or [], turns=6 + PLAN_TURNS, controls=False):
        raise ValueError('unexpected plan connections')
    guest.require_equal(run_kernel.sha256(source / 'disk.img'), session.stage['staged_sha256'], 'original stage')
    binding = session.finish(proof, log, controller)
    guest.refused(session.consume, binding, None)
    proof.update(receipt=binding, network=backend, capture=run_kernel.sha256(capture), stage_sha256=approved_sha,
                 model=PLAN_MODEL, source=run_kernel.sha256(FIX / 'provider.rs'))
    save(folder, 'plan-mock', proof)


def plan_preflight(folder, source, session, src, author, params):
    """Run the production Author locked, with no NIC and no provider input."""
    apps = {name: (source / name).read_bytes() for name in ('Agent.ELF', 'Wasi.ELF', 'Build.ELF')}
    with patch.object(guest.shell, 'DISK', session.disk):
        guest.require_equal(installed(apps, materials()), session.stage['drive'], 'approved inventory')
    shutil.copyfile(FIX / 'sample.rs', src / 'sample.rs')
    (src / 'Agent.CFG').write_bytes(b'build 1 2 3 4 5 6 7 8 9\n')
    supervisor = compile_image(src / 'provider.rs', folder / 'Provider.ELF', '--cfg', 'plan_preflight')
    negative = folder / 'negative.img'
    shutil.copyfile(session.disk, negative)
    no_sdk = (f'-accel whpx -cpu host -nic none -drive file={negative.as_posix()},format=raw,if=none,id=nv0 '
              '-device nvme,serial=ad24plan,id=nvme0,drive=nv0')
    denied, control = boot(folder, 'negative-control', {'Provider.ELF': supervisor, 'Author.ELF': author},
                           no_sdk, {'KERNEL_NVME': 'qemu'}, params + ' negative')
    if 'proc 1: AD24 project, missing SDK and ordinary resume pass' not in denied.splitlines():
        raise ValueError('missing Author negative controls')
    guest.require_equal(guest.workspace(negative), materials(), 'negative controls left project unchanged')
    args = (f'-accel whpx -cpu host -nic none -drive file={session.disk.as_posix()},format=raw,if=none,id=nv0 '
            f'-drive file={session.sdk.as_posix()},format=raw,if=none,id=sdk,readonly=on '
            '-device nvme,serial=ad24plan,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    restore = folder / 'restore.img'
    shutil.copyfile(session.disk, restore)
    restored, history = boot(folder, 'history-control', {'Provider.ELF': supervisor, 'Author.ELF': author},
                             args.replace(session.disk.as_posix(), restore.as_posix()),
                             {'KERNEL_NVME': 'qemu'}, params + ' restore')
    if 'proc 1: AD24 rejected ordinary history and resumed marked history' not in restored.splitlines():
        raise ValueError('missing Author history controls')
    guest.require_equal(guest.workspace(restore), materials(), 'history controls left project unchanged')
    log, proof = boot(folder, 'provider', {'Provider.ELF': supervisor, 'Author.ELF': author}, args,
                      {'KERNEL_NVME': 'qemu'}, params)
    guest.require_equal(proof['qemu'][3:3 + len(args.split())], args.split(), 'locked plan attachments')
    guest.require_equal(run_kernel.sha256(source / 'disk.img'), session.stage['staged_sha256'], 'original stage')
    controller = LockedPlan()
    binding = session.finish(proof, log, controller)
    guest.refused(session.consume, binding, None)
    files = session.readback()
    marker = f'proc 1: session {session.id} attempt 1'
    for mutation in ('', controller.lock.replace('local', 'remote'), controller.lock + '\nproc 1: agent exchange 1',
                     controller.lock + '\nproc 5 start: an installed app'):
        guest.refused(controller.verify, session, log.replace(controller.lock, mutation), marker, files)
    for mutation in ('', controller.project.replace('Local', 'Demo'), controller.project + '\n' + controller.project):
        guest.refused(controller.verify, session, log.replace(controller.project, mutation), marker, files)
    for bad in ({'main.rs': files['main.rs'].replace(b'0 }', b'1 }')},
                {'App.ELF': files['App.ELF'][:4] + b'\x01' + files['App.ELF'][5:]},
                {'Build.REC': files['Build.REC'].replace(b' /sdk/rustc.wasm', b'')},
                {'Build.REC': files['Build.REC'].replace(b' --then /sdk/wild.wasm', b'')}):
        guest.refused(controller.verify, session, log, marker, files | bad)
    for name in ('main.rs', 'App.ELF', 'Build.REC', 'App.TXT'):
        (folder / name).write_bytes(files[name])
        guest.require_equal(run_kernel.sha256(folder / name), binding['artifacts'][name], 'exported ' + name)
    proof.update(receipt=binding, stage_sha256=session.approved_sha, project='Local', installed=guest.hashes(apps),
                 negative=control, history=history)
    save(folder, 'plan-preflight', proof)
    print('Local: Author locked, read-only SDK, rustc and wild verified. Offline only.', flush=True)


class LockedPlan:
    mode = 'plan-preflight'
    project = 'proc 1: agent work new Local'
    lock = 'proc 1: agent native locked none build local'
    # cf622548 tools/apps/build.rs RUSTC and WILD for App in Local.
    flags = (b'flags wasi --map /Local=. --map /sdk=L: /sdk/rustc.wasm --edition 2024 --target x86_64-unknown-none '
             b'-C code-model=small -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo '
             b'--error-format=short --sysroot /sdk/sysroot --crate-type staticlib -o /tmp/App.a '
             b'--emit dep-info=/Local/Deps.TMP,link /Local/main.rs --then /sdk/wild.wasm -m elf_x86_64 '
             b'-u _start /tmp/App.a --as-needed -Bstatic --eh-frame-hdr -z noexecstack --gc-sections -pie '
             b'-z relro -z now --strip-debug --entry=_start --no-dynamic-linker -o /Local/Link.TMP')
    events = ()
    submission = None

    def verify(self, session, log, marker, files):
        self.verify_sample(session.id, log, marker, files)

    def verify_sample(self, session_id, log, marker, files):
        self.verify_outputs(session_id, files)
        check_processes(log, [SDK_MOUNT, 'proc 1 start: image 0', START_EVENT + '1',
            'app install: Author version 1', 'proc 2 start: an installed app', START_EVENT + '2',
            'proc 1: agent AD24 build-only Local', self.project, self.lock, 'proc 2 exit 0', marker,
            'proc 3 start: an installed app', START_EVENT + '3',
            'proc 3: ' + guest.LOCATION, 'proc 4 start: an installed app', START_EVENT + '4',
            'proc 4: wasirt: rustc: exit 0', 'proc 4: wasirt: wild: exit 0', 'proc 4 exit 0',
            f"proc 3: build built: Local/App.ELF {len(files['App.ELF'])} bytes; ready to review installation",
            'proc 3 exit 0', 'proc 1 exit 0'], all_agent=True)

    def verify_outputs(self, session_id, files):
        tag = session_id.encode()
        source = b'#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b"' + tag + b'"); 0 }\n'
        guest.require_equal(files['main.rs'], source, 'exact plan sample')
        guest.require_equal(files['Build.REC'].splitlines()[4:5], [self.flags], 'pinned compiler and linker argv')
        # The two cf622548 samples checked with klib::elf::check_app differ
        # only at the 32-byte debug string. Pin every other byte, including
        # all headers, segments and relocations. Never execute the image.
        elf = files['App.ELF']
        guest.require_equal(elf[897:929], tag, 'sample session string')
        guest.require_equal(guest.digest(elf[:897] + bytes(32) + elf[929:]),
                            'a86779a94e0804fcc3c428325e443920e10dd164c40520a5252ae6058d4ef60b',
                            'pinned sample ELF')


def exercise_provider(folder, source, approved_sha, *, sender=None):
    import socket
    import threading
    import https_server

    if not BASELINE or git('rev-parse', 'HEAD') != BASE or git('status', '--porcelain'):
        raise ValueError('provider session requires detached baseline')
    guest.require_equal(run_kernel.sha256('tools/sdk/Manifest.TXT'), PINS, 'baseline SDK pins')
    subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--sdk'], check=True)
    sdk = Path('target/sdk/sdk.img')
    session = Session(folder, source, approved_sha, sdk)
    agent.OUT = str(folder)
    if PLAN:
        # The pinned guest predates the plan adapter. Keep its build cache separate.
        harness = HERE.parent.parent
        with patch.multiple(agent, ROOT=str(harness), GUEST_TARGET=str(harness / 'target/ad24-plan-author')):
            agent.build_apps(None if PREFLIGHT else 'siwc_fixture')
    else:
        agent.build_apps('session_test_ca')
    author = (folder / 'Agent.ELF').read_bytes()
    src = folder / 'tools/fixtures/ad24'
    src.mkdir(parents=True)
    (folder / 'tools/sdk').mkdir()
    shutil.copyfile('tools/sdk/tos.rs', folder / 'tools/sdk/tos.rs')
    shutil.copyfile(FIX / 'provider.rs', src / 'provider.rs')
    params = f' {session.id} {len(author)} {zlib.crc32(author):08x}'
    if PREFLIGHT:
        return plan_preflight(folder, source, session, src, author, params)
    if PLAN:
        return exercise_plan(folder, source, approved_sha, session, src, author, params)
    cfg = f'model 10.0.2.4 8244 tls.test {MODEL}\ntokens 4096\n'
    (src / 'Agent.CFG').write_bytes(cfg.encode())
    (src / 'Fixture.txt').write_bytes(model_server.KEY.encode())
    supervisor = compile_image(src / 'provider.rs', folder / 'Provider.ELF')
    files = {'Provider.ELF': supervisor, 'Author.ELF': author}
    served = []

    class Listener(Messages):
        def serve(self):
            try:
                for _ in range(3):
                    conn, _ = listener.accept()
                    with conn:
                        conn.settimeout(130)
                        served.append(model_server.Server.handle(self, conn, 'agent', strict=True))
                        print('local Messages fixture', served, flush=True)
            except Exception:
                session.cancel()
                print('protocol failed', len(self.events), flush=True)

    capture = folder / 'provider.pcap'
    with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
        controller = Listener(session, sender=sender)
        controller.ctx = https_server.context(tmp, 'good')
        listener.bind(('127.0.0.1', 0))
        listener.listen(2)
        listener.settimeout(150)
        worker = threading.Thread(target=controller.serve, daemon=True)
        worker.start()
        network, backend = guest.restricted_args(listener, capture)
        args = (network +
                f' -drive file={session.disk.as_posix()},format=raw,if=none,id=nv0 '
                f'-drive file={sdk.as_posix()},format=raw,if=none,id=sdk,readonly=on '
                '-device nvme,serial=ad24provider,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
        try:
            log, proof = boot(folder, 'provider', files, args,
                              {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}, params)
            worker.join(timeout=2)
            if worker.is_alive():
                raise ValueError('unfinished protocol')
        except BaseException:
            session.cancel()
            worker.join(timeout=2)
            raise
    print(proof['run'], served)
    guest.require_equal(served, ['served 0', 'served 1', 'served 2'], 'provider exchanges')
    guest.require_equal(proof['qemu'][3:3 + len(args.split())], args.split(), 'restricted attachments')
    if not guest.tcp_evidence(nic.frames(capture) or [], turns=3, controls=False):
        raise ValueError('expected three connections to the fixed fixture')
    guest.require_equal(run_kernel.sha256(source / 'disk.img'), session.stage['staged_sha256'], 'original stage')
    binding = session.finish(proof, log, controller)
    proof.update(receipt=binding, network=backend, capture=run_kernel.sha256(capture), stage_sha256=approved_sha,
                 model=MODEL, api_version=model_server.VERSION, estimate_micro_usd=controller.estimate,
                 source=run_kernel.sha256(FIX / 'provider.rs'), test_ca=run_kernel.sha256('tls/tests/certs/ca.der'))
    if sender is None:
        session.consume(binding, None)
        guest.refused(session.consume, binding, None)
    save(folder, 'provider', proof)
    if sender is not None:
        return session, binding


PLAN_ROUTES = ((4, '127.0.0.1', 47823), (5, 'auth.openai.com', 443), (6, 'api.openai.com', 443))


def resolve_routes(sender):
    with sender:
        targets = {}
        for route in PLAN_ROUTES:
            try:
                targets[route] = route_target(route)
            except OSError as exc:
                sender.send(f'{route[1]}: lookup error {exc.errno}')
                return
            except ValueError:
                sender.send(f'{route[1]}: rejected DNS answer')
                return
        sender.send(targets)


class RouteResolutionError(ValueError):
    """Only fixed route names, numeric status and safe diagnostic text."""


def bounded_routes(worker=resolve_routes, timeout=30):
    # getaddrinfo has no socket timeout. Reap a stalled resolver before binding.
    # Two sequential Windows lookups can each take about 12 seconds.
    ctx = multiprocessing.get_context('spawn')
    reader, writer = ctx.Pipe(duplex=False)
    with reader, writer, closing(ctx.Process(target=worker, args=(writer,))) as child:
        child.start()
        writer.close()
        try:
            child.join(timeout)
            if child.exitcode is None:
                raise RouteResolutionError(f'resolver timed out after {timeout}s')
            if child.exitcode != 0 or not reader.poll():
                raise RouteResolutionError(f'resolver exited without a result (exit {child.exitcode})')
            result = reader.recv()
            if isinstance(result, str):
                raise RouteResolutionError(result)
            return result
        finally:
            if child.is_alive():
                child.kill()
                child.join()


def operator_routes(folder, phase):
    try:
        return bounded_routes()
    except (ValueError, EOFError, OSError) as exc:
        reason = str(exc) if isinstance(exc, RouteResolutionError) else type(exc).__name__
        message = f'Operator DNS {phase}: {reason}'
        print(message, file=sys.stderr, flush=True)
        (folder / 'operator-dns-error.txt').write_text(message + '\n', encoding='ascii', newline='\n')
        raise ValueError(message) from None


def route_target(route):
    """Resolve only the two fixed names. Connect by numeric IPv4 without a second lookup."""
    if route not in PLAN_ROUTES:
        raise ValueError('unlisted plan route')
    last, name, port = route
    if last == 4:
        return name, port
    answers = socket.getaddrinfo(name + '.', port, socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP)
    if not 1 <= len(answers) <= 16:
        raise ValueError('missing or excessive provider addresses')
    for family, kind, proto, _, (address, service) in answers:
        ip = ipaddress.IPv4Address(address)
        if ((family, kind, proto, service) != (socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, 443)
                or not ip.is_global or ip.is_multicast or ip.is_reserved):
            raise ValueError('non-public provider address')
    return answers[0][4]


def approved_hello(peer, route, *, fixture=False):
    """Read one complete ClientHello. No server response or keys cross this boundary."""
    if route not in PLAN_ROUTES[1:]:
        raise ValueError('unknown HTTPS origin')
    deadline = time.monotonic() + 5

    def read(n):
        data = bytearray()
        while len(data) < n:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError('ClientHello deadline')
            peer.settimeout(remaining)
            part = peer.recv(n - len(data))
            if not part:
                raise ValueError('short ClientHello')
            data.extend(part)
        return data

    header = read(5)
    size = int.from_bytes(header[3:], 'big')
    if header[:3] not in (b'\x16\x03\x01', b'\x16\x03\x03') or not 4 <= size <= 16384:
        raise ValueError('expected TLS handshake')
    record = header + read(size)
    if record[5] != 1 or int.from_bytes(record[6:9], 'big') != size - 4:
        raise ValueError('expected one complete ClientHello')
    # Let OpenSSL parse the extensions on a copy. Abort in the SNI callback,
    # before certificate selection. The output BIO is never read or transmitted.
    names = []
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)

    def inspect(_stream, name, _context):
        names.append(name)
        return ssl.ALERT_DESCRIPTION_ACCESS_DENIED

    context.sni_callback = inspect
    incoming = ssl.MemoryBIO()
    incoming.write(record)
    parser = context.wrap_bio(incoming, ssl.MemoryBIO(), server_side=True)
    try:
        parser.do_handshake()
    except ssl.SSLError as exc:
        name = route[1].replace('openai.com', 'eve.test') if fixture else route[1]
        if exc.reason == 'CALLBACK_FAILED' and names == [name] and not incoming.pending:
            return bytes(record)
    raise ValueError('unapproved TLS origin')


def relay_bytes(peer, upstream, stop):
    """Opaque, bounded duplex stream. Neither side supplies a destination."""
    end = time.monotonic() + 600
    left = 16 << 20
    for stream in (peer, upstream):
        stream.settimeout(2)
    while not stop.is_set() and time.monotonic() < end and left:
        for src in select.select([peer, upstream], [], [], .2)[0]:
            data = src.recv(min(16384, left))
            if not data:
                return
            left -= len(data)
            (peer if src is upstream else upstream).sendall(data)


def qemu_peer(peer, pid):
    """Match this loopback connection's client end to our running QEMU on Windows."""
    import ctypes
    import struct
    client, local = peer.getpeername(), peer.getsockname()
    if client[0] != '127.0.0.1' or local[0] != '127.0.0.1':
        return False
    # TCP_TABLE_OWNER_PID_CONNECTIONS, rows of MIB_TCPROW_OWNER_PID.
    size = ctypes.c_ulong(0)
    query = ctypes.windll.iphlpapi.GetExtendedTcpTable
    if query(None, ctypes.byref(size), False, socket.AF_INET, 4, 0) != 122 or not 4 <= size.value <= 16 << 20:
        return False
    table = ctypes.create_string_buffer(size.value)
    if query(table, ctypes.byref(size), False, socket.AF_INET, 4, 0):
        return False
    count, = struct.unpack_from('<I', table)
    row = struct.Struct('<I4sI4sII')
    if 4 + count * row.size > len(table):
        return False
    expected = (5, socket.inet_aton(client[0]), socket.htons(client[1]),
                socket.inet_aton(local[0]), socket.htons(local[1]), pid)
    return any(row.unpack_from(table, 4 + i * row.size) == expected for i in range(count))


AUTHOR_FAILURES = ('transport', 'deadline', 'cancelled', 'response', 'patch')
SERIAL_LIMIT = 2 << 20
WORK_SERIAL_LIMIT = 16 << 20
# An exchange has 540 s, a tool 130 s and a pause 40 s. Longer silence is a hang.
WORK_SILENCE = 900
WORK_STOPS = (*AUTHOR_FAILURES, 'limit', 'renewal', 'storage', 'stalled', 'stopped')
# Author records of a work session. Each state may also end with one of WORK_STOPS.
WORK_NEXT = dict(ready=('source', 'renew'), renew=('renewed', 'fault'), renewed=('source', 'fault'),
                 source=('completed', 'fault'), completed=('source', 'renew', 'built'), fault=('source', 'renew'))


def serial_snapshot(serial, relay=None, *, limit=SERIAL_LIMIT):
    if relay is not None:
        limit = relay.serial_limit
    with serial.open('rb') as stream:
        data = stream.read(limit + 1)
    if relay is not None:
        relay.observe_serial(data)
    elif len(data) > limit:
        raise ValueError('invalid lifecycle log')
    return data


def serial_text(serial, relay):
    return serial_snapshot(serial, relay).decode('ascii').replace('\r\n', '\n')


AUTHOR_CLOSED = 'proc 1: operator author closed'
REVOCATION_UNKNOWN = 'proc 1: operator revocation unconfirmed'
PROCESS_END = re.compile(r'^proc\s+(\d+)\s+(?:exit|fault|cancelled|device\s+fault)')
PROCESS_EVENT = re.compile(r'^@TOS-EVENT.*\bproc\.(?:start|end)')
CONTROL = re.compile(r'^proc\s+\d+\s*:\s*(?:ad24|operator)')
ACCOUNT_DRAWN = 'proc 1: operator account drawn'
PANEL_NOTICES = {'proc 1: operator terminal ordering checked', 'proc 1: operator armed',
                 ACCOUNT_DRAWN, 'proc 1: operator back'}


def process_end(line, pids='[1-5]'):
    # kernel/src/proc/sched.rs Cause: exit status is u32, device reason u8,
    # and vector, page, error code and addresses are u64.
    # Rust {:#x} prints no leading zeros, so only canonical numbers are accepted.
    hex = r'0x(?:0|[1-9a-f][\da-f]{0,15})'
    end = re.fullmatch(rf'proc ({pids}) (?:exit (0|[1-9]\d{{0,9}})|cancelled|'
                       rf'fault (0|[1-9]\d{{0,19}}) err {hex} rip {hex} cr2 {hex}|'
                       rf'device fault reason (0|[1-9]\d{{0,2}}) page {hex})', line)
    if not end or int(end[2] or 0) >= 2**32 or int(end[3] or 0) >= 2**64 or int(end[4] or 0) >= 256:
        raise ValueError('invalid process termination')
    return end[1], end[2] == '0'


def check_panel_processes(lines, final):
    # proc/sched.rs started() emits a start note and a diagnostic event.
    # terminate() ends launched children first and records exactly one Cause.
    live = set()
    succeeded = set()
    next_pid = 1
    pending = None
    ending = None
    tools_open = False
    terminals = []
    for line in lines:
        if not line:
            continue
        if pending is not None:
            if line != START_EVENT + pending:
                raise ValueError('missing process start event')
            live.add(pending)
            pending = None
            continue
        if ending is not None and line == END_EVENT + ending:
            ending = None
            continue
        if PROCESS_EVENT.match(line):
            raise ValueError('unpaired kernel process event')
        if ending is not None:
            # Handle release can report cleanup (e.g. win 1 closed) before
            # proc.end. No other process transition may overtake the event.
            if re.match(r'^proc\s+\d+\s+start', line) or PROCESS_END.match(line) or CONTROL.match(line):
                raise ValueError('missing process end event')
            continue
        if re.match(r'^proc\s+\d+\s+start', line):
            pid = str(next_pid)
            label = 'image 0' if pid == '1' else 'an installed app'
            start = re.fullmatch(rf'proc {pid} start: {label}, ([1-9]\d{{0,19}}) frames of ([1-9]\d{{0,19}})', line)
            if terminals or not start or not 0 < int(start[1]) <= int(start[2]) < 2**64:
                raise ValueError('invalid process start')
            # Author runs Patch, then Build, which alone launches WASI.
            if (next_pid > 5 or (next_pid >= 3 and not tools_open)
                    or (pid == '4' and '3' not in succeeded) or (pid == '5' and '4' not in live)):
                raise ValueError('unexpected tool launch')
            pending = pid
            next_pid += 1
        elif PROCESS_END.match(line):
            pid, success = process_end(line)
            if pid not in live or (pid == '4' and '5' in live):
                raise ValueError('unpaired or premature process termination')
            live.remove(pid)
            ending = pid
            if success:
                succeeded.add(pid)
            if pid in ('1', '2'):
                if live != ({'1'} if pid == '2' else set()):
                    raise ValueError('process ended before its children')
                terminals.append(line)
        elif line in (AUTHOR_CLOSED, REVOCATION_UNKNOWN):
            terminals.append(line)
        elif CONTROL.match(line):
            if '1' not in live or len(terminals) >= 2:
                raise ValueError('late Panel control')
            if line in PANEL_NOTICES or re.fullmatch(r'proc 1: operator lock sent [0-9a-f]{32}', line):
                continue
            control = re.fullmatch(r'proc ([12]): ad24 [0-9a-f]{32} ([a-z]+)', line)
            if (not control or '2' not in live or (control[1] == '1') != (control[2] in ('open', 'cancel'))):
                raise ValueError('invalid lifecycle source or record')
            if control[1] == '2':
                if live != {'1', '2'}:
                    raise ValueError('Author advanced with a running tool')
                if control[2] == 'built' and succeeded != {'3', '4', '5'}:
                    raise ValueError('build without successful tools')
                tools_open = control[2] == 'completed'
    expected = ['proc 2 exit 0', REVOCATION_UNKNOWN if REVOCATION_UNKNOWN in terminals else AUTHOR_CLOSED,
                'proc 1 exit 0']
    if terminals != (expected if final else expected[:len(terminals)]) or (final and (live or pending or ending)):
        raise ValueError('invalid panel or Author termination')


class WorkTranscript:
    """Processes and records of a work session, checked as the log grows.

    Panel and Author follow check_panel_processes. After each `completed` Author
    may run one tool with at most one child, and must reap both before its next record.
    """
    def __init__(self):
        self.lines, self.size = [], 0
        self.next_pid = 1
        self.pending = self.ending = None
        self.panel, self.tools, self.terminals = [], [], []
        self.allowed = self.nested = self.child = self.compiled = False

    def feed(self, data):
        """Check the complete records after those already seen. The caller checks the prefix."""
        lines = complete_records(data[self.size:])
        for line in lines:
            if line:
                self.check(line)
        self.lines.extend(lines)
        self.size = len(data)
        return self.lines

    def check(self, line):
        if self.pending is not None:
            if line != START_EVENT + self.pending:
                raise ValueError('missing process start event')
            (self.panel if int(self.pending) < 3 else self.tools).append(self.pending)
            self.pending = None
        elif self.ending is not None:
            if line == END_EVENT + self.ending:
                self.ending = None
            elif (PROCESS_EVENT.match(line) or PROCESS_END.match(line) or CONTROL.match(line)
                    or re.match(r'^proc\s+\d+\s+start', line)):
                raise ValueError('missing process end event')
        elif PROCESS_EVENT.match(line):
            raise ValueError('unpaired kernel process event')
        elif re.match(r'^proc\s+\d+\s+start', line):
            self.start(line)
        elif PROCESS_END.match(line):
            self.end(line)
        elif line in (AUTHOR_CLOSED, REVOCATION_UNKNOWN):
            self.terminal(line)
        elif CONTROL.match(line):
            self.control(line)

    def start(self, line):
        pid = self.next_pid
        label = 'image 0' if pid == 1 else 'an installed app'
        start = re.fullmatch(rf'proc {pid} start: {label}, ([1-9]\d{{0,19}}) frames of ([1-9]\d{{0,19}})', line)
        if self.terminals or not start or not 0 < int(start[1]) <= int(start[2]) < 2**64:
            raise ValueError('invalid process start')
        if pid >= 3:
            if self.tools and not self.nested:
                self.nested = True
            elif self.allowed and not self.tools:
                self.allowed = self.nested = self.child = False
            else:
                raise ValueError('unexpected tool launch')
        self.pending = str(pid)
        self.next_pid += 1

    def end(self, line):
        pid, success = process_end(line, r'[1-9]\d{0,7}')
        live = self.tools or self.panel
        if not live or live[-1] != pid:
            raise ValueError('unpaired or premature process termination')
        live.pop()
        self.ending = pid
        if int(pid) < 3:
            self.terminal(line)
        elif self.tools:
            self.child = success
        elif self.nested:
            # Only Build launches a child. The disk checks identify the result.
            self.compiled = success and self.child

    def terminal(self, line):
        self.terminals.append(line)
        if self.terminals != self.closing()[:len(self.terminals)]:
            raise ValueError('invalid panel or Author termination')

    def closing(self):
        return ['proc 2 exit 0', REVOCATION_UNKNOWN if REVOCATION_UNKNOWN in self.terminals else AUTHOR_CLOSED,
                'proc 1 exit 0']

    def control(self, line):
        if '1' not in self.panel or len(self.terminals) >= 2:
            raise ValueError('late Panel control')
        if line in PANEL_NOTICES or re.fullmatch(r'proc 1: operator lock sent [0-9a-f]{32}', line):
            return
        control = re.fullmatch(r'proc ([12]): ad24 [0-9a-f]{32} ([a-z]+)', line)
        if (not control or '2' not in self.panel or (control[1] == '1') != (control[2] in ('open', 'cancel'))):
            raise ValueError('invalid lifecycle source or record')
        if control[1] == '2':
            if self.tools:
                raise ValueError('Author advanced with a running tool')
            # `@done` arrives in a reply without a tool.
            if control[2] == 'built' and not (self.compiled and self.allowed):
                raise ValueError('build without successful tools')
            self.allowed = control[2] == 'completed'

    def finish(self):
        if self.terminals != self.closing() or self.panel or self.tools or self.pending or self.ending:
            raise ValueError('invalid panel or Author termination')


def complete_records(batch):
    if not batch.isascii():
        raise ValueError('invalid lifecycle encoding')
    text = batch.decode('ascii').replace('\r\n', '\n')
    if (text and not text.endswith('\n')) or re.search(r'[\r\v\f\x1c-\x1e]', text):
        raise ValueError('invalid lifecycle framing')
    return text.split('\n')[:-1]


def attempt_lines(batch, *, final=False, work=False):
    """Require complete LF or CRLF records and an ordered, unique terminal sequence."""
    if work:
        transcript = WorkTranscript()
        lines = transcript.feed(batch)
        if final:
            transcript.finish()
        return lines
    lines = complete_records(batch)
    check_panel_processes(lines, final)
    return lines


def attempt_terminal(line):
    end = PROCESS_END.match(line)
    if end:
        return end[1] in ('1', '2')
    return bool(re.match(r'^proc\s+0*[12]:\s*operator\s+(?:author|revocation)', line))


class RelayAttempt:
    """One VM, one Author account page. No transition out of closed."""
    work = False
    serial_limit = SERIAL_LIMIT
    active = ('ready', 'source', 'completed')
    build_failed = False  # The compiler or linker refused the source.
    retained = None

    def __init__(self, identity=None, *, build=False):
        self.build = build
        self.requests = 0
        self.source_stop = Event()
        self.source_pair = ()
        self.built = False
        self.author_failure = None
        self.lifecycle_rejected = False
        self.serial_size = 0
        self.serial_digest = guest.digest(b'')
        self.relay_failure = None
        self.identity = identity
        self.phase = 'locked'
        self.ticket = None
        self.permit = Event()
        self.unresolved = False
        self.cancelled = False
        self.ready = False
        self.events = []
        self.lock_requested = False
        self.browser_cancelled = False
        self.soft_deadline = 0
        self.lock = Lock()
        self.stop = Event()
        self.sockets = set()
        self.owner = None
        self.cleanup_left = None
        self.deadline = 0
        self.helper_used = False

    def signal(self, vm, line):
        failure = self.apply_signal(vm, line)
        if failure is not None:
            self.author_failure = failure

    def apply_signal(self, vm, line):
        """Only exact process-tagged control records from the disposable boot."""
        if not re.match(r'^proc \d+: ad24 ', line):
            return
        validated = len(self.events)
        try:
            match = re.fullmatch(r'proc ([12]): ad24 ([0-9a-f]{32}) ([a-z]+)', line)
            if not match or match[2] != self.identity or self.stop.is_set():
                raise ValueError('stale attempt')
            event = match[3]
            if (match[1] == '1') != (event in ('open', 'cancel')):
                raise ValueError('wrong lifecycle source')
            if self.owner is not None and self.owner is not vm:
                raise ValueError('changed VM')
            self.events.append(line)
            if self.owner is vm and event in ('keys', 'ready'):
                self.expire(vm)
                if self.stop.is_set():
                    raise ValueError('expired attempt')
            if event == 'open' and self.phase == 'locked':
                self.arm(vm)
            elif event == 'cancel':
                self.cancel()
                return
            elif self.cancelled and (self.phase, event) in (('grant', 'keys'), ('keys', 'registered'),
                                                          ('registered', 'ready')):
                # A check in Author can precede cancellation while its notice
                # follows it. Consume the notice without granting any ticket.
                self.phase = event
                return
            elif self.build and event == 'source' and self.phase == 'ready':
                with self.lock:
                    self.phase = event
                    if not self.cancelled and self.valid() and time.monotonic() < self.soft_deadline:
                        self.ticket = PLAN_ROUTES[2]
                        self.permit.set()
                return
            elif self.build and event == 'completed' and self.phase == 'source' and self.requests == 1:
                self.phase = event
                return
            elif self.build and ((event == 'built' and self.phase == 'completed')
                                 or (event in ('stopped', *AUTHOR_FAILURES)
                                     and self.phase in ('ready', 'source', 'completed'))):
                if event in AUTHOR_FAILURES:
                    event = 'stopped'
                self.built = event == 'built' and not self.cancelled and time.monotonic() < self.soft_deadline
                self.soft_deadline = time.monotonic()
                self.expire(vm)
            elif event == 'cleanup' and self.phase in ('grant', 'keys', 'registered', 'ready', 'source',
                                                       'completed', 'built', 'stopped'):
                self.cleanup()
                self.permit.set()
            elif event in ('revoked', 'unconfirmed') and self.phase == 'cleanup':
                self.unresolved = event != 'revoked'
                self.close()
            elif event == 'failed' and self.phase in ('start', 'discovery', 'grant', 'keys'):
                self.close()
            elif (not self.cancelled and event == dict(open='start', start='discovery', discovery='grant',
                                                       grant='keys', keys='registered', registered='ready').get(self.phase)):
                with self.lock:
                    if self.ticket is not None or not self.valid():
                        raise ValueError('unconsumed or expired authorization')
                    if event == 'grant':
                        self.unresolved = True
                    if event == 'ready':
                        self.ready = True
                    if event not in ('registered', 'ready'):
                        self.ticket = PLAN_ROUTES[0 if event == 'start' else 1]
                        self.permit.set()
            else:
                raise ValueError('invalid lifecycle order')
            self.phase = event
            if event == 'stopped' and match[3] in AUTHOR_FAILURES:
                return match[3]
        except ValueError:
            del self.events[validated:]
            self.lifecycle_rejected = True
            self.close()
            raise

    def arm(self, vm):
        with self.lock:
            if self.owner is not None or self.stop.is_set() or vm.poll() is not None:
                raise ValueError('invalid relay activation')
            self.owner = vm
            self.soft_deadline = time.monotonic() + 600
            self.deadline = self.soft_deadline + 45 + 91

    def check_registration(self, kind):
        def seen(event):
            return f'proc 2: ad24 {self.identity} {event}' in self.events

        if seen('registered'):
            guest.require_equal(kind, 'registered', 'persisted registration')
        elif self.helper_used or seen('discovery'):
            guest.require_equal(kind, 'host', 'pre-consent host')
        elif kind is not None and not (seen('start') and kind == 'host'):
            raise ValueError('unexpected account record')

    def source_hello(self, peer, route, fixture):
        # A partial ClientHello already belongs to the cancellable source
        # stream. It consumes no admission and cannot outlive the lock.
        with self.lock:
            if self.source_stop.is_set():
                return None
            if self.source_pair:
                raise ValueError('duplicate source handshake')
            self.source_pair = (peer,)
        return approved_hello(peer, route, fixture=fixture)

    def admitted(self):
        return self.requests == 1

    def spent(self):
        return self.requests != 0

    def dropped(self, peer):
        return False

    def start_source(self, peer, upstream):
        # Admission consumes the budget. Cancellation before connect must
        # still prevent forwarding, including during upstream setup.
        with self.lock:
            if (self.source_stop.is_set() or self.phase != 'source' or not self.admitted()
                    or self.source_pair != (peer,) or not self.valid() or time.monotonic() >= self.soft_deadline):
                return False
            self.source_pair = peer, upstream
            return True

    def stop_source(self):
        # Caller holds the attempt lock. Keep the auth listener for revocation.
        self.source_stop.set()
        self.drop_source()

    def drop_source(self):
        for stream in self.source_pair:
            try:
                stream.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            stream.close()
        self.source_pair = ()

    def cancel(self):
        with self.lock:
            if self.cancelled:
                return
            self.cancelled = True
            self.stop_source()
            self.ticket = None
            if self.cleanup_left is None:
                self.permit.clear()
                self.deadline = min(self.deadline, time.monotonic() + 45 + 91)
        if not self.unresolved:
            self.close()

    def expire(self, vm):
        if self.owner is vm and not self.valid():
            self.close()
            return
        if (self.owner is vm and not self.cancelled and self.cleanup_left is None
                and time.monotonic() >= self.soft_deadline):
            self.cancel()
            # Ask Panel to lock even when a signed-in operator is idle.
            self.lock_requested = True
            vm.stdin.write(b'sendkey ctrl-l 40\n')
            vm.stdin.flush()

    def observe_serial(self, data):
        # Include ordinary output and partial records, not just tagged events.
        if (self.lifecycle_rejected or not self.serial_size <= len(data) <= self.serial_limit
                or guest.digest(data[:self.serial_size]) != self.serial_digest):
            self.lifecycle_rejected = True
            raise ValueError('invalid lifecycle log')
        if len(data) != self.serial_size:
            self.serial_size = len(data)
            self.serial_digest = guest.digest(data)

    def buffered_failure(self, serial):
        """Recover a late diagnostic only. Never replay signals into a closed relay."""
        self.capture_diagnostic(serial)
        return self.author_failure

    def capture_diagnostic(self, serial):
        """Bind provisional evidence to one bounded read, even on forced exit."""
        try:
            data = serial_snapshot(serial, limit=self.serial_limit)
        except FileNotFoundError:
            self.lifecycle_rejected |= self.serial_size != 0
            return None
        except (OSError, ValueError):
            self.lifecycle_rejected = True
            return None
        try:
            self.observe_serial(data)
            if (self.build and self.author_failure is None and self.stop.is_set() and self.ready
                    and self.phase in self.active):
                lines = attempt_lines(data[:data.rfind(b'\n') + 1], work=self.work)
                self.author_failure = self.validated_failure(lines)
        except ValueError:
            self.lifecycle_rejected = True
        return guest.digest(data)

    def validated_failure(self, lines, pending=None):
        """Check the whole snapshot, including records buffered after forwarding stopped."""
        tagged = [line for line in lines if re.match(r'^proc \d+: ad24 ', line)]
        if tagged[:len(self.events)] != self.events:
            raise ValueError('changed lifecycle transcript')
        author = f'proc 2: ad24 {self.identity} '
        cancel = f'proc 1: ad24 {self.identity} cancel'
        phase = self.phase
        cancelled = cancel in self.events
        for line in tagged[len(self.events):]:
            if line == cancel and not cancelled:
                cancelled = True
            elif line == author + 'source' and phase == 'ready':
                phase = 'source'
            elif line == author + 'completed' and phase == 'source' and self.requests == 1:
                phase = 'completed'
            elif (phase in ('ready', 'source', 'completed') and line.startswith(author)
                  and line[len(author):] in AUTHOR_FAILURES):
                pending = line[len(author):]
                phase = 'stopped'
            elif phase == 'stopped' and line == author + 'cleanup':
                phase = 'cleanup'
            elif phase == 'cleanup' and line in (author + 'revoked', author + 'unconfirmed'):
                phase = 'closed'
            else:
                raise ValueError('invalid buffered lifecycle order')
        if pending is not None:
            self.check_locks(lines)
        return pending

    def check_locks(self, lines):
        cancel = f'proc 1: ad24 {self.identity} cancel'
        ack = f'proc 1: operator lock sent {self.identity}'
        locks = [line for line in lines if line == cancel or line.startswith('proc 1: operator lock sent ')]
        if locks not in ([], [cancel], [cancel, ack]):
            raise ValueError('unexpected lock sequence')
        return locks == [cancel, ack]

    def check_eof(self, log):
        # Forwarding stops at the first terminal event. Reconcile everything
        # through VM exit, including records already buffered in that batch.
        lines = log.splitlines()
        tagged = [line for line in lines if re.match(r'^proc \d+: ad24 ', line)]
        if tagged[:len(self.events)] != self.events:
            raise ValueError('changed lifecycle transcript')
        tail = tagged[len(self.events):]
        cancel = f'proc 1: ad24 {self.identity} cancel'
        failed = f'proc 2: ad24 {self.identity} failed'
        acknowledged = self.check_locks(lines)
        success = self.ready and self.phase == 'revoked'
        if (self.lock_requested or success) and not acknowledged:
            raise ValueError('Author lock request not acknowledged; revocation unconfirmed')
        if success:
            after = tagged[tagged.index(cancel) + 1:]
            end = [f'proc 2: ad24 {self.identity} {event}' for event in ('cleanup', 'revoked')]
            # signal() accepts built only after an admitted, completed response.
            # A lone late built therefore requires completion before cancellation.
            pending = [line.split()[-1] for line in after[:-2]]
            pending = ['stopped' if event in AUTHOR_FAILURES else event for event in pending]
            if after[-2:] != end or (pending and not self.late_records(pending)):
                raise ValueError('expected cancellation before cleanup')
        # Panel can stop while Author is returning from rollback.
        tail = [line for line in tail if line != cancel]
        # Verification failure retires the grant before login returns Err.
        if tail and not (not self.ready and self.phase in ('revoked', 'unconfirmed') and tail == [failed]):
            raise ValueError('unexpected trailing lifecycle event')

    def late_records(self, pending):
        return self.build and not self.built and pending in (
            ['built'], ['stopped'], ['source', 'stopped'], ['completed', 'stopped'])

    def outcome(self):
        if self.unresolved:
            return 'revocation-unconfirmed'
        if self.ready and self.phase == 'revoked':
            if self.build and not self.built:
                return 'build-failed-revoked' if self.build_failed else 'cancelled-revoked'
            return 'ready-revoked'
        if self.cancelled or self.phase == 'locked' or (self.phase == 'failed' and self.browser_cancelled):
            return 'cancelled'
        return 'sign-in-failed'

    def cleanup(self):
        with self.lock:
            if not self.valid() or self.cleanup_left is not None:
                raise ValueError('invalid relay cleanup')
            # Author finishes any in-flight token rotation before revoking.
            self.cleanup_left = 2
            self.stop_source()
            self.ticket = None
            self.deadline = min(self.deadline, time.monotonic() + 2 * 45 + 1)

    def valid(self):
        return (not self.stop.is_set() and self.owner is not None and self.owner.poll() is None
                and time.monotonic() < self.deadline)

    def admit(self, peer, route):
        permitted = self.identity is None or self.permit.wait(1)
        with self.lock:
            if not self.valid() or not qemu_peer(peer, self.owner.pid):
                raise ValueError('unowned relay peer')
            if self.cleanup_left is None and (self.cancelled or time.monotonic() >= self.soft_deadline):
                return False
            if not permitted:
                raise ValueError('no Author authorization')
            if self.cleanup_left is not None:
                if route != PLAN_ROUTES[1] or not self.cleanup_left:
                    raise ValueError('outside revocation budget')
                self.cleanup_left -= 1
            elif self.identity is not None:
                if self.ticket != route:
                    raise ValueError('unexpected Author route')
                if route == PLAN_ROUTES[2]:
                    if not self.build or self.phase != 'source' or self.spent():
                        raise ValueError('source budget exhausted')
                    self.requests += 1
                self.ticket = None
                self.permit.clear()
            if route == PLAN_ROUTES[0]:
                if self.helper_used:
                    raise ValueError('duplicate helper attempt')
                self.helper_used = True
            return True

    @contextmanager
    def track(self, stream):
        with stream:
            with self.lock:
                if self.stop.is_set():
                    raise ValueError('closed relay')
                self.sockets.add(stream)
            try:
                yield stream
            finally:
                with self.lock:
                    self.sockets.discard(stream)

    def close(self):
        with self.lock:
            self.stop_source()
            self.stop.set()
            self.permit.set()
            for stream in self.sockets:
                try:
                    stream.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                stream.close()

    def watch(self):
        while not self.stop.wait(.1):
            with self.lock:
                expired = self.owner is not None and not self.valid()
            if expired:
                self.close()


class WorkAttempt(RelayAttempt):
    """Any number of exchanges after one sign-in. Each Author record buys one connection."""
    work = True
    serial_limit = WORK_SERIAL_LIMIT
    active = tuple(WORK_NEXT)

    def __init__(self, identity):
        super().__init__(identity, build=True)
        self.renewals = 0
        self.consumed = False
        self.stopped = False  # Author ended the session before any cancellation.

    def admitted(self):
        return self.consumed

    def spent(self):
        return False  # The ticket is the budget.

    def dropped(self, peer):
        """The relay closed this source connection because its exchange ended."""
        with self.lock:
            return self.source_pair[:1] != (peer,)

    def end_source(self, peer):
        with self.lock:
            if self.source_pair[:1] == (peer,):
                self.source_pair = ()

    def extend(self):
        with self.lock:
            if not self.cancelled and self.cleanup_left is None and not self.stop.is_set():
                self.soft_deadline = time.monotonic() + WORK_SILENCE
                self.deadline = self.soft_deadline + 45 + 91

    def expire(self, vm):
        # Leave room in the log for cancellation, cleanup and the closing records.
        if self.serial_size > self.serial_limit - (1 << 20):
            self.soft_deadline = min(self.soft_deadline, time.monotonic())
        super().expire(vm)

    def work_event(self, line):
        author = f'proc 2: ad24 {self.identity} '
        event = line[len(author):] if line.startswith(author) else None
        known = event in WORK_NEXT or event in WORK_STOPS or event == 'built'
        return event if known and self.phase in WORK_NEXT else None

    def apply_signal(self, vm, line):
        event = self.work_event(line)
        if event is None or self.stop.is_set() or self.owner is not vm:
            result = super().apply_signal(vm, line)
            if self.phase == 'ready':
                self.extend()
            return result
        try:
            if event not in WORK_STOPS and event not in WORK_NEXT[self.phase]:
                raise ValueError('invalid lifecycle order')
            # Author can only finish what this relay admitted.
            if event in ('completed', 'renewed') and not self.consumed:
                raise ValueError('reply without an admitted connection')
        except ValueError:
            self.lifecycle_rejected = True
            self.close()
            raise
        self.events.append(line)
        with self.lock:
            self.ticket = None
            if self.cleanup_left is None:
                self.permit.clear()
            # The next ClientHello can arrive before its record is read. `completed` ends only
            # the admitted connection. Author pauses after a fault, so nothing new waits then.
            if event not in WORK_NEXT or event == 'fault' or event == 'completed' and len(self.source_pair) == 2:
                self.drop_source()
            if event in ('source', 'renew'):
                self.consumed = False
                if not self.cancelled and self.valid() and time.monotonic() < self.soft_deadline:
                    self.ticket = PLAN_ROUTES[2 if event == 'source' else 1]
                    self.permit.set()
        if event == 'renewed':
            self.renewals += 1
        elif event == 'completed':
            self.relay_failure = None
        if event in WORK_NEXT:
            self.phase = event
            self.extend()
            return None
        self.built = event == 'built' and not self.cancelled and time.monotonic() < self.soft_deadline
        self.stopped = event in WORK_STOPS and event != 'cancelled' and not self.cancelled
        self.soft_deadline = time.monotonic()
        self.expire(vm)
        self.phase = 'built' if event == 'built' else 'stopped'
        return event if event in WORK_STOPS and event != 'stopped' else None

    def admit(self, peer, route):
        result = super().admit(peer, route)
        if result and self.cleanup_left is None:
            self.consumed = True
        return result

    def validated_failure(self, lines, pending=None):
        tagged = [line for line in lines if re.match(r'^proc \d+: ad24 ', line)]
        if tagged[:len(self.events)] != self.events:
            raise ValueError('changed lifecycle transcript')
        author = f'proc 2: ad24 {self.identity} '
        cancel = f'proc 1: ad24 {self.identity} cancel'
        phase = self.phase
        cancelled = cancel in self.events
        for line in tagged[len(self.events):]:
            event = line[len(author):] if line.startswith(author) else None
            if line == cancel and not cancelled:
                cancelled = True
            elif phase in WORK_NEXT and event in WORK_STOPS:
                pending = event if event != 'stopped' else pending
                phase = 'stopped'
            elif phase in WORK_NEXT and event in WORK_NEXT[phase]:
                phase = event
            elif phase in ('stopped', 'built') and event == 'cleanup':
                phase = event
            elif phase == 'cleanup' and event in ('revoked', 'unconfirmed'):
                phase = 'closed'
            else:
                raise ValueError('invalid buffered lifecycle order')
        if pending is not None:
            self.check_locks(lines)
        return pending

    def outcome(self):
        result = super().outcome()
        # The lock always follows a stop. Do not call that a cancellation.
        stopped = self.author_failure not in (None, 'cancelled') or self.stopped
        return 'stopped-revoked' if result == 'cancelled-revoked' and stopped else result

    def late_records(self, pending):
        # apply_signal already checked the order of every record after the cancellation.
        return not self.built


@contextmanager
def plan_forwarding(targets, identity=None, *, folder=None, fixture=None, work=False):
    """Private listeners for this VM only. No upstream socket until the host arms the route."""
    import test_ad13_net as net
    if fixture is not None and (targets is None or OPERATOR or fixture.live or not identity):
        raise ValueError('fixture requires isolated loopback routes')
    if targets is None:
        if not OPERATOR or not identity or folder is None:
            raise ValueError('operator disabled')
        targets = operator_routes(folder, 'activation')
        targets[PLAN_ROUTES[0]] = None
    elif set(targets) != set(PLAN_ROUTES) or any(
            target is not None and target[0] != '127.0.0.1' for target in targets.values()):
        raise ValueError('only isolated rehearsal targets allowed')
    targets = targets.copy()
    if work and not identity:
        raise ValueError('work session requires an attempt')
    attempt = (WorkAttempt(identity) if work else
               RelayAttempt(identity, build=fixture is not None or (BUILD and identity is not None)))
    attempt.fixture = fixture
    attempt.helper = None
    stop = attempt.stop
    errors, workers, rules, devices = [], [], [], []

    def serve(listener, route):
        source = route == PLAN_ROUTES[2] and attempt.build
        try:
            for _ in count() if attempt.work else range(32):
                while not stop.is_set() and not select.select([listener], [], [], .2)[0]:
                    pass
                if stop.is_set():
                    return
                with attempt.track(listener.accept()[0]) as peer:
                    # QEMU connects the chardev before the guest opens TCP.
                    while not stop.is_set() and not select.select([peer], [], [], .2)[0]:
                        pass
                    if stop.is_set():
                        return
                    try:
                        first = peer.recv(1, socket.MSG_PEEK)
                    except ConnectionResetError:
                        continue
                    if not first:
                        continue
                    if not attempt.valid():
                        raise ValueError('traffic outside attempt')
                    if source:
                        try:
                            hello = attempt.source_hello(peer, route, fixture is not None)
                        except (OSError, ValueError):
                            if attempt.dropped(peer):
                                continue
                            raise
                        if hello is None:
                            return
                    else:
                        hello = approved_hello(peer, route, fixture=fixture is not None) if route[0] != 4 else b''
                    try:
                        if not attempt.admit(peer, route):
                            continue
                    except (OSError, ValueError):
                        if source and attempt.dropped(peer):
                            continue  # Author gave up first. Nothing was forwarded.
                        raise
                    target = targets[route]
                    owned = route == PLAN_ROUTES[0] and attempt.helper is not None
                    if not owned and target is None:
                        raise ValueError('unexpected traffic during panel rehearsal')
                    stream = attempt.helper.relay if owned else socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                    with attempt.track(stream) as upstream:
                        try:
                            upstream.settimeout(4)
                            if source and not attempt.start_source(peer, upstream):
                                continue
                            if not owned:
                                try:
                                    upstream.connect(target)
                                except OSError:
                                    if source:
                                        with attempt.lock:
                                            if not attempt.source_stop.is_set():
                                                attempt.relay_failure = 'upstream-connect'
                                    raise
                            if hello:
                                upstream.sendall(hello)
                            relay_bytes(peer, upstream, attempt.source_stop if source else stop)
                        except ValueError:
                            # select() can observe a socket closed during cancellation.
                            if not source or not (attempt.source_stop.is_set() or attempt.dropped(peer)):
                                raise
                        except OSError:
                            # A failed exchange must not disable the next revocation.
                            continue
                        finally:
                            if source and attempt.work:
                                attempt.end_source(peer)
        except (OSError, ValueError) as exc:
            if not stop.is_set() and not (source and attempt.source_stop.is_set()):
                errors.append(type(exc).__name__)
                attempt.close()

    with ExitStack() as sockets:
        try:
            for route in PLAN_ROUTES:
                listener = sockets.enter_context(attempt.track(socket.socket(socket.AF_INET, socket.SOCK_STREAM)))
                listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
                listener.bind(('127.0.0.1', 0))
                listener.listen(1)
                last, _, port = route
                # QEMU names inline socket chardevs by port, which collides for the two HTTPS peers.
                devices.extend(['-chardev', f'socket,id=route{last},host=127.0.0.1,'
                                f'port={listener.getsockname()[1]},reconnect-ms=1000'])
                rules.append(dict(str=f'tcp:10.0.2.{last}:{port}-chardev:route{last}'))
                worker = Thread(target=serve, args=(listener, route), daemon=True)
                worker.start()
                workers.append(worker)
            backend = dict(type='user', id='ad13net', ipv6=False, restrict=True, guestfwd=rules)
            watcher = Thread(target=attempt.watch, daemon=True)
            watcher.start()
            workers.append(watcher)
            yield [*devices, '-machine', 'pc-i440fx-11.1', '-netdev', json.dumps(backend, separators=(',', ':')),
                   '-device', net.DEVICE.format(legacy='on')], attempt
        finally:
            attempt.close()
            for worker in workers:
                worker.join(6)
            if errors or any(worker.is_alive() for worker in workers):
                raise ValueError(f'plan relay failed or did not stop: {errors}')


def synthetic_hello(name):
    outgoing = ssl.MemoryBIO()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    client = context.wrap_bio(ssl.MemoryBIO(), outgoing, server_hostname=name)
    try:
        client.do_handshake()
    except ssl.SSLWantReadError:
        return outgoing.read()
    raise AssertionError('missing synthetic ClientHello')


def hello_controls():
    import chatgpt_signin as signin
    browser = Mock(path='/')
    browser.server = Mock(started=False, panel=True, smoke=False, tag='0123abcd', csrf='fixture')
    browser.server.ad24, browser.server.plan_build, browser.server.work = True, True, True
    signin.Browser.do_GET(browser)
    body = browser.respond.call_args.args[1]
    guest.require_equal([text in body for text in (b'0123abcd', b'no limit on requests or time', b'tool results to OpenAI',
                                                   b'plan allowance', b'never installs or runs', b'OpenAI once')],
                        [True] * 5 + [False], 'work session consent text')
    browser.server.work = False
    for ad24, build in ((True, False), (False, False), (True, True)):
        browser.server.plan_build = build
        browser.server.ad24 = ad24
        signin.Browser.do_GET(browser)
        body = browser.respond.call_args.args[1]
        guest.require_equal((b'0123abcd' in body, b'No prompts or tool results' in body,
                             b'plan allowance' in body, b'fixed QEMU driver' in body),
                            (True, ad24 and not build, not ad24 or build, build), 'panel consent text')

    def check(data, route):
        reader, writer = socket.socketpair()
        with reader, writer:
            writer.sendall(data)
            writer.shutdown(socket.SHUT_WR)
            return approved_hello(reader, route)

    for route in PLAN_ROUTES[1:]:
        hello = synthetic_hello(route[1])
        guest.require_equal(check(hello, route), hello, 'unchanged ClientHello')
        other = PLAN_ROUTES[2] if route == PLAN_ROUTES[1] else PLAN_ROUTES[1]
        for name in (None, 'unrelated.invalid', route[1] + '.invalid', other[1]):
            guest.refused(check, synthetic_hello(name), route)
        for bad in (b'GET /', hello[:-1], b'\x16\x03\x01\xff\xff', hello[:5] + b'\x02' + hello[6:]):
            guest.refused(check, bad, route)


def stalled_lookup(sender):
    time.sleep(30)


def resolver_controls():
    """Simulate slow Windows resolution without DNS, listeners or a VM."""
    with patch.object(multiprocessing, 'get_context') as context:
        ctx = context.return_value
        reader, writer = MagicMock(), MagicMock()
        ctx.Pipe.return_value = (reader, writer)
        child = ctx.Process.return_value
        child.is_alive.side_effect = lambda: child.exitcode is None

        lookup_seconds = 12

        def finish(seconds=None):
            child.exitcode = 0 if seconds is None or seconds >= lookup_seconds else None

        child.join.side_effect = finish
        reader.recv.return_value = dict.fromkeys(PLAN_ROUTES)
        guest.require_equal(bounded_routes(), reader.recv.return_value, 'slow DNS within budget')
        child.join.assert_called_once_with(30)
        guest.refused(bounded_routes, resolve_routes, 5)
        child.kill.assert_called_once()
        child.join.assert_called_with()
        with (tempfile.TemporaryDirectory() as tmp, patch.object(sys.modules[__name__], 'OPERATOR', True),
              patch.object(subprocess, 'Popen') as launch, patch.object(sys, 'stderr') as stderr,
              patch.object(socket, 'getaddrinfo', side_effect=socket.gaierror(11001, 'private detail'))):
            resolve_routes(writer)
            reader.recv.return_value = writer.send.call_args.args[0]
            guest.refused(route_controls, Path(tmp), [])
            launch.assert_not_called()
            expected = 'Operator DNS preflight: auth.openai.com: lookup error 11001'
            stderr.write.assert_any_call(expected)
            guest.require_equal((Path(tmp) / 'operator-dns-error.txt').read_text(), expected + '\n', 'DNS error')
            lookup_seconds = 31
            with patch.object(socket, 'socket') as listener:
                guest.refused(plan_forwarding(None, 'fixture', folder=Path(tmp)).__enter__)
                listener.assert_not_called()
            stderr.write.assert_any_call('Operator DNS activation: resolver timed out after 30s')


def foreign_helper_client(port):
    with socket.socket() as client:
        client.settimeout(3)
        if client.connect_ex(('127.0.0.1', port)) == 0:
            raise AssertionError('private helper accepted a foreign connection')


def lifecycle_controls(owner, identity):
    from io import BytesIO

    def snapshots(*batches):
        stream = Mock()
        stream.open.side_effect = [BytesIO(data) for data in batches]
        return stream

    starts = ['proc 1 start: image 0, 340 frames of 4096', START_EVENT + '1',
              'proc 2 start: an installed app, 325 frames of 4096', START_EVENT + '2']

    def launch(pid):
        return [f'proc {pid} start: an installed app, 307 frames of 4096', START_EVENT + str(pid)]

    def end(pid, reason='exit 0'):
        return [f'proc {pid} {reason}', END_EVENT + str(pid)]

    patch_ok = launch(3) + end(3)
    built = patch_ok + launch(4) + launch(5) + end(5) + end(4)
    endings = ['exit 4294967295', 'cancelled', 'device fault reason 255 page 0xffffffffffffffff',
               'fault 18446744073709551615 err 0xffffffffffffffff rip 0xffffffffffffffff cr2 0xffffffffffffffff']

    def panel_log(records):
        if author + 'built' in records:
            index = records.index(author + 'completed') + 1
            records = records[:index] + built + records[index:]
        return '\r\n'.join([*starts, 'win 1 open: proc 1 560x360', 'win focus 1', *records,
                            *end(2), AUTHOR_CLOSED, 'proc 1 exit 0', 'win 1 closed', END_EVENT + '1',
                            'modern: every process has ended', HALT, '']).encode()

    def finish(folder, trial, serial, code=1):
        _, digest = final_panel_snapshot(serial, trial, code, False)
        if trial.build:
            write_attempt(folder, BASE, trial, digest, False, final=True)
        return digest

    def terminal_controls(trial, records):
        data = panel_log(records)
        fresh = copy(trial)
        prefix = data.split(b'proc 1 exit 0')[0]
        before_exit = copy(trial)
        before_exit.observe_serial(data.split(b'proc 2 exit 0')[0])
        trial.observe_serial(prefix)
        duplicate = prefix + AUTHOR_CLOSED.encode() + b'\r\n' + data[len(prefix):]
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / 'attempt.json'
            if trial.build:
                record_attempt(folder, BASE, trial, snapshots(prefix), False)
            for marker in (b'proc 1 exit 0', b'win 1 closed'):
                late_ack = data.replace((ack + '\r\n').encode(), b'').replace(
                    marker, (ack + '\r\n').encode() + marker)
                guest.refused(finish, folder, copy(fresh), snapshots(late_ack))
            for pid in ('1', '2', '3', '4', '5'):
                event = (END_EVENT + pid).encode()
                if event in data:
                    for bad in (b'', event + b'\r\n' + event, (END_EVENT + '6').encode()):
                        guest.refused(finish, folder, copy(fresh), snapshots(data.replace(event, bad)))
            for reserved in ('proc 2: ad24', 'proc 3: operator author closed', 'proc 1: operator lock',
                             END_EVENT + '3', END_EVENT.rstrip(), 'proc 2: ad24 malformed'):
                guest.refused(finish, folder, copy(fresh), snapshots(panel_log(records + [reserved])))
            tool = launch(3)
            guest.refused(finish, folder, copy(fresh), snapshots(panel_log(records + patch_ok)))
            for extra in (['proc 3 exit 0'] * 2, tool, [*tool, 'proc 3 exit 0', 'proc 3 cancelled'],
                          [*tool, *tool, 'proc 3 exit 0'], ['proc 3 cancelled', *tool],
                          *[[f'proc 2 {end}'] for end in endings], ['proc 1 cancelled']):
                guest.refused(finish, folder, copy(fresh), snapshots(panel_log(records + extra)))
            if (author + 'stopped' in records and author + 'completed' in records
                    and records.index(author + 'completed') < records.index(cancel)):
                index = records.index(author + 'completed') + 1

                def with_tools(children):
                    return panel_log(records[:index] + children + records[index:])

                for children in (patch_ok, [*tool, 'proc 3 cancelled', 'win 2 closed', END_EVENT + '3'],
                                 patch_ok + launch(4) + end(4, 'cancelled'),
                                 patch_ok + launch(4) + launch(5) + end(5, 'cancelled') + end(4, 'exit 1'),
                                 *(tool + end(3, reason) for reason in endings)):
                    failed = with_tools(children)
                    equal(finish(folder, copy(fresh), snapshots(failed)), guest.digest(failed), 'failed tool paired')
                    saved = json.loads(path.read_bytes())
                    equal((saved['outcome'], saved['revocation']), ('cancelled-revoked', 'confirmed'),
                          'valid child prefix retains revocation')
                for children in (patch_ok + launch(4) + launch(5) + end(4) + end(5),
                                 tool + launch(4) + end(4) + end(3),
                                 tool + end(3, 'exit 1') + launch(4) + end(4),
                                 built + launch(6) + end(6),
                                 *(tool + end(3, reason) for reason in (
                                     'fault 18446744073709551616 err 0x0 rip 0x0 cr2 0x0',
                                     'fault 1 err 0x10000000000000000 rip 0x0 cr2 0x0',
                                     'device fault reason 1 page 0x10000000000000000',
                                     'device fault reason 256 page 0x0', 'exit 4294967296'))):
                    guest.refused(finish, folder, copy(fresh), snapshots(with_tools(children)))
                record_attempt(folder, BASE, trial, snapshots(prefix), False)
            for replacement in (b'proc 2 exit 0\r\nproc 2 exit 0', b'proc 2 exit invalid',
                                b'proc 2 exit 0\v', b'proc 2 exit 1'):
                invalid = data.replace(b'proc 2 exit 0', replacement)
                guest.refused(finish, folder, copy(before_exit), snapshots(invalid))
                if trial.build:
                    equal(json.loads(path.read_bytes())['revocation'], 'unconfirmed', 'invalid Author exit')
            for bad, code in ((duplicate, 1), (data, 0), (data[:-2], 1),
                              (data.replace(HALT.encode(), b'incomplete'), 1),
                              (data.replace(b'proc 1 exit 0', b'proc 1 exit 0\r\nproc 1 exit 0'), 1)):
                guest.refused(finish, folder, copy(trial), snapshots(bad), code)
                if trial.build:
                    equal(json.loads(path.read_bytes())['revocation'], 'unconfirmed', 'invalid boot stays provisional')
            final = snapshots(data)
            equal(finish(folder, trial, final), guest.digest(data), 'validated snapshot digest')
            equal(final.open.call_count, 1, 'one terminal read')
            if trial.build:
                saved = json.loads(path.read_bytes())
                equal((saved['outcome'], saved['revocation'], saved['serial']),
                      (trial.outcome(), 'confirmed', guest.digest(data)), 'confirmed final receipt')

    panel = f'proc 1: ad24 {identity} '
    author = f'proc 2: ad24 {identity} '
    equal = guest.require_equal

    def processes(*records):
        check_panel_processes([*starts, *records], False)

    # A failed tool cannot be reported as built, and Author cannot leave the
    # build while Build (4) or WASI (5) still runs.
    for failed in (end(3, 'exit 1'), launch(4) + end(4, 'exit 1'),
                   launch(4) + launch(5) + end(5, 'cancelled') + end(4)):
        tools = launch(3) + (failed if failed[0].startswith('proc 3 ') else end(3) + failed)
        guest.refused(processes, author + 'completed', *tools, author + 'built',
                      reason='build without successful tools')
    for running in (launch(4), launch(4) + launch(5)):
        for event in ('cleanup', 'revoked', 'built'):
            guest.refused(processes, author + 'completed', *patch_ok, *running, author + event,
                          reason='Author advanced with a running tool')
    for number in ('err 0x00', 'rip 0x0f', 'cr2 0x00ff'):
        bad = 'fault 14 err 0x0 rip 0x0 cr2 0x0'.replace(number.split()[0] + ' 0x0', number)
        guest.refused(processes, author + 'completed', *launch(3), f'proc 3 {bad}',
                      reason='invalid process termination')
    for bad in ('device fault reason 01 page 0x0', 'device fault reason 1 page 0x01', 'exit 01',
                'fault 01 err 0x0 rip 0x0 cr2 0x0'):
        guest.refused(processes, author + 'completed', *launch(3), f'proc 3 {bad}',
                      reason='invalid process termination')
    for frames in ('0307 frames of 4096', '307 frames of 04096', '0 frames of 4096'):
        guest.refused(processes, author + 'completed', f'proc 3 start: an installed app, {frames}',
                      START_EVENT + '3', reason='invalid process start')
    # Panel cancellation may precede Author's completed notice; the tools still run.
    processes(panel + 'cancel', author + 'completed', *built, author + 'built')

    armed = '\r\n'.join([*starts, 'proc 1: operator armed', '']).encode()
    opened = (panel + 'open\n').encode()
    drawn = b'proc 1: operator account drawn\r\n'
    for prior in (b'', armed + opened, armed + drawn, armed * 2, armed + b'proc 2 exit 0\n'):
        monitor = Mock()
        guest.refused(open_account, snapshots(prior), monitor)
        monitor.assert_not_called()

    import chatgpt_signin as signin
    clean = armed + opened + drawn
    cancelled = clean + (panel + 'cancel\n').encode()
    for batches in ([clean], [clean[:-1], clean], [clean, cancelled],
                    [armed + drawn + opened], [armed + opened * 2 + drawn],
                    [clean.replace(identity.encode(), b'0' * 32)], [clean + drawn],
                    [cancelled], [cancelled[:-1], cancelled], [clean + b'proc 2 exit 0\n'],
                    [clean + b'proc 1: operator author closed\n'], [clean + b'proc 1 fault\n'],
                    [clean[:-1], clean[:-2] + b'x\n'], [clean[:-1]]):
        serial, monitor = snapshots(armed, *batches, b''), Mock()
        trial = RelayAttempt(identity)
        trial.helper = None
        prefix = open_account(serial, monitor)
        monitor.assert_called_once_with(b'sendkey ctrl-k 40')
        with (patch.object(signin, 'serve') as serve, patch.object(time, 'sleep'),
              patch('builtins.print'), patch.object(time, 'monotonic', return_value=0) as clock):
            if batches[-1] == clean or batches == [clean, cancelled]:
                live = batches == [clean, cancelled]
                if live:
                    serve.return_value.__enter__.return_value.pin = '0000'
                follow_attempt(owner, serial, trial, live, prefix)
                equal(trial.owner is owner, True, 'complete account screen')
                equal(serve.call_count, int(live), 'one helper before later cancellation')
            else:
                if batches == [clean[:-1]]:
                    clock.side_effect = [0, 0, 10]
                    serial = snapshots(clean[:-1], clean)
                guest.refused(follow_attempt, owner, serial, trial, True, prefix)
                equal(trial.owner, None, 'invalid startup cannot arm')
                serve.assert_not_called()

    # Panel redraws after each key and drops any that arrive before the redraw ends (#816).
    pin = '0123456789abcdef' * 2
    typing = ['p', *pin, 'ret']
    for work in (False, True):
        for lost, stray, stop in ((None, None, None), (1, None, None), (20, None, None), (34, None, None),
                                  (None, 20, None), (None, None, 20)):
            trial = WorkAttempt(identity) if work else RelayAttempt(identity, build=True)
            trial.fixture = Mock(pin=pin)
            taken, dropped, now, redraw = [], [], [0], [None]
            with tempfile.TemporaryDirectory() as tmp:
                serial = Path(tmp) / 'serial.log'
                serial.write_bytes(clean)

                def write(command):
                    key = command.decode().split()[1]
                    if redraw[0] is not None or len(taken) + 1 == lost:
                        dropped.append(key)
                    else:
                        taken.append(key)
                        redraw[0] = now[0] + .3

                def sleep(seconds):
                    now[0] += seconds
                    with serial.open('ab') as log:
                        if redraw[0] is not None and now[0] >= redraw[0]:
                            redraw[0] = None
                            log.write(drawn * (2 if len(taken) == stray else 1))
                            if len(taken) == stop:
                                log.write((panel + 'cancel\n').encode())
                        elif redraw[0] is None and len(taken) == len(typing):
                            # The harness has seen the last redraw by now.
                            log.write((panel + 'cancel\n').encode())

                vm = Mock()
                vm.poll.return_value = None
                vm.stdin.write.side_effect = write
                with (patch.object(time, 'sleep', sleep), patch.object(time, 'monotonic', lambda: now[0]),
                      patch('builtins.print')):
                    if lost is None and stray is None:
                        follow_attempt(vm, serial, trial, False, armed)
                    else:
                        guest.refused(follow_attempt, vm, serial, trial, False, armed,
                                      reason=f'account screen lost key {lost} of 34' if lost else
                                      f'unexpected key on the account screen after key {stray} of 34')
            count = lost - 1 if lost else stray or stop or len(typing)
            equal((taken, dropped), (typing[:count], [typing[lost - 1]] if lost else []), 'one key for each redraw')
            equal(trial.lock_requested, False, 'no lock request after a lost key')

    def through(last, *, build=False):
        trial = RelayAttempt(identity, build=build)
        trial.signal(owner, panel + 'open')
        for event in ('start', 'discovery', 'grant', 'keys', 'registered', 'ready'):
            trial.signal(owner, author + event)
            if event not in ('registered', 'ready'):
                equal(trial.admit(None, PLAN_ROUTES[int(event != 'start')]), True, 'phase admission')
            if event == last:
                return trial

    with patch.object(sys.modules[__name__], 'qemu_peer', return_value=True):
        cancel = panel + 'cancel'
        ack = f'proc 1: operator lock sent {identity}'
        guest.refused(through('ready').signal, owner, author + 'source')
        host = b'eve-chatgpt 1\nurn:uuid:00000000-0000-4000-8000-000000000000\n'
        bound = host + b'0' * 32 + b'\n0 synthetic ' + b'0' * 64 + b'\n'
        early = through('start')
        early.signal(owner, cancel)
        early.check_registration(guest._registration_kind(host + b'-\n'))
        guest.refused(early.check_registration, 'registered')
        ready = through('ready')
        ready.check_registration(guest._registration_kind(bound))
        for build in (True, False):
            for cancel_first in (True, False):
                saved = through('keys', build=build)
                guest.refused(saved.check_registration, 'registered')
                if cancel_first:
                    saved.signal(owner, cancel)
                saved.signal(owner, author + 'registered')
                if not cancel_first:
                    saved.signal(owner, cancel)
                saved.check_registration('registered')
                guest.refused(saved.check_registration, 'host')
                saved.signal(owner, author + 'cleanup')
                equal(saved.admit(None, PLAN_ROUTES[1]), True, 'post-save cleanup')
                saved.signal(owner, author + 'revoked')
                saved.check_eof('\n'.join([*saved.events, author + 'failed']))
                equal((saved.ready, saved.requests, saved.outcome()), (False, 0, 'cancelled'), 'no ready after save')
            guest.refused(through('keys', build=build).signal, owner, author + 'ready')
        for kind in (None, 'host'):
            guest.refused(ready.check_registration, kind)
        for bad in (bound[:-1], bound + b'extra\n', bound.replace(b'synthetic', b'dynamic_agent_client'),
                    bound.replace(b'0 synthetic', b'4 synthetic'), host + b'-\nextra\n'):
            guest.refused(guest._registration_kind, bad)
        for label in (*AUTHOR_FAILURES, 'stopped'):
            trial = through('ready', build=True)
            equal((trial.author_failure, trial.relay_failure), (None, None), 'fresh attempt')
            trial.signal(owner, author + 'source')
            equal(trial.admit(None, PLAN_ROUTES[2]), True, 'one source ticket')
            if label == 'cancelled':
                trial.signal(owner, cancel)
            trial.signal(owner, author + label)
            if label != 'cancelled':
                trial.signal(owner, cancel)
            trial.signal(owner, author + 'cleanup')
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'failure permits cleanup')
            trial.signal(owner, author + 'revoked')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            with tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                serial = folder / 'serial.log'
                serial.write_bytes(panel_log(records))
                finish(folder, trial, serial)
                saved = json.loads((folder / 'attempt.json').read_bytes())
                equal((saved['author_failure'], saved['relay_failure'], saved['revocation']),
                      (None if label == 'stopped' else label, None, 'confirmed'), 'first Author stop')
        duplicate = through('ready', build=True)
        duplicate.signal(owner, author + 'transport')
        guest.refused(duplicate.signal, owner, author + 'cancelled')
        equal(duplicate.author_failure, 'transport', 'second failure cannot overwrite first')
        guest.refused(through('ready', build=True).signal, owner, author + 'arbitrary')
        buffered = through('ready', build=True)
        buffered.signal(owner, author + 'source')
        equal(buffered.admit(None, PLAN_ROUTES[2]), True, 'watcher source')
        buffered.close()
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            serial = folder / 'serial.log'
            prefix = '\n'.join([*starts, *buffered.events]) + '\n'
            failure = author + 'deadline\n'
            consumed = prefix.encode() + b'ordinary output\n'
            restored = consumed + failure.encode()
            duplicate_source = (author + 'source\n').encode()
            for invalid in (b'proc 2 cancelled\n', b'proc 2 device fault reason 1 page 0x1000\n',
                            b'proc 1 cancelled\n', b'proc 1 device fault reason 1 page 0x1000\n',
                            b'proc 3 exit 0\n' * 2, (cancel + '\nproc 2 exit 0\n' + AUTHOR_CLOSED
                                                      + '\nproc 1 exit 0\n' + ack + '\n').encode(),
                            b'proc 2 exit 0\n' * 2, b'proc 2 exit invalid\n', b'proc 2 exit\n',
                            b'proc 2 exit 0\vproc 1 exit 0\n', b'proc 2 exit 0\rjunk\n'):
                batch = restored + invalid
                watched = through('ready', build=True)
                watched.signal(owner, author + 'source')
                with patch('builtins.print'), patch.object(time, 'sleep'):
                    guest.refused(follow_attempt, owner, snapshots(batch), watched, False, prefix.encode())
                equal((watched.author_failure, copy(buffered).buffered_failure(snapshots(batch))),
                      (None, None), 'invalid terminal invalidates new diagnosis')
                prior = through('ready', build=True)
                prior.signal(owner, author + 'source')
                with patch('builtins.print'), patch.object(time, 'sleep'):
                    guest.refused(follow_attempt, owner, snapshots(restored, batch), prior, False, prefix.encode())
                equal(prior.author_failure, 'deadline', 'previously validated diagnosis survives invalid terminal')
            for separate in (False, True):
                watched = through('ready', build=True)
                watched.signal(owner, author + 'source')
                batches = ([restored] if separate else []) + [restored + duplicate_source]
                with patch('builtins.print'), patch.object(time, 'sleep'):
                    guest.refused(follow_attempt, owner, snapshots(*batches), watched, False, prefix.encode())
                serial.write_bytes(batches[-1])
                record_attempt(folder, BASE, watched, serial, True)
                saved = json.loads((folder / 'attempt.json').read_bytes())
                equal((saved['author_failure'], saved['revocation'], watched.stop.is_set()),
                      ('deadline' if separate else None, 'unconfirmed', True), 'only prior batches survive rejection')
            for invalid in (duplicate_source, (author + 'cancelled\n').encode(), (panel + 'deadline\n').encode()):
                late = copy(buffered)
                stream = snapshots(restored + invalid)
                record_attempt(folder, BASE, late, stream, True)
                saved = json.loads((folder / 'attempt.json').read_bytes())
                equal((stream.open.call_count, saved['author_failure'], saved['serial'], saved['revocation']),
                      (1, None, guest.digest(restored + invalid), 'unconfirmed'), 'invalid late batch')
            for invalid in (consumed[:-1], consumed + b'x' * (2 << 20),
                            consumed.replace(b'ordinary', b'modified')):
                for prior in (b'', (author + 'transport\n').encode()):
                    watched = through('ready', build=True)
                    watched.signal(owner, author + 'source')
                    stream = snapshots(consumed + prior, invalid + prior)
                    with patch('builtins.print'), patch.object(time, 'sleep'):
                        guest.refused(follow_attempt, owner, stream, watched, False, prefix.encode())
                    serial.write_bytes(consumed + prior + failure.encode())
                    record_attempt(folder, BASE, watched, serial, True)
                    saved = json.loads((folder / 'attempt.json').read_bytes())
                    equal((saved['author_failure'], saved['revocation'], watched.stop.is_set()),
                          ('transport' if prior else None, 'unconfirmed', True), 'rejected snapshot stays rejected')
            watched = copy(buffered)
            watched.observe_serial(consumed)
            equal(watched.buffered_failure(snapshots(restored.replace(b'ordinary', b'modified'))),
                  None, 'recovery checks untagged prefix too')
            equal(watched.buffered_failure(snapshots(restored)), None, 'recovery rejection is permanent')
            for terminal in ('proc 2 exit 0', 'proc 1 exit 1', 'proc 1: operator author closed',
                             'proc 1: operator revocation unconfirmed'):
                serial.write_bytes((prefix + terminal + '\n' + failure).encode())
                equal(copy(buffered).buffered_failure(serial), None, 'no evidence after terminal record')
            rejected = through('ready', build=True)
            rejected.signal(owner, author + 'source')
            guest.refused(rejected.signal, owner, author + 'source')
            equal(rejected.events, buffered.events, 'rejected source outside validated prefix')
            for tail in (failure, author + 'source\n' + failure):
                serial.write_bytes((prefix + tail).encode())
                equal(rejected.buffered_failure(serial), None, 'no recovery after rejected lifecycle')
            for bad in (failure.rstrip(), panel + 'deadline\n', author.replace(identity, 'z' * 32) + 'deadline\n',
                        author + 'source\n' + failure, author + 'stopped\n' + failure,
                        author + 'cleanup\n' + failure, 'x' * (2 << 20) + '\n' + failure):
                serial.write_bytes((prefix + bad).encode())
                equal(copy(buffered).buffered_failure(serial), None, 'untrusted late diagnostic')
            malformed = b'proc \xff: ad24 ' + identity.encode() + b' source\n'
            watched = through('ready', build=True)
            watched.signal(owner, author + 'source')
            serial.write_bytes(prefix.encode() + malformed + failure.encode())
            with patch('builtins.print'):
                guest.refused(follow_attempt, owner, serial, watched, False, prefix.encode())
            serial.write_bytes((prefix + failure).encode())
            equal((watched.stop.is_set(), watched.buffered_failure(serial)), (True, None),
                  'rewritten log cannot revive a rejected batch')
            for batch in (malformed + failure.encode(), failure.encode() + malformed):
                serial.write_bytes(prefix.encode() + batch)
                record_attempt(folder, BASE, copy(buffered), serial, True)
                saved = json.loads((folder / 'attempt.json').read_bytes())
                equal((saved['author_failure'], saved['reported_built'], saved['revocation'], buffered.stop.is_set()),
                      (None, False, 'unconfirmed', True), 'non-ASCII batch cannot establish a failure')
            buffered.observe_serial(consumed)
            serial.write_bytes(consumed + (cancel + '\n' + failure + author + 'cleanup\n' + author + 'revoked\n').encode())
            record_attempt(folder, BASE, buffered, serial, True)
            saved = json.loads((folder / 'attempt.json').read_bytes())
            equal((saved['author_failure'], saved['reported_built'], saved['revocation']),
                  ('deadline', False, 'unconfirmed'), 'watcher first retains only diagnostic')
            equal((buffered.stop.is_set(), buffered.phase, buffered.requests, buffered.ticket),
                  (True, 'source', 1, None), 'diagnostics never rearm relay')
        for active in (False, True):
            trial = through('ready', build=True)
            trial.signal(owner, author + 'source')
            equal(trial.admit(None, PLAN_ROUTES[2]), True, 'admitted before cancellation')
            with ExitStack() as stack:
                left, peer = socket.socketpair()
                upstream, right = socket.socketpair()
                for stream in (left, peer, upstream, right):
                    stack.enter_context(stream)
                    stream.settimeout(2)
                left.sendall(synthetic_hello('api.eve.test'))
                trial.source_hello(peer, PLAN_ROUTES[2], True)
                if active:
                    equal(trial.start_source(peer, upstream), True, 'source started')
                trial.signal(owner, cancel)
                equal(trial.start_source(peer, upstream), False, 'cancel before connect')
                if active:
                    equal((left.recv(1), right.recv(1)), (b'', b''), 'both source ends closed')
            trial.signal(owner, author + 'stopped')
            with tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                record_attempt(folder, BASE, trial, folder / 'missing', True)
                observation = json.loads((folder / 'attempt.json').read_bytes())
                equal((observation['source_requests'], observation['revocation'], observation['forced']),
                      (1, 'unconfirmed', True), 'forced exit preserves admission')
            trial.signal(owner, author + 'cleanup')
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'cancelled source permits sign-out')
            trial.signal(owner, author + 'revoked')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            trial.check_eof('\n'.join(records))
            equal((trial.built, trial.outcome()), (False, 'cancelled-revoked'), 'cancelled build revoked')
            guest.refused(trial.check_eof, '\n'.join(records + [author + 'stopped']))
        for late in ('source', 'completed', 'built', 'stopped'):
            trial = through('ready', build=True)
            if late != 'source':
                trial.signal(owner, author + 'source')
                equal(trial.admit(None, PLAN_ROUTES[2]), True, 'in-flight response')
            if late in ('built', 'stopped'):
                trial.signal(owner, author + 'completed')
            trial.signal(owner, cancel)
            trial.signal(owner, author + late)
            if late in ('source', 'completed'):
                trial.signal(owner, author + 'stopped')
            equal((trial.ticket, trial.permit.is_set()), (None, False), 'late notice cannot rearm')
            trial.signal(owner, author + 'cleanup')
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'late cleanup')
            trial.signal(owner, author + 'revoked')
            equal((trial.requests, trial.built, trial.outcome()), (int(late != 'source'), False, 'cancelled-revoked'),
                  'late notice preserves actual admission')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            terminal_controls(copy(trial), records)
            with tempfile.TemporaryDirectory() as tmp:
                folder = Path(tmp)
                path = folder / 'attempt.json'
                serial = folder / 'serial.log'
                serial.write_bytes(panel_log(records))
                record_attempt(folder, BASE, trial, serial, False)
                stale = serial.read_text(encoding='ascii')
                serial.write_bytes(panel_log(records) + b'proc 1: operator author closed\n')
                guest.refused(finish, folder, copy(trial), serial)
                equal(json.loads(path.read_bytes())['revocation'], 'unconfirmed', 'append cannot confirm stale EOF')
                for bad in (stale.replace(AUTHOR_CLOSED, ''), stale + author + 'ready\n',
                            stale + REVOCATION_UNKNOWN + '\n'):
                    guest.refused(finish, folder, copy(trial), snapshots(bad.encode()))
                    equal(json.loads(path.read_bytes())['revocation'], 'unconfirmed', 'tainted EOF cannot confirm')
        for case in ('missing', 'duplicate', 'late completion'):
            trial = through('ready', build=True)
            trial.signal(owner, author + 'source')
            equal(trial.admit(None, PLAN_ROUTES[2]), True, 'admitted source')
            if case == 'duplicate':
                trial.signal(owner, author + 'completed')
            trial.signal(owner, cancel)
            if case == 'missing':
                guest.refused(trial.signal, owner, author + 'built')
                continue
            if case == 'late completion':
                trial.signal(owner, author + 'completed')
            trial.signal(owner, author + 'built')
            if case == 'duplicate':
                guest.refused(trial.signal, owner, author + 'built')
                continue
            trial.signal(owner, author + 'cleanup')
            trial.admit(None, PLAN_ROUTES[1])
            trial.signal(owner, author + 'revoked')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            guest.refused(trial.check_eof, '\n'.join(records))
        invalid = through('ready', build=True)
        invalid.signal(owner, cancel)
        invalid.signal(owner, author + 'source')
        guest.refused(invalid.signal, owner, author + 'completed')
        guest.refused(through('keys', build=True).signal, owner, author + 'source')
        for stop in ('cancel', 'duplicate', 'early', 'success'):
            trial = through('ready', build=True)
            trial.signal(owner, author + 'source')
            if stop == 'early':
                guest.refused(trial.signal, owner, author + 'completed')
                continue
            if stop == 'cancel':
                trial.signal(owner, cancel)
                equal(trial.ticket, None, 'cancel removes source ticket')
                continue
            equal(trial.admit(None, PLAN_ROUTES[2]), True, 'one source request')
            if stop == 'duplicate':
                guest.refused(trial.signal, owner, author + 'source')
                continue
            trial.signal(owner, author + 'completed')
            trial.signal(owner, author + 'built')
            equal((trial.requests, trial.built, trial.ticket, trial.lock_requested),
                  (1, True, None, True), 'build closes source budget')
            trial.signal(owner, cancel)
            trial.signal(owner, author + 'cleanup')
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'build sign-out')
            trial.signal(owner, author + 'revoked')
            equal(trial.outcome(), 'ready-revoked', 'build cleanup')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            terminal_controls(trial, records)
        for early in (True, False):
            trial = through('keys' if early else 'ready')
            trial.signal(owner, panel + 'cancel')
            if early:
                trial.signal(owner, author + 'registered')
                trial.signal(owner, author + 'ready')
            equal((trial.ticket, trial.permit.is_set()), (None, False), 'no late ready admission')
            trial.signal(owner, author + 'cleanup')
            equal(trial.admit(None, PLAN_ROUTES[1]), True, 'cleanup after cancel')
            trial.signal(owner, author + 'revoked')
            equal(trial.outcome(), 'cancelled' if early else 'ready-revoked', 'ready ordering')
            records = trial.events.copy()
            records.insert(records.index(cancel) + 1, ack)
            transcript = '\n'.join(records)
            trial.check_eof(transcript)
            for extra in (cancel, ack, author + 'ready', author + 'revoked', author + 'unconfirmed',
                          f'proc 2: ad24 {uuid.uuid4().hex} ready'):
                guest.refused(trial.check_eof, transcript + '\n' + extra)
            if not early:
                terminal_controls(trial, records)
                guest.refused(trial.check_eof, '\n'.join(trial.events))
                guest.refused(trial.check_eof, '\n'.join([ack, *trial.events]))
        missing = through('ready')
        missing.signal(owner, author + 'cleanup')
        missing.signal(owner, author + 'revoked')
        guest.refused(missing.check_eof, '\n'.join(missing.events))
        guest.refused(missing.check_eof, '\n'.join([*missing.events, cancel, ack]))
        duplicate = through('ready')
        for record in (cancel, cancel, author + 'cleanup', author + 'revoked'):
            duplicate.signal(owner, record)
        guest.refused(duplicate.check_eof, '\n'.join([*duplicate.events, ack]))
        retired = through('keys')
        retired.signal(owner, author + 'cleanup')
        retired.signal(owner, author + 'revoked')
        trace = '\n'.join([*retired.events, author + 'failed'])
        retired.check_eof(trace)
        retired.check_eof('\n'.join([*retired.events, cancel, ack, author + 'failed']))
        guest.refused(retired.check_eof, trace + '\n' + author + 'failed')
        equal(retired.outcome(), 'sign-in-failed', 'verification failed after grant')
        trial = through('keys')
        trial.cancel()
        guest.refused(trial.signal, owner, f'proc 2: ad24 {uuid.uuid4().hex} ready')
        equal(trial.outcome(), 'revocation-unconfirmed', 'stale ready')
        failed = through('start')
        failed.signal(owner, author + 'failed')
        equal(failed.outcome(), 'sign-in-failed', 'failure before grant')
        import chatgpt_signin as signin
        for query, cancelled in [('state=s&error=access_denied', True), ('state=s&error=server_error', False),
                                 ('state=other&error=access_denied', False), ('state=s', False)]:
            browser = Mock(path='/auth/callback?' + query)
            browser.server = Mock(ad24=True, started=True, result=None, cancelled=False,
                                  fields={'state': 's'}, live=True)
            signin.Browser.do_GET(browser)
            failed.browser_cancelled = browser.server.cancelled
            equal(failed.outcome(), 'cancelled' if cancelled else 'sign-in-failed', 'browser outcome')
        browser = Mock(path='/cancel')
        browser.server = Mock(ad24=True, started=False, result=None, cancelled=False,
                              fields={'state': 's'}, csrf='test', authority='localhost')
        browser.headers.get_all.return_value = ['http://localhost']
        browser.headers.get.return_value = '9'
        browser.rfile.read.return_value = b'csrf=test'
        signin.Browser.do_POST(browser)
        equal(browser.server.cancelled, True, 'validated browser Cancel')
        cancelled = RelayAttempt(identity)
        cancelled.signal(owner, panel + 'open')
        cancelled.signal(owner, panel + 'cancel')
        equal(cancelled.outcome(), 'cancelled', 'back before sign-in')
        equal(through('ready').outcome(), 'revocation-unconfirmed', 'ready without revocation')
        with tempfile.TemporaryDirectory() as tmp, patch('builtins.print') as report:
            for outcome in ('cancelled', 'sign-in-failed', 'revocation-unconfirmed', 'ready-revoked'):
                save(Path(tmp), 'plan-operator', dict(run='fixture', operator_outcome=outcome),
                     snapshot=('fixture', 'fixture'))
                proof = json.loads((Path(tmp) / 'plan-operator.json').read_bytes())
                equal(proof['operator_outcome'], outcome, 'operator receipt')
                equal(report.call_args.args[-1] == 'PASS', outcome == 'ready-revoked', 'operator verdict')
        for phase in ('grant', 'ready'):
            owner.stdin.reset_mock()
            trial = through(phase)
            with patch.object(time, 'monotonic', return_value=trial.soft_deadline):
                trial.expire(owner)
                trial.expire(owner)
                owner.stdin.write.assert_called_once_with(b'sendkey ctrl-l 40\n')
                guest.refused(trial.check_eof, '\n'.join(trial.events))
                guest.refused(trial.check_eof, '\n'.join([*trial.events, ack]))
                trial.signal(owner, cancel)
                trial.check_eof('\n'.join([*trial.events, ack]))
                if phase == 'grant':
                    trial.signal(owner, author + 'keys')
                equal((trial.ticket, trial.stop.is_set()), (None, False), 'reserved cleanup')
            with patch.object(time, 'monotonic', return_value=trial.soft_deadline + 44):
                trial.signal(owner, author + 'cleanup')
                equal(trial.admit(None, PLAN_ROUTES[1]), True, 'late cleanup')
            with patch.object(time, 'monotonic', return_value=trial.deadline):
                trial.expire(owner)
                equal(trial.stop.is_set(), True, 'hard cutoff')
                equal(trial.outcome(), 'revocation-unconfirmed', 'no clean-exit success')


def relay_controls():
    """Exercise actual listener admission and cancellation with no VM or DNS."""
    hello_controls()
    closed = 'proc 1: operator author closed\n'
    check_terminal(closed)
    guest.refused(check_terminal, '')
    guest.refused(check_terminal, closed * 2)
    guest.refused(check_terminal, 'proc 1: operator revocation unconfirmed\n' + closed + 'proc 1 exit 0')
    import chatgpt_signin as signin
    # No certificate, browser, listener or provider. Check routed setup only.
    browser = Mock(ad24=True)
    listener = Mock(**{'getsockname.return_value': ('127.0.0.1', 12345)})
    with patch.object(signin, 'certificate'), patch.object(socket, 'getaddrinfo') as lookup:
        helper = signin.Companion('live', Path('.'), None, None, browser, listener, panel=True)
        lookup.assert_not_called()
        if not helper.ad24 or hasattr(helper, 'hints'):
            raise AssertionError('unexpected AD24 hint setup')
    route = PLAN_ROUTES[1]
    hello = synthetic_hello(route[1])
    owner = Mock(pid=os.getpid(), **{'poll.return_value': None})
    identity = uuid.uuid4().hex
    lifecycle_controls(owner, identity)
    panel = f'proc 1: ad24 {identity} '
    author = f'proc 2: ad24 {identity} '
    for bad in (panel + 'open', panel + 'start', author + 'grant',
                f'proc 2: ad24 {uuid.uuid4().hex} start'):
        trial = RelayAttempt(identity)
        trial.signal(owner, panel + 'open')
        trial.signal(owner, 'proc 1: agent task ' + author + 'start')
        guest.require_equal(trial.phase, 'open', 'task text ignored')
        guest.refused(trial.signal, owner, bad)
        guest.refused(trial.signal, owner, author + 'start')
        guest.require_equal(trial.stop.is_set(), True, 'failed admission is terminal')
    with socket.socket() as sink:
        sink.bind(('127.0.0.1', 0))
        sink.listen(1)
        sink.settimeout(3)
        targets = dict.fromkeys(PLAN_ROUTES, sink.getsockname())

        def endpoint(devices, last):
            port = re.search(fr'id=route{last},host=127[.]0[.]0[.]1,port=(\d+)', ' '.join(devices))
            return '127.0.0.1', int(port[1])

        # Exercise the helper's actual socket ownership without any browser
        # approval, certificate generation or provider calls.
        with ExitStack() as stack:
            with patch.object(signin, 'BROWSER_PORT', 0), patch.object(signin, 'Companion') as fake:
                fake.return_value.stop = Event()
                helper = stack.enter_context(signin.serve('live', None, None, panel=True, ad24=True))
                local = fake.call_args.args[5]
            devices, trial = stack.enter_context(plan_forwarding(targets, identity))
            trial.signal(owner, panel + 'open')
            trial.helper = helper
            foreign = multiprocessing.get_context('spawn').Process(
                target=foreign_helper_client, args=(local.getsockname()[1],))
            with closing(foreign):
                foreign.start()
                foreign.join(8)
                if foreign.is_alive():
                    foreign.kill()
                    foreign.join()
                guest.require_equal(foreign.exitcode, 0, 'foreign helper client denied')
            for event, last in [('start', 4), ('discovery', 5), ('grant', 5), ('keys', 5),
                                ('registered', None), ('ready', None), ('cancel', None), ('cleanup', 5)]:
                trial.signal(owner, (panel if event == 'cancel' else author) + event)
                if last:
                    data = b'Eve/1\n' if last == 4 else hello
                    with socket.create_connection(endpoint(devices, last), 3) as client:
                        client.sendall(data)
                        with (local if last == 4 else sink.accept()[0]) as conn, conn.makefile('rb') as stream:
                            conn.settimeout(3)
                            guest.require_equal(stream.read(len(data)), data, 'attempt-bound exchange')
            trial.signal(owner, author + 'unconfirmed')
            guest.require_equal((trial.stop.is_set(), trial.unresolved), (True, True), 'warning preserved')
            guest.refused(trial.signal, owner, panel + 'open')
        guest.require_equal((local.fileno(), helper.relay.fileno()), (-1, -1), 'helper sockets closed')

        # Cancel before and after source admission while auth remains available.
        def cancel_source(partial_hello, refused=False):
            reading = Event()
            original = approved_hello

            def observe(peer, route, **kwargs):
                if route == PLAN_ROUTES[2]:
                    reading.set()
                return original(peer, route, **kwargs)

            with ExitStack() as stack:
                stack.enter_context(patch.object(sys.modules[__name__], 'approved_hello', observe))
                routes = targets.copy()
                if refused:
                    unused = stack.enter_context(socket.socket())
                    unused.bind(('127.0.0.1', 0))
                    routes[PLAN_ROUTES[2]] = unused.getsockname()
                devices, trial = stack.enter_context(plan_forwarding(routes, identity, fixture=Mock(live=False)))
                exercise_cancel(devices, trial, partial_hello, reading, refused)

        def exercise_cancel(devices, trial, partial_hello, reading, refused):
            trial.signal(owner, panel + 'open')
            for event in ('start', 'discovery', 'grant', 'keys', 'registered', 'ready', 'source'):
                trial.signal(owner, author + event)
                if event not in ('registered', 'ready', 'source'):
                    setup_route = PLAN_ROUTES[int(event != 'start')]
                    with patch.object(sys.modules[__name__], 'qemu_peer', return_value=True):
                        guest.require_equal(trial.admit(None, setup_route), True, 'setup ticket')
            with socket.create_connection(endpoint(devices, 6), 3) as client:
                data = synthetic_hello('api.eve.test')
                client.sendall(data[:6] if partial_hello else data)
                guest.require_equal(reading.wait(3), True, 'source handshake started')
                if partial_hello or refused:
                    if partial_hello:
                        trial.signal(owner, panel + 'cancel')
                    try:
                        guest.require_equal(client.recv(1), b'', 'partial source closed')
                    except ConnectionResetError:
                        pass
                else:
                    with sink.accept()[0] as conn, conn.makefile('rb') as stream:
                        conn.settimeout(3)
                        guest.require_equal(stream.read(len(data)), data, 'source connected')
                        trial.signal(owner, panel + 'cancel')
                        guest.require_equal(stream.read(1), b'', 'source closed before cleanup')
            trial.signal(owner, author + ('transport' if refused else 'stopped'))
            if refused:
                trial.signal(owner, panel + 'cancel')
            trial.signal(owner, author + 'cleanup')
            with socket.create_connection(endpoint(devices, 5), 3) as client:
                data = synthetic_hello('auth.eve.test')
                client.sendall(data)
                with sink.accept()[0] as conn, conn.makefile('rb') as stream:
                    conn.settimeout(3)
                    guest.require_equal(stream.read(len(data)), data, 'auth survived cancellation')
            trial.signal(owner, author + 'revoked')
            guest.require_equal((trial.requests, trial.built, trial.outcome()),
                                (int(not partial_hello), False, 'cancelled-revoked'), 'cancelled source cleanup')
            guest.require_equal((trial.author_failure, trial.relay_failure),
                                ('transport', 'upstream-connect') if refused else (None, None), 'source evidence')

        cancel_source(True)
        cancel_source(False, refused=True)
        cancel_source(False)

        # Reuse both listeners for the discovery, token and revocation rounds.
        with plan_forwarding(targets) as (devices, session):
            session.arm(owner)
            for _ in range(3):
                for last, name, _port in PLAN_ROUTES[1:]:
                    data = synthetic_hello(name)
                    with socket.create_connection(endpoint(devices, last), 3) as client:
                        client.sendall(data)
                        with sink.accept()[0] as conn, conn.makefile('rb') as stream:
                            conn.settimeout(3)
                            guest.require_equal(stream.read(len(data)), data, 'repeated handshake')
                            conn.sendall(bytes([last]))
                            guest.require_equal(client.recv(1), bytes([last]), 'repeated reply')

        # A refused upstream fails one connection. The same route must still
        # carry both Author cleanup attempts, then reject further admissions.
        with socket.socket() as retry:
            retry.bind(('127.0.0.1', 0))
            retry.settimeout(3)
            with plan_forwarding(targets | {route: retry.getsockname()}) as (devices, session):
                session.arm(owner)
                address = endpoint(devices, 5)
                with socket.create_connection(address, 5) as client:
                    client.sendall(hello)
                    try:
                        guest.require_equal(client.recv(1), b'', 'failed upstream closed')
                    except ConnectionResetError:
                        pass
                retry.listen(1)
                session.cleanup()
                guest.refused(session.cleanup)
                for _ in range(2):
                    with socket.create_connection(address, 3) as client:
                        client.sendall(hello)
                        with retry.accept()[0] as conn, conn.makefile('rb') as stream:
                            conn.settimeout(3)
                            guest.require_equal(stream.read(len(hello)), hello, 'cleanup after failure')
                with patch.object(sys.modules[__name__], 'qemu_peer', return_value=True):
                    guest.refused(session.admit, None, route)
                    guest.refused(session.admit, None, PLAN_ROUTES[2])
                session.close()
                guest.refused(session.arm, owner)

        def attempt(data, armed):
            with ExitStack() as stack:
                devices, session = stack.enter_context(plan_forwarding(targets))
                if armed:
                    session.arm(owner)
                    guest.refused(session.arm, owner)
                client = stack.enter_context(socket.create_connection(endpoint(devices, 5), 3))
                client.sendall(data)
                if armed and data == hello:
                    # Accept can win the race with sendall. Establish that the
                    # exchange is active before cancelling the relay.
                    with sink.accept()[0] as conn, conn.makefile('rb') as stream:
                        conn.settimeout(3)
                        guest.require_equal(stream.read(len(hello)), hello, 'unchanged hello before cancel')
                        session.close()
                        guest.require_equal(stream.read(), b'', 'cancel closes active upstream')
                    return
                try:
                    guest.require_equal(client.recv(1), b'', 'rejected relay closed')
                except ConnectionResetError:
                    pass

        for data, armed in [(hello, False), (b'GET /', True), (synthetic_hello(PLAN_ROUTES[2][1]), True)]:
            guest.refused(attempt, data, armed)
            if select.select([sink], [], [], 0)[0]:
                raise AssertionError('upstream connected before admission')
        attempt(hello, True)
    print('Relay admission, wrong origin and active teardown PASS')


def route_controls(folder, cmd):
    """A separate disposable VM with synthetic handshakes and loopback responders."""
    import struct
    if OPERATOR:
        # Discard the preflight answers. The route probe can take several minutes.
        operator_routes(folder, 'preflight')
    hello_controls()
    guest.refused(bounded_routes, stalled_lookup, .1)
    equal = guest.require_equal
    with socket.socket() as server, socket.socket() as client:
        server.bind(('127.0.0.1', 0))
        server.listen(1)
        client.connect(server.getsockname())
        with server.accept()[0] as peer:
            equal((qemu_peer(peer, os.getpid()), qemu_peer(peer, 0)), (True, False), 'local peer ownership')
    with patch.object(socket, 'getaddrinfo') as lookup:
        equal(route_target(PLAN_ROUTES[0]), ('127.0.0.1', 47823), 'helper')
        lookup.assert_not_called()
        for bad in [(5, 'example.invalid', 443), (4, '127.0.0.1', 80), (7, 'api.openai.com', 443)]:
            guest.refused(route_target, bad)
        def answer(ip):
            return (socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, '', (ip, 443))
        for route in PLAN_ROUTES[1:]:
            lookup.return_value = [answer('8.8.8.8')]
            equal(route_target(route), ('8.8.8.8', 443), 'numeric answer only')
            lookup.assert_called_with(route[1] + '.', 443, socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP)
            for ip in ('127.0.0.1', '169.254.1.2', '10.0.2.2', '192.168.1.2', '224.0.0.1', '203.0.113.10'):
                lookup.return_value = [answer('8.8.8.8'), answer(ip)]
                guest.refused(route_target, route)

    probe = folder / 'probe'
    shutil.copytree(folder / 'esp', probe / 'esp')
    shutil.copyfile(folder / 'vars.fd', probe / 'vars.fd')
    files = {'Routes.ELF': (folder / 'Routes.ELF').read_bytes(), 'Run.TXT': b'/Modern/Routes.ELF\n'}
    image = probe / 'esp/TempleOS.IMG'
    image.write_bytes(guest.scripted_volume(files))
    guest.validate_image(image, files)
    # Omit both NVMe namespaces. The probe cannot see Author or the workspace.
    args = cmd[:cmd.index('-drive')] + cmd[cmd.index('-drive', cmd.index('-device') + 1):]
    args[args.index('-display') + 1] = 'none'
    args += ['-object', 'filter-dump,id=traffic,netdev=ad13net,file=routes.pcap']
    served = []

    def respond(listener, last):
        for _ in range(2 if last == 5 else 1):
            respond_once(listener, last)

    def respond_once(listener, last):
        with listener.accept()[0] as conn:
            conn.settimeout(5)
            expected = b'?' if last == 4 else (folder / f'hello{last}.bin').read_bytes()
            received = bytearray()
            while len(received) < len(expected):
                part = conn.recv(len(expected) - len(received))
                if not part:
                    return
                received.extend(part)
            if received == expected:
                conn.sendall(bytes([last]))
                served.append(last)

    with ExitStack() as stack:
        targets = {}
        responders = []
        for route in PLAN_ROUTES:
            listener = stack.enter_context(socket.socket())
            listener.bind(('127.0.0.1', 0))
            listener.listen(1)
            listener.settimeout(240)
            targets[route] = listener.getsockname()
            responder = Thread(target=respond, args=(listener, route[0]), daemon=True)
            responder.start()
            responders.append(responder)
        devices, session = stack.enter_context(plan_forwarding(targets))
        with subprocess.Popen(args + devices, cwd=probe, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL) as result:
            try:
                session.arm(result)
                result.wait(timeout=300)
            finally:
                if result.poll() is None:
                    result.kill()
        for responder in responders:
            responder.join(1)
            if responder.is_alive():
                raise ValueError('unfinished synthetic responder')
    log = (probe / 'serial.log').read_text(encoding='ascii')
    check_boot_end(dict(timed_out=False, qemu_exit=result.returncode), log.splitlines())
    equal(served, [4, 5, 6, 5], 'fixed relay responses')
    equal([line for line in log.splitlines() if line.startswith('proc 1: route ')], [
        'proc 1: route [10, 0, 2, 4] 47823 1 4', 'proc 1: route [10, 0, 2, 5] 443 1 5',
        'proc 1: route [10, 0, 2, 6] 443 1 6',
        'proc 1: route [10, 0, 2, 5] 443 1 5',
        'proc 1: route [10, 0, 2, 4] 443 -6 0',
        'proc 1: route [10, 0, 2, 2] 47823 -6 0', 'proc 1: route [192, 168, 42, 7] 443 -6 0',
        'proc 1: route [203, 0, 113, 10] 443 -6 0'], 'route controls')
    syn, replies, resets = set(), set(), set()
    for frame in nic.frames(probe / 'routes.pcap') or []:
        if frame[12:14] != b'\x08\x00' or frame[23] != 6:
            continue
        at = 14 + 4 * (frame[14] & 15)
        sport, dport = struct.unpack_from('!HH', frame, at)
        flags = frame[at+13] & 0x16
        if frame[26:30] == bytes([10, 0, 2, 15]):
            if frame[30:33] != bytes([10, 0, 2]):
                raise ValueError('off-subnet TCP frame')
            if flags == 2:
                syn.add((frame[33], dport))
        elif flags == 0x12:
            replies.add((frame[29], sport))
        elif flags == 0x14:
            resets.add((frame[29], sport))
    allowed = {(4, 47823), (5, 443), (6, 443)}
    denied = {(4, 443), (2, 47823)}
    equal((syn, replies, resets & denied), (allowed | denied, allowed, denied), 'route capture')
    print('Synthetic fixed routes, gateway, wrong port and off-subnet controls PASS', flush=True)
    return dict(qemu=args + devices, capture=run_kernel.sha256(probe / 'routes.pcap'),
                image=run_kernel.sha256(image), serial=run_kernel.sha256(probe / 'serial.log'))


class BlankPanel(ValueError):
    """The compositor has not displayed the panel contents yet."""


def panel_frame(path, log):
    from test_display import BORDER, TITLE, fnv, placed

    frames = re.findall(r'^proc 1: offline frame ([0-9a-f]{16})\r?$', log.partition(LockedPlan.lock)[2], re.M)
    if not frames or not path.is_file():
        raise ValueError('missing locked panel frame')
    # This QEMU screendump has a fixed mode and a single P6 raster.
    w, h = 1280, 800
    header = b'P6\n1280 800\n255\n'
    data = path.read_bytes()
    if not data.startswith(header) or len(data) != len(header) + w * h * 3:
        raise ValueError('expected one complete 1280x800 QEMU screen')
    pixels = data[len(header):]
    x, y = placed((w, h), 1, 560, 360)
    start = ((y + TITLE) * w + x + BORDER) * 3
    rows = b''.join(pixels[i:i + 560 * 3] for i in range(start, start + 136 * w * 3, w * 3))
    if not any(rows):
        raise BlankPanel('blank Local status')
    guest.require_equal(f'{fnv(rows):016x}', frames[-1], 'displayed Local status')


def capture_panel(vm, monitor, serial, frame, relay=None):
    # window_draw can return before scanout. Never reuse a previous dump.
    end = time.monotonic() + 10
    attempt = 0
    while vm.poll() is None and time.monotonic() < end:
        dump = frame.with_name(f'{frame.stem}-{attempt}.ppm')
        if dump.exists() or frame.exists():
            raise ValueError('stale panel capture')
        monitor(b'screendump ' + dump.name.encode('ascii'))
        while not dump.exists() or dump.stat().st_size < 1280 * 800 * 3:
            if vm.poll() is not None or time.monotonic() >= end:
                raise ValueError('panel capture failed')
            time.sleep(.1)
        try:
            panel_frame(dump, serial_text(serial, relay))
        except BlankPanel:
            attempt += 1
            time.sleep(.1)
            continue
        if vm.poll() is not None or time.monotonic() >= end:
            break
        dump.rename(frame)
        return
    raise ValueError('panel ended or timed out before locked Local presentation')


def panel_capture_controls():
    from test_display import BORDER, TITLE, fnv, placed

    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        serial = folder / 'serial.log'
        frame = folder / 'panel.ppm'
        vm = Mock(**{'poll.return_value': None})
        header = b'P6\n1280 800\n255\n'
        black = header + bytes(1280 * 800 * 3)
        x, y = placed((1280, 800), 1, 560, 360)
        first = len(header) + ((y + TITLE) * 1280 + x + BORDER) * 3
        painted = bytearray(black)
        painted[first] = 1

        def capture(command):
            (folder / command.split()[1].decode()).write_bytes(next(images))

        def status(hash_value):
            serial.write_text(f'{LockedPlan.lock}\nproc 1: offline frame {hash_value}\n', encoding='ascii')

        status('03f245cbf6fe3331')
        images = iter([black, painted])
        guest.refused(capture_panel, vm, capture, serial, frame)
        if frame.exists():
            raise AssertionError('accepted mismatched Local status')
        guest.refused(capture_panel, vm, capture, serial, frame)
        images = iter([black])
        with patch.object(time, 'monotonic', side_effect=[0, 0, 11]):
            guest.refused(capture_panel, vm, capture, serial, folder / 'expired.ppm')
        status(f'{fnv(bytes([1]) + bytes(560 * 136 * 3 - 1)):016x}')
        for name, raster in [('matching', painted), ('black', black)]:
            oversized = folder / f'{name}.ppm'
            images = iter([raster + b'x'])
            monitor = Mock(side_effect=capture)
            guest.refused(capture_panel, vm, monitor, serial, oversized)
            monitor.assert_called_once_with(f'screendump {name}-0.ppm'.encode('ascii'))
            if oversized.exists():
                raise AssertionError('promoted oversized panel capture')
        images = iter([black, painted])
        capture_panel(vm, capture, serial, folder / 'fresh.ppm')
        guest.require_equal((folder / 'fresh.ppm').read_bytes() == painted, True, 'fresh Local capture')


def check_terminal(log):
    if REVOCATION_UNKNOWN in log.splitlines():
        raise ValueError('Remote revocation unconfirmed. Disconnect in ChatGPT settings.')
    if log.splitlines().count(AUTHOR_CLOSED) != 1:
        raise ValueError('missing or duplicate Author exit notice; revocation unconfirmed')


def startup_records(data):
    """Only complete LF or CRLF records. Allow the final locked frame after arming."""
    armed = b'proc 1: operator armed'
    lines = [line.removesuffix(b'\r') for line in data.split(b'\n')[:-1]]
    index = lines.index(armed)
    if any(b': ad24 ' in line or b'operator account drawn' in line
           or re.match(rb'proc [12](?: exit | fault|: operator (?:author closed|revocation unconfirmed))', line)
           for line in lines[:index]):
        raise ValueError('unexpected activity before account open')
    index += 1
    while index < len(lines) and re.fullmatch(rb'proc 1: offline frame [0-9a-f]{16}', lines[index]):
        index += 1
    return lines[index:]


def open_account(serial, monitor, relay=None):
    data = serial_snapshot(serial, relay)
    if startup_records(data):
        raise ValueError('unexpected activity before account open')
    # A frame may still be arriving. Never send the key over a partial event.
    until = time.monotonic() + 10
    while not data.endswith(b'\n'):
        time.sleep(.02)
        updated = serial_snapshot(serial, relay)
        if time.monotonic() >= until or not updated.startswith(data) or startup_records(updated):
            raise ValueError('invalid arming record')
        data = updated
    monitor(b'sendkey ctrl-k 40')
    return data


def follow_attempt(vm, serial, relay, operator, prefix):
    import chatgpt_signin as signin
    seen = len(prefix)
    expected = [f'proc 1: ad24 {relay.identity} open'.encode(), ACCOUNT_DRAWN.encode()]
    until = time.monotonic() + 10
    checked = WorkTranscript()
    keys, typed, key_until = [], 0, 0
    with ExitStack() as helper:
        try:
            relay.observe_serial(prefix)
            while True:
                running = vm.poll() is None
                if running:
                    relay.expire(vm)
                    if relay.work and relay.owner is not None and not relay.stop.is_set() and not keys:
                        # Hours of log are too much to read again without a change.
                        with serial.open('rb') as stream:
                            unchanged = stream.seek(0, 2) == relay.serial_size
                        if unchanged:
                            time.sleep(.02)
                            continue
                data = serial_snapshot(serial, relay)
                complete = data.rfind(b'\n') + 1
                if relay.owner is None:
                    if not running or relay.stop.is_set() or time.monotonic() >= until:
                        raise ValueError('account screen unavailable before sign-in')
                    # Inspect this entire read before dispatching even the first open.
                    records = startup_records(data)
                    if records != expected[:len(records)]:
                        raise ValueError('account screen does not match this attempt')
                    if records != expected or complete != len(data):
                        time.sleep(.02)
                        continue
                    if operator:
                        purpose = ('Work session. No turn limit.' if relay.work else
                                   'One QEMU driver prompt and local build.' if relay.build else 'One sign-in only. No tasks.')
                        print('QEMU (AD24 Eve-0) account screen confirmed.', purpose, flush=True)
                transcript = checked.feed(data[:complete]) if relay.work else attempt_lines(data[:complete])
                lines = transcript[data.count(b'\n', 0, seen):]
                pending = None
                for line in lines:
                    if attempt_terminal(line):
                        relay.close()
                    elif not relay.stop.is_set():
                        before = relay.phase
                        pending = relay.apply_signal(vm, line) or pending
                        if relay.work and relay.phase != before and relay.phase in (*WORK_NEXT, 'stopped', 'built'):
                            print(f'Exchange {relay.requests + (relay.phase == "source")}: {pending or relay.phase}', flush=True)
                        if before == 'locked' and relay.phase == 'open':
                            print('Eve received Ctrl+K.', flush=True)
                            if operator:
                                channel = helper.enter_context(signin.serve('live', None, None, panel=True, ad24=True,
                                                                            plan_build=relay.build, work=relay.work))
                                relay.helper = channel
                                print('Pair only with this Eve window:', ' '.join(re.findall('.{4}', channel.pin)),
                                      flush=True)
                            elif relay.build:
                                # Only the isolated synthetic helper supplies these keys.
                                keys = ['p', *relay.fixture.pin, 'ret']
                            else:
                                # Exercise the same lock request and confirmation
                                # as idle expiry without waiting ten minutes.
                                relay.soft_deadline = time.monotonic()
                                relay.expire(vm)
                if pending is not None:
                    relay.author_failure = relay.validated_failure(transcript, pending)
                seen = complete
                if keys and running and not relay.cancelled and not relay.stop.is_set():
                    # Panel drops keys that arrive before it has drawn the last one, and draws
                    # once for each key it takes. Send the next key only after that record.
                    drawn = transcript.count(ACCOUNT_DRAWN) - 1
                    if drawn > typed:
                        raise ValueError(f'unexpected key on the account screen after key {typed} of {len(keys)}')
                    if drawn < typed:
                        if time.monotonic() >= key_until:
                            raise ValueError(f'account screen lost key {typed} of {len(keys)}')
                    elif typed == len(keys):
                        keys = []
                    else:
                        vm.stdin.write(f'sendkey {keys[typed]} 40\n'.encode())
                        vm.stdin.flush()
                        typed += 1
                        key_until = time.monotonic() + 10
                if relay.cancelled or relay.cleanup_left is not None:
                    helper.close()
                if relay.stop.is_set() or not running:
                    break
                time.sleep(.02)
        except (ValueError, OSError):
            relay.lifecycle_rejected = True
            raise
        finally:
            relay.close()
            if operator and relay.helper is not None:
                relay.browser_cancelled = relay.helper.browser.cancelled
            if relay.unresolved:
                print('Remote revocation unconfirmed. Disconnect in ChatGPT settings.', flush=True)


def close_panel(vm, serial, frame, relay=None, sequence='', operator=False):
    def wait_for(marker, seconds=10, *, record=False):
        end = time.monotonic() + seconds
        while vm.poll() is None and time.monotonic() < end:
            if serial.exists():
                data = serial_snapshot(serial, relay)
                if record:
                    data = data.replace(b'\r\n', b'\n').split(b'\n')[:-1]
                if marker in data:
                    return
            time.sleep(.1)
        raise ValueError(f'panel ended or timed out before {marker!r}')

    def monitor(command):
        vm.stdin.write(command + b'\n')
        vm.stdin.flush()

    wait_for(b'proc 1: offline frame ', 90)
    if relay is not None and not operator:
        # Exercise operator timing before the rehearsal keys give scanout time.
        capture_panel(vm, monitor, serial, frame.with_name('initial.ppm'), relay)
        monitor(b'sendkey ctrl-l 40')
        time.sleep(.15)
    for key, action in ([] if operator else [(b'ctrl-k', b'account'), (b'x', b'text'), (b'ret', b'submit')]):
        monitor(b'sendkey ' + key + b' 40')
        wait_for(b'proc 1: offline ' + action + b' ignored')
    capture_panel(vm, monitor, serial, frame, relay)
    if relay is not None:
        if relay.build:
            check_processes(serial_text(serial, relay), [SDK_MOUNT, 'proc 1 start: image 0',
                START_EVENT + '1', 'app install: Author version 1', 'proc 2 start: an installed app',
                START_EVENT + '2', 'proc 1: agent AD24 build-only Local', LockedPlan.project, LockedPlan.lock],
                all_agent=True)
        wait_for(b'proc 1: operator terminal ordering checked')
        wait_for(b'net: lease addr=[10, 0, 2, 15] router=[0, 0, 0, 0] mask=[255, 255, 255, 0]')
        data = serial_snapshot(serial, relay)
        if b'operator account drawn' in data:
            raise ValueError('account opened before verified presentation')
        if b'operator armed' in data or b': ad24 ' in data:
            raise ValueError('early monitor activation')
        for key in sequence:
            monitor(b'sendkey ' + key.encode() + b' 40')
            time.sleep(.12)
        wait_for(b'proc 1: operator armed', record=True)
        prefix = open_account(serial, monitor, relay)
        follow_attempt(vm, serial, relay, operator, prefix)
        if operator:
            if vm.poll() is None:
                monitor(b'sendkey ctrl-q')
                vm.wait(timeout=20)
            return
        wait_for(f'proc 1: operator lock sent {relay.identity}'.encode())
        relay.close()
        guest.refused(relay.arm, vm)
    if vm.poll() is not None:
        raise ValueError('panel exited before close')
    monitor(b'sendkey ctrl-q')
    vm.wait(timeout=20)


def panel_source_control(folder):
    """Observe the actual compiler paths without writing to the checkout or running a compiler."""
    import test_ad6_memory as ad6

    tree = git('rev-parse', 'HEAD^{tree}')
    # TEMP/TMP can point into this checkout even though the default usually does not.
    with patch.object(tempfile, 'tempdir', str(folder)), patch.object(subprocess, 'run') as blocked:
        guest.refused(panel_build, folder, tree)
        blocked.assert_not_called()
    if (folder / 'plan-panel.json').exists() or (folder / 'Panel.ELF').exists():
        raise AssertionError('in-checkout snapshot produced panel evidence')
    print('In-checkout temporary directory refused before export PASS')
    run = subprocess.run
    roots = []

    def observe(cmd, **kwargs):
        if cmd[0] == 'git':
            return run(cmd, **kwargs)
        root = Path(kwargs['cwd'])
        if root == ROOT or ROOT in root.parents:
            raise AssertionError('compiler used the mutable checkout')
        roots.append(root)
        if cmd[0] == nic.RUSTC:
            guest.require_equal(cmd[-1], root / 'tools/apps/agentpanel.rs', 'Panel source')
            (folder / 'Panel.ELF').write_bytes(b'panel')
        else:
            lib = Path(kwargs['env']['CARGO_TARGET_DIR']) / 'x86_64-unknown-none/release/libtls.rlib'
            lib.parent.mkdir(parents=True)
            lib.write_bytes(b'tls')
        for name in ('tools/apps/agentpanel.rs', 'tls/Cargo.toml', '.cargo/config.toml'):
            guest.require_equal((root / name).read_bytes(), subprocess.check_output(
                ['git', 'show', tree + ':' + name]), 'committed compiler input')

    def look():
        guest.require_equal(ad6.ROOT, roots[0], 'desktop build root')
        return []

    with patch.object(subprocess, 'run', observe), patch.object(ad6, 'look_args', look):
        panel_build(folder, tree)
    guest.require_equal(roots, [roots[0]] * 2, 'shared Panel and TLS snapshot')
    print('Panel, TLS and desktop use the same isolated committed tree PASS')


def panel_build(folder, tree, sequence='', identity='', *, build=False, fixture=False, work=False):
    """Build outside the checkout so Cargo cannot inherit its mutable .cargo/config.toml."""
    import test_ad6_memory as ad6

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve(strict=True)
        checkout = ROOT.resolve(strict=True)
        if any(p.samefile(checkout) for p in (root, *root.parents)):
            raise ValueError('panel snapshot must be outside the checkout')
        archive = root / 'panel.zip'
        subprocess.run(['git', 'archive', '--format=zip', '-o', archive, tree, '--',
                        '.cargo', 'Cargo.toml', 'Cargo.lock', 'desktop', 'hcbindgen', 'holyc', 'kernel',
                        'klib', 'select', 'tls', 'wasirt', 'tools/apps', 'tools/fonts', 'tools/sdk',
                        'tools/fixtures/ad24/transport.rs', 'tools/fixtures/ad24/Task.txt',
                        'tools/fixtures/ad24/Device.txt', 'tools/scripts/test_ad24_trial.py'], cwd=ROOT, check=True)
        with zipfile.ZipFile(archive) as source:
            source.extractall(root)
        src = root / 'tools/apps/agentpanel.rs'
        harness = run_kernel.sha256(root / 'tools/scripts/test_ad24_trial.py')
        env = dict(os.environ, CARGO_TARGET_DIR=str(folder / 'tls'), CARGO_PROFILE_RELEASE_OPT_LEVEL='z')
        subprocess.run([run_kernel.cargo(), 'build', '--locked', '-p', 'tls', '--release', '--target',
                        'x86_64-unknown-none'], cwd=root, check=True, env=env)
        with patch.object(agent, 'GUEST_TARGET', env['CARGO_TARGET_DIR']), patch.object(ad6, 'ROOT', root):
            extra = ('--cfg', 'ad24_operator') if sequence else ()
            flags = ('--cfg', 'ad24_plan_build') if build else ()
            if work:
                flags += ('--cfg', 'ad24_plan_session')
            if fixture:
                flags += ('--cfg', 'ad24_build_fixture', '--cfg', 'siwc_fixture')
            extra += flags
            with patch.dict(os.environ, AD24_ARM=sequence, AD24_ATTEMPT=identity):
                panel = compile_image(src, folder / 'Panel.ELF', '--cfg', 'ad24_panel', *extra, '-C', 'opt-level=1',
                                      *ad6.look_args(), *agent.tls_args(), cwd=root)
            if sequence:
                with patch.dict(os.environ, AD24_ATTEMPT=identity):
                    compile_image(root / 'tools/apps/agent.rs', folder / 'Author.ELF', '--cfg', 'ad24_routes',
                                  *flags, '-C', 'opt-level=z', '-C', 'strip=symbols', *agent.tls_args(), cwd=root)
                for last, name, _ in PLAN_ROUTES[1:]:
                    data = synthetic_hello(name)
                    (folder / f'hello{last}.bin').write_bytes(data)
                    (root / f'tools/fixtures/ad24/hello{last}.bin').write_bytes(data)
                compile_image(root / 'tools/fixtures/ad24/transport.rs', folder / 'Routes.ELF',
                              '--cfg', 'ad24_route_probe', '-C', 'opt-level=z', *agent.tls_args(), cwd=root)
        inputs = dict(tree=tree, panel=run_kernel.sha256(src), tls_tree=git('rev-parse', tree + ':tls'),
                      lock=run_kernel.sha256(root / 'Cargo.lock'),
                      tls=run_kernel.sha256(folder / 'tls/x86_64-unknown-none/release/libtls.rlib'))
        return panel, inputs, harness


def synthetic_provider(stack, identity):
    sys.path.insert(0, str(HERE.parent / 'prototypes/siwc'))
    import chatgpt_signin

    server = stack.enter_context(chatgpt_signin.serve('offline', {}, ROOT, panel=True))
    provider = server.fixture
    provider.lifetime = lambda: 3600
    inputs = materials()
    prompt_text = ('One response only. Return a single native patch main.rs new. The controller builds it. '
                   'No follow-up requests. The pinned SDK supplies mod tos, which already defines _start, the allocator and the panic handler. '
                   'Define fn main() -> u32; do not define `_start`, an allocator or a panic handler.\n'
                   + inputs['Task.txt'].decode() + '\n' + inputs['Device.txt'].decode())

    def inference(headers, body):
        if (headers.get('authorization') != 'Bearer ' + provider.access or provider.revokes
                or provider.renewals or provider.exchanges != 1 or provider.turns
                or headers.get('content-type') != 'application/json'):
            raise ValueError('unexpected synthetic session')
        provider.turns += 1
        request = json.loads(body)
        if (request['model'] != PLAN_MODEL or request['reasoning'] != PLAN_REASONING
                or request['input'] != [dict(role='user', content=prompt_text)]
                or request['store'] is not False or request['stream'] is not True
                or request['parallel_tool_calls'] is not False or 'patch main.rs new only' not in request['instructions']):
            raise ValueError('unexpected synthetic request')
        command = ('patch main.rs new\n@with\n#![no_std]\n#![no_main]\nmod tos;\n'
                   'fn main() -> u32 { tos::debug(b"' + identity + '"); 0 }')
        return plan_response(0, dict(type='function_call', namespace='eve', name='workspace', call_id='call_0',
                                     arguments=json.dumps(dict(command=command), separators=(',', ':'))))

    provider.inference = inference
    return server


class WorkProvider:
    """Offline only. A short scripted task that covers refresh, a failed build and new records."""
    NOTES = 'NOTES: main.rs holds the sample.'

    def __init__(self, identity):
        code = '#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b"' + identity + '"); 0 }'
        broken = code.replace('0 }', '}')
        # Author's fixture starts a record after four exchanges.
        self.script = [
            [lambda _: 'list', lambda _: 'patch main.rs new\n@with\n' + broken, lambda _: 'build App 1',
             lambda _: 'diagnostics 3', self.NOTES],
            [lambda _: 'list',
             lambda out: f'patch main.rs {self.version(out)}\n{broken.splitlines()[-1]}\n@with\n{code.splitlines()[-1]}',
             lambda _: 'build App 1', lambda _: 'read main.rs', self.NOTES],
            # A patch without @with is malformed. Author reports it and asks again.
            [lambda _: 'patch main.rs new\nfn main() {}', '@done built']]
        self.expected = [None, 'list success', 'patch success', 'build failed', 'diagnostics success',
                         None, 'list success', 'patch success', 'build success', 'read success', None, None]
        self.part = self.turns = self.step = 0

    @staticmethod
    def version(output):
        return re.search(r'^main[.]rs [0-9]+ (\S+)$', output, re.M)[1]

    def reply(self, request):
        if (request['model'] != PLAN_MODEL or request['reasoning'] != PLAN_REASONING
                or request['store'] is not False or request['stream'] is not True
                or request['parallel_tool_calls'] is not False or 'patch main.rs' not in request['instructions']
                or re.search(r'\b(install|test|launch|run|procs|log|source)\b', request['instructions'], re.I)
                or re.search(r'\bstop\b|@done', request['instructions'], re.I)):
            raise ValueError('unexpected synthetic request')
        messages = request['input']
        inputs = materials()
        if (messages[0]['role'] != 'user' or not all(inputs[n].decode() in messages[0]['content'] for n in DOCS)
                or (self.NOTES in messages[0]['content']) != (self.part > 0)):
            raise ValueError('unexpected synthetic task')
        steps = self.script[self.part]
        step = steps[self.step]
        self.step += 1
        output = ''
        if (step == '@done built') != messages[-1].get('content', '').startswith(
                '@error the last reply was not usable and nothing ran.'):
            raise ValueError('unexpected synthetic retry')
        if self.expected[self.turns] is not None:
            result = messages[-2 if step is self.NOTES else -1]
            output = result['output']
            tool, status = self.expected[self.turns].split()
            if (result['type'] != 'function_call_output'
                    or not re.match(rf'@result [0-9]+ {tool}\b.*\nstatus {status} ', output)):
                raise ValueError('unexpected synthetic tool result')
        turn = self.turns
        self.turns += 1
        if callable(step):
            command = json.dumps(dict(command=step(output)), separators=(',', ':'))
            return plan_response(turn, dict(type='function_call', namespace='eve', name='workspace',
                                            call_id=f'call_{turn}', arguments=command))
        if step is self.NOTES:
            if messages[-1]['role'] != 'user' or 'handoff' not in messages[-1]['content']:
                raise ValueError('missing handoff request')
            self.part += 1
            self.step = 0
        return plan_response(turn, None, step)


def work_provider(stack, identity):
    sys.path.insert(0, str(HERE.parent / 'prototypes/siwc'))
    import chatgpt_signin

    server = stack.enter_context(chatgpt_signin.serve('offline', {}, ROOT, panel=True))
    provider = server.fixture
    provider.lifetime = lambda: 3600 if provider.renewals else 300
    provider.work = WorkProvider(identity)

    def inference(headers, body):
        if (headers.get('authorization') != 'Bearer ' + provider.access or provider.revokes
                or provider.renewals != 1 or provider.exchanges != 1
                or headers.get('content-type') != 'application/json'):
            raise ValueError('unexpected synthetic session')
        provider.turns += 1
        return provider.work.reply(json.loads(body))

    provider.inference = inference
    return server


def failed_build(lines, identity):
    """Author stopped by itself after Build reported a failure, before any cancellation."""
    stopped = f'proc 2: ad24 {identity} stopped'
    cancel = f'proc 1: ad24 {identity} cancel'
    if stopped not in lines or cancel in lines[:lines.index(stopped)]:
        return False
    return any(re.match(r'proc 4: build failed: ', line) for line in lines[:lines.index(stopped)])


def final_panel_snapshot(serial, relay, qemu_exit, operator):
    """Use the same immutable boot transcript for all checks and both receipts."""
    try:
        data = serial_snapshot(serial, relay)
        if relay is not None:
            lines = attempt_lines(data, final=True, work=relay.work)
            log = '\n'.join([*lines, ''])
            relay.check_eof(log)
            relay.build_failed = relay.build and not relay.work and failed_build(lines, relay.identity)
            if operator and not relay.build and REVOCATION_UNKNOWN in lines:
                relay.unresolved = True
            else:
                check_terminal(log)
        else:
            log = data.decode('ascii').replace('\r\n', '\n')
            lines = log.splitlines()
        check_boot_end(dict(timed_out=False, qemu_exit=qemu_exit), lines)
        guest.require_equal([line for line in lines if line.startswith(('win 1 open:', 'win focus ', 'win 1 closed'))],
                            ['win 1 open: proc 1 560x360', 'win focus 1', 'win 1 closed'], 'visible panel lifecycle')
        return log, guest.digest(data)
    except (ValueError, OSError):
        if relay is not None:
            relay.lifecycle_rejected = True
        raise


def record_attempt(folder, head, relay, serial, forced):
    write_attempt(folder, head, relay, relay.capture_diagnostic(serial), forced, final=False)


def write_attempt(folder, head, relay, digest, forced, *, final):
    confirmed = final and not forced and not relay.lifecycle_rejected and relay.phase == 'revoked' and not relay.unresolved
    synthetic = getattr(relay, 'fixture', None) is not None
    observed = dict(head=head, attempt=relay.identity, synthetic=synthetic, approved=relay.ready and not synthetic,
                    source_requests=relay.requests, reported_built=relay.built,
                    terminal=relay.phase if confirmed else 'unconfirmed', forced=forced,
                    outcome=relay.outcome() if confirmed else 'revocation-unconfirmed',
                    revocation='confirmed' if confirmed else 'unconfirmed',
                    serial=digest)
    if relay.build:
        # Independent observations. Admission alone says nothing about delivery.
        observed.update(author_failure=relay.author_failure, relay_failure=relay.relay_failure)
    if relay.work:
        observed.update(work_session=True, renewals=relay.renewals)
    # A later host check can still refuse a completed session, so it always keeps these.
    # --candidate compares this file exactly for a one-response build.
    if relay.retained is not None and (relay.work or observed['outcome'] != 'ready-revoked'):
        observed.update(relay.retained)
    temporary = folder / 'attempt.tmp'
    temporary.write_text(json.dumps(observed) + '\n', encoding='ascii', newline='\n')
    temporary.replace(folder / 'attempt.json')


def export_records(folder, disk):
    """Keep the transcripts and the last source for review, whatever ended the session."""
    records = guest.work_records(disk)
    (folder / 'records').mkdir()
    for name, data in records.items():
        (folder / 'records' / name).write_bytes(data)
    retained = dict(files=guest.hashes(records), last_build=last_build(records))
    if retained['last_build']:
        (folder / 'records/Last-Build.txt').write_text(retained['last_build']['output'], encoding='utf-8', newline='\n')
    print('Source and work records:', folder / 'records', flush=True)
    return records, retained


def tool_results(data):
    """The tool results in a klib::agent Work record (encode_record), oldest first."""
    at = 0

    def line():
        nonlocal at
        end = data.index(b'\n', at)
        text, at = data[at:end], end + 1
        return text

    def field():
        nonlocal at
        end = data.index(b':', at)
        size = data[at:end]
        if not re.fullmatch(rb'0|[1-9][0-9]{0,6}', size):
            raise ValueError('invalid work record')
        at = end + 1 + int(size) + 1
        if data[at - 1:at] != b'\n':
            raise ValueError('invalid work record')
        return data[end + 1:at - 1].decode('utf-8')

    header = [line() for _ in range(5)]
    if header[:2] != [b'ad24-local 1', b'project Local']:
        raise ValueError('invalid work record')
    field()
    line()
    results = []
    while data[at:at + 4] == b'rec ':
        _, _, tool, status, code, *_ = line().decode('ascii').split(' ')
        call, _, detail, output = field(), field(), field(), field()
        results.append(dict(tool=tool, call=call, status=status, exit=code, detail=detail, output=output))
    return results


def last_build(records):
    """The compiler output Eve saw for the last build, from the newest record that has one."""
    work = [n for n in records if n.startswith('Local.AD24')]
    for name in sorted(work, key=lambda n: int(n.rpartition('.')[2]) if n != 'Local.AD24' else 1 << 62, reverse=True):
        builds = [r for r in tool_results(records[name]) if r['tool'] == 'build']
        if builds:
            return dict(record=name, **builds[-1])
    return None


def check_records(records):
    """One current record and a gapless archive, all in Author's format."""
    names = {'Local.AD24'} | {f'Local.AD24.{i}' for i in range(1, len(records))}
    if set(records) != names or not all(data.startswith(b'ad24-local 1\n') for data in records.values()):
        raise ValueError('incomplete work records')


def launch_panel(folder, source, preflight, expected, mode):
    """Reopen only the approved production inputs, never a used workspace or monitor command."""
    fixture = mode in ('--plan-build-rehearse', '--plan-session-rehearse')
    work = mode in ('--plan-session', '--plan-session-rehearse')
    build = fixture or (mode == ('--plan-session' if WORK else '--plan-build') and BUILD)
    operator = OPERATOR and mode == ('--plan-session' if WORK else '--plan-build' if BUILD else '--plan-operator')
    if not operator and not fixture and mode not in ('--plan-panel', '--plan-rehearse'):
        raise ValueError('missing explicit sign-in-only request')
    head = verified_harness(expected)
    tree = git('rev-parse', head + '^{tree}')
    equal = guest.require_equal
    pin = 'f1e6050f6eda0c201f5292cebf8829b7528eac65d9d1b6b2c35d87b6c4e9f70e'
    raw = (preflight / 'plan-preflight.json').read_bytes()
    equal(guest.digest(raw), pin, 'approved production preflight')
    proof = json.loads(raw)
    receipt = proof['receipt']
    target = preflight.parents[1]
    prior = target / 'runs' / proof['run']
    sdk = folder / 'sdk.img'
    shutil.copyfile(target / 'sdk/sdk.img', sdk)
    session = Session(folder, source, receipt['approved_stage'], sdk)
    apps = {n: (source / n).read_bytes() for n in ('Agent.ELF', 'Wasi.ELF', 'Build.ELF')}
    with patch.object(guest.shell, 'DISK', session.disk):
        equal(installed(apps, materials()), session.stage['drive'], 'clean platform inventory')
    author = (preflight / 'Agent.ELF').read_bytes()
    equal(guest.digest(author), proof['files']['Author.ELF'], 'production Author')
    # Recheck the separate real compiler run without importing its disk into this boot.
    equal(run_kernel.sha256(prior / 'serial.log'), proof['serial'], 'build trace')
    equal(run_kernel.sha256(preflight / 'session.img'), receipt['final'], 'build disk')
    files = guest.workspace(preflight / 'session.img', documents=tuple(n.encode() for n in DOCS))
    built = build_binding(files, session.stage, proof['run'], 1)
    equal(built, {k: receipt[k] for k in built}, 'local build')
    marker = f"proc 1: session {receipt['session']} attempt 1"
    LockedPlan().verify_sample(receipt['session'], (prior / 'serial.log').read_text(encoding='ascii'), marker, files)

    network = operator or fixture or mode == '--plan-rehearse'
    sequence = uuid.uuid4().hex if network else ''
    identity = uuid.uuid4().hex if network else ''
    panel, inputs, harness = panel_build(folder, tree, sequence, identity, build=build, fixture=fixture, work=work)
    if network:
        inputs['prior_author'] = guest.digest(author)
        author = (folder / 'Author.ELF').read_bytes()
        inputs['routed_author'] = guest.digest(author)
        inputs['route_probe'] = run_kernel.sha256(folder / 'Routes.ELF')
    launch = f'/Modern/Panel.ELF {len(author)} {zlib.crc32(author):08x}\n/Modern/Author.ELF\n'
    contents = {'Panel.ELF': panel, 'Author.ELF': author, 'Run.TXT': launch.encode()}
    esp = folder / 'esp'
    (esp / 'EFI/BOOT').mkdir(parents=True)
    kernel = esp / 'EFI/BOOT/BOOTX64.EFI'
    kernel_run, kernel_digest = prior, proof['kernel']
    if network:
        kernel_run = target / 'runs/20261221-010420-38364-0'
        kernel_digest = 'd02babed4adfeac09b7325908c5a300625105198a1e73a0afd4de5d6cb0fbb09'
    shutil.copyfile(kernel_run / 'esp/EFI/BOOT/BOOTX64.EFI', kernel)
    equal(run_kernel.sha256(kernel), kernel_digest, 'pinned kernel')
    (esp / 'Fonts').mkdir()
    for name, digest in [('Mono.TTF', '0b56dd3bc08c73f6969ba8414be2efb26ed205161f3f5f064022d2ef03d9dd7d'),
                         ('Sans.TTF', '07d66536d3dde64ad0825837c6745a733db9e729f8afa0b78a2b099503854825')]:
        path = esp / 'Fonts' / name
        shutil.copyfile(prior / 'esp/Fonts' / name, path)
        equal(run_kernel.sha256(path), digest, name)
    (esp / 'Profile.TXT').write_bytes(b'modern\n')
    image = esp / 'TempleOS.IMG'
    image.write_bytes(guest.scripted_volume(contents))
    guest.validate_image(image, contents)
    shutil.copyfile(run_kernel.VARS_TEMPLATE, folder / 'vars.fd')
    serial = folder / 'serial.log'
    cmd = [os.path.join(run_kernel.QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', '-accel', 'whpx',
           '-cpu', 'host', '-nic', 'none', '-display', 'sdl', '-name', 'AD24 Eve',
           '-monitor', 'stdio', '-no-reboot',
           '-drive', 'file=session.img,format=raw,if=none,id=nv0',
           '-drive', 'file=sdk.img,format=raw,if=none,id=sdk,readonly=on',
           '-device', 'nvme,serial=ad24plan,id=nvme0,drive=nv0', '-device', 'nvme-ns,drive=sdk,bus=nvme0,nsid=2',
           '-drive', f'if=pflash,format=raw,readonly=on,file={run_kernel.CODE}',
           '-drive', 'if=pflash,format=raw,file=vars.fd', '-drive', 'format=raw,file=fat:rw:esp',
           '-serial', 'file:serial.log', '-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']
    frame = folder / 'panel.ppm'
    with closing(run_kernel.Slot()), ExitStack() as stack:
        relay = None
        if network:
            inputs['route_controls'] = route_controls(folder, cmd)
            server = (work_provider if work else synthetic_provider)(stack, identity) if fixture else None
            targets = None if operator else dict.fromkeys(PLAN_ROUTES)
            if fixture:
                targets = dict.fromkeys(PLAN_ROUTES, server.listener.getsockname())
            devices, relay = stack.enter_context(plan_forwarding(targets, identity, folder=folder, fixture=server,
                                                                 work=work))
            cmd.extend(devices)
        if build:
            record_attempt(folder, head, relay, serial, False)
        vm = stack.enter_context(subprocess.Popen(cmd, cwd=folder, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL))
        try:
            close_panel(vm, serial, frame, relay, sequence, operator)
        finally:
            forced = vm.poll() is None
            if forced:
                vm.kill()
                vm.wait()
            if build:
                try:
                    records, relay.retained = export_records(folder, session.disk)
                except (ValueError, KeyError, OSError, struct.error) as error:
                    records = {}
                    print('Source and work records unavailable:', type(error).__name__, flush=True)
                record_attempt(folder, head, relay, serial, forced)
            if forced:
                if relay is not None and relay.owner is None and sys.exc_info()[0] is not None:
                    raise
                raise ValueError('forced panel teardown; revocation unconfirmed')
    log, serial_digest = final_panel_snapshot(serial, relay, vm.returncode, operator)
    if build and relay.outcome() != 'ready-revoked':
        relay.check_registration(guest.registration(session.disk))
        write_attempt(folder, head, relay, serial_digest, False, final=True)
        reason = relay.author_failure or relay.outcome()
        if relay.build_failed:
            reason = 'the local build failed; see records/main.rs'
        # An expected ending with a complete receipt, not a harness error.
        raise SystemExit(f'No driver: {reason}. Sign-out confirmed. Outcome {relay.outcome()} in {folder / "attempt.json"}')
    expected_events = [SDK_MOUNT, 'proc 1 start: image 0', START_EVENT + '1',
                       'app install: Author version 1', 'proc 2 start: an installed app', START_EVENT + '2',
                       'proc 1: agent AD24 build-only Local', LockedPlan.project, LockedPlan.lock]
    outcome = dict(operator_outcome=relay.outcome()) if operator else {}
    local = materials()
    if build:
        if fixture:
            provider = server.fixture
            turns = len(provider.work.expected) if work else 1
            equal((server.failed, server.used, provider.exchanges, provider.renewals, provider.turns, provider.revokes),
                  (False, True, 1, int(work), turns, 1), 'synthetic sign-in, source requests and revoke')
            equal(relay.requests, turns, 'relayed source requests')
            provider.check_artifacts(folder)
        equal((relay.requests if not work else 1, relay.built, relay.outcome()), (1, True, 'ready-revoked'), 'approved build')
        equal((relay.author_failure, relay.relay_failure), (None, None), 'successful build diagnostics')
        local = guest.workspace(session.disk, documents=tuple(n.encode() for n in DOCS))
        built = build_binding(local, session.stage, folder.name, 1)
        if fixture:
            LockedPlan().verify_outputs(identity, local)
        equal(local['Build.REC'].splitlines()[4:5], [LockedPlan.flags], 'local compiler and linker')
        equal([s for s in log.splitlines() if s.startswith('proc 2: source sha256 ')],
              ['proc 2: source sha256 ' + built['sources']['main.rs']], 'accepted source')
        size = len(local['App.ELF'])
        if work:
            # WorkTranscript checked every process. The disk checks above bind the last build.
            finished = [s for s in log.splitlines() if re.match(r'proc [0-9]+: build built: ', s)]
            if not finished or not finished[-1].endswith(f': Local/App.ELF {size} bytes; ready to review installation'):
                raise ValueError('missing last local build')
            document = records.pop('main.rs')
            equal(document, local['main.rs'], 'exported source')
            check_records(records)
            outcome.update(records=guest.hashes(records), renewals=relay.renewals,
                           last_build=relay.retained['last_build'])
        else:
            expected_events.extend(['proc 3 start: an installed app', START_EVENT + '3', 'proc 3 exit 0',
                                    'proc 4 start: an installed app', START_EVENT + '4', 'proc 4: ' + guest.LOCATION,
                                    'proc 5 start: an installed app', START_EVENT + '5',
                                    'proc 5: wasirt: rustc: exit 0', 'proc 5: wasirt: wild: exit 0', 'proc 5 exit 0',
                                    f"proc 4: build built: Local/App.ELF {size} bytes; ready to review installation",
                                    'proc 4 exit 0'])
        outcome.update(binding=built, attempt=identity, synthetic=fixture, model=PLAN_MODEL,
                       approved=not fixture, source_requests=relay.requests, final=run_kernel.sha256(session.disk))
    if not work:
        check_processes(log, expected_events + ['proc 2 exit 0', 'proc 1 exit 0'], all_agent=True)
    guest.validate_image(image, contents)
    equal(run_kernel.sha256(sdk), receipt['sdk'], 'read-only SDK')
    equal(run_kernel.sha256(source / 'disk.img'), receipt['initial'], 'preserved stage')
    with patch.object(guest.shell, 'DISK', session.disk):
        inventory = installed(apps, local, author, relay=relay if operator or fixture else None,
                              records=records if work else ())
    save(folder, mode[2:], dict(**outcome, run=folder.name, preflight=pin, stage=receipt['approved_stage'],
                                   inputs=inputs, frame=run_kernel.sha256(frame),
                                   sdk=receipt['sdk'], kernel=kernel_digest, files=guest.hashes(contents),
                                   image=run_kernel.sha256(image), qemu=cmd,
                                   serial=serial_digest,
                                   inventory=inventory, build=built['artifacts'], initial=receipt['initial']),
         snapshot=(head, harness))
    recorded = json.loads((folder / (mode[2:] + '.json')).read_bytes())
    equal(recorded['kernel'], run_kernel.sha256(kernel), 'archived panel kernel')
    if operator and recorded['operator_outcome'] != 'ready-revoked':
        raise ValueError('operator outcome ' + recorded['operator_outcome'])
    if build:
        write_attempt(folder, head, relay, serial_digest, False, final=True)


def main():
    for key in list(os.environ):
        if key.startswith('KERNEL_') or key in ('TOS_QEMU_ARGS', 'CARGO_TARGET_DIR'):
            del os.environ[key]
    if sys.argv[1:2] == ['--plan-session'] and not WORK:
        raise SystemExit('expected --plan-session STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-work-session')
    if sys.argv[1:2] == ['--plan-build'] and not BUILD:
        raise SystemExit('expected --plan-build STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-one-local-build')
    if sys.argv[1:2] == ['--plan-operator'] and not OPERATOR:
        raise SystemExit('expected --plan-operator STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-sign-in-only')
    if sys.argv[1:2] == ['--candidate'] and not CANDIDATE:
        raise SystemExit('expected --candidate STAGE_DIR BUILD_DIR RECEIPT_SHA256 REVIEWED_HEAD '
                         '--authorize-candidate-trial')
    if OPERATOR:
        verified_harness(sys.argv[4])
    OUT.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=OUT))
    print(folder, flush=True)
    if CANDIDATE:
        candidate_trial(folder, Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve(), sys.argv[4])
    elif PANEL:
        launch_panel(folder, Path(sys.argv[2]).resolve(), Path(sys.argv[3]).resolve(), sys.argv[4], sys.argv[1])
    elif ONCE:
        sender = operator_sender(Path(sys.argv[4]).resolve())
        exercise_provider(folder, Path(sys.argv[2]), sys.argv[3], sender=sender)
    elif PROVIDER or PLAN:
        exercise_provider(folder, Path(sys.argv[2]), sys.argv[3])
    elif SESSION:
        exercise_session(folder, Path(sys.argv[2]), sys.argv[3])
    elif BASELINE:
        baseline(folder)
    elif sys.argv[1:] in ([], ['--host']):
        host(folder)
        if not sys.argv[1:]:
            for name in ('absent', 'noiommu', 'reference'):
                trial(folder, name)
    else:
        raise SystemExit('usage: test_ad24_trial.py [--baseline | --host | --session STAGE_DIR APPROVED_SHA256 | '
                         '(--plan-panel|--plan-rehearse) STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD | '
                         '--plan-preflight STAGE_DIR APPROVED_SHA256 | '
                         '--plan-mock STAGE_DIR APPROVED_SHA256 | '
                         '--provider-mock STAGE_DIR APPROVED_SHA256 [REVIEWED_HEAD] | '
                         '--provider-once STAGE_DIR APPROVED_SHA256 NEW_REVIEW_DIR REVIEWED_HEAD | '
                         '--plan-session-rehearse STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD | '
                         '--plan-session STAGE_DIR PREFLIGHT_DIR REVIEWED_HEAD --authorize-work-session | '
                         '--candidate STAGE_DIR BUILD_DIR RECEIPT_SHA256 REVIEWED_HEAD --authorize-candidate-trial]')


if __name__ == '__main__':
    main()
