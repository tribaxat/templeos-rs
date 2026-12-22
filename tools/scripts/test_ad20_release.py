"""I120 (#543): drive the installed release desktop against the scripted model only.

The stages partial, retained, launch and restart are branches: each starts from a copy of the fresh or the
created disk and nothing later reads its disk. With TOS_KERNEL_JOBS=2 a full run boots them one after another
beside the main chain, each as its own process of this script (`branch NAME`) with its disk, variant images,
logs and evidence in target/ad20release/NAME/, against the main process's model server (GT4,
docs/Gate-Speed-Plan.md). With one job, or when a stage is resumed, every stage runs in this process in order."""
import hashlib
import json
import math
import os
from pathlib import Path
import queue
import re
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_product as ad  # noqa: E402
import verification  # noqa: E402

ROOT = Path(ad.ROOT)
OUT = ROOT / 'target/ad20release'
DISK = 'target/ad20release/disk.img'
SDK = 'target/sdk/sdk.img'
NET = dict(KERNEL_NVME='qemu', KERNEL_NET='qemu', TOS_RELEASE='1')
W, key, panel, P = ad.W, ad.ui.key, ad.ui.AGENT_BUTTON, ad.P
close = key('ctrl-q') + W('sup AgentPanel exit 0')
done = W('panel view Status done')
confirm = lambda p: W('panel confirm? ' + p) + '\x01y'
launch_yes = lambda app: W('panel launch? ' + app) + '\x01y' + W('panel launch confirmed')
new = lambda p: panel + 'new ' + p + '\n' + W(P + 'work waiting no task yet')
quit_vm = '\x01' + ad.ui.mon('quit')
BROKEN = 'Build the sample App.'
REFUSE = 'Ask before installing.'
CHECK = 'Run Find needle.'
STAGE = 'Stage the next Find build.'
INSTALL = 'Install the staged build.'
DENY = 'Try to launch Find here.'
# Each branch stage, the disk it starts from and its function's name.
BRANCHES = {'partial': ('fresh', 'partial'), 'retained': ('fresh', 'retained'),
            'launch': ('create', 'launches'), 'restart': ('create', 'approvals')}
SHARED = ('K.efi', 'Slot.IMG', 'Inst.MAN', 'Inst.SIG', 'Select.efi', 'port.txt', 'Publish.efi', 'Publish.MAN')


def script(req):
    msgs = req['messages']
    i, prompt = max(((i, l) for i, m in enumerate(msgs) if m['role'] == 'user'
                     for l in m['content'].splitlines()
                     if l in (BROKEN, REFUSE, CHECK, STAGE, INSTALL, DENY, ad.ad25.PROMPT, *ad.NAMES)), default=(-1, ''))
    step = sum(m['role'] == 'assistant' for m in msgs[i:])
    if prompt == ad.ad25.PROMPT:
        return ad.ad25.script(dict(req, messages=msgs[i:]))
    if prompt == BROKEN:
        src = (ROOT / 'tools/fixtures/ad25/broken.rs').read_text()
        steps = ['@tool patch main.rs new\n@with\n' + src.rstrip() + '\n@end',
                 '@tool build App 1\n@end', '@tool install\n@end', 'Run the sample now.']
    elif prompt == STAGE:
        steps = ['@tool build Find 2\n@end', 'Staged.']
    elif prompt == INSTALL:
        steps = ['@tool install\n@end', 'Finished.']
    elif prompt == DENY:
        steps = ['@tool launch Find needle\n@end', 'Finished.']
    elif prompt == REFUSE:
        steps = ['@tool install\n@end', '@tool install\n@end', 'Stopped.']
    elif prompt == CHECK:
        steps = ['@tool run Find needle\n@end', 'Checked.']
    elif prompt == ad.CREATE:
        steps = ad.scripts(req)[prompt]
        steps.insert(1, '@tool patch notes.txt new\n@with\nNotes of the Find workspace.\nthe needle is here\n@end')
    else:
        return ad.script(req)
    return (steps[step] if step < len(steps) else 'Stopped.'), f'{prompt} {step}'


def prepare(srv):
    tree = os.environ.get('TOS_TREE', str(ROOT / 'extracted/TempleOS'))
    with tempfile.TemporaryDirectory() as tmp:
        overlay = ad.mkimage.session_overlay(tmp, test_root=True)
        image = ad.mkimage.build_image([tree, str(ROOT / 'patches'), overlay])
        (OUT / 'Slot.IMG').write_bytes(image)
    publication_kernel()   # before the release build, which then leaves the plain kernel in target/ for every boot
    subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                   env=dict(os.environ, **NET), cwd=ROOT, check=True)
    kernel = (ROOT / 'target/x86_64-unknown-uefi/release/kernel.efi').read_bytes()
    (OUT / 'K.efi').write_bytes(kernel)
    if kernel == (OUT / 'Publish.efi').read_bytes():
        raise SystemExit('the release build left the publication test kernel in place')
    cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad.ad15.MODEL}\n'
    os.environ['TOS_RELEASE'] = '1'
    ad.setup('-accel whpx -cpu host', cfg, install_profile=b'modern\n')
    with open(DISK, 'rb') as disk:
        esp = ad.ci.parts_ok(disk, os.path.getsize(DISK) // ad.ci.BLK)[0][1]
        find = ad.ci.fat_read(disk, esp)
        installed = find([b'EFI        ', b'BOOT       ', b'BOOTX64 EFI'])
        if (installed != Path('target/x86_64-unknown-uefi/release/select.efi').read_bytes()
                or find([b'PROFILE TXT']).strip() != b'modern'):
            raise SystemExit('wrong installed release selector or profile')
        (OUT / 'Select.efi').write_bytes(installed)
    (OUT / 'port.txt').write_text(str(srv.ports['agent']), newline='\n')
    ad.ad19.copy(ROOT / DISK, OUT / 'fresh.img')


def boot(stage, keys, timeout=450, image=None, kernel='K.efi'):
    os.environ.update(NET)
    os.environ['TOS_QEMU_ARGS'] = ad.QEMU + ad.DRIVE.format(sdk=SDK).replace('drive=nv0', 'drive=nv0,bootindex=0')
    before = ad.smoke_runs()
    log = ad.run_kernel.run(timeout=timeout, keys=keys, ready=('proc 1: ready session', 1),
                            esp=False)
    (OUT / (stage + '.log')).write_bytes(log.encode('latin-1'))
    run, = ad.smoke_runs() - before
    manifest = json.loads((run / 'run.json').read_text(encoding='utf-8'))
    (OUT / (stage + '.json')).write_bytes((run / 'run.json').read_bytes())
    result = manifest['result']
    print(stage, run.name, result)
    # The selector runs the slot's kernel. run.json's other EFI build is not booted.
    with open(DISK, 'rb') as disk:
        slot, reason = ad.ci.verify_slot(disk, ad.ci.SLOT_A if keys else ad.ci.SLOT_B)
    if (not slot or slot['kernel_sha'] != ad.sha(OUT / kernel)
            or slot['image_sha'] != ad.sha(image or OUT / ('Slot.IMG' if keys else 'Bad.IMG'))):
        raise SystemExit(f'unexpected slot contents: {reason}')
    if (manifest['build']['profile'] != 'release' or any('fat:rw' in a for a in manifest['qemu']['args'])
            or "select: the selector's own disk has the layout" not in log
            or any(manifest['build']['env'][k] != v for k, v in NET.items())
            or result['timed_out'] or result['serial_sha256'] != hashlib.sha256(log.encode('latin-1')).hexdigest()
            or manifest['build']['env']['KERNEL_NET_CASE'] or ad.model_server.KEY in log or '@TOS-EVENT' in log):
        raise SystemExit('invalid release evidence')
    if not keys and (result['qemu_exit'] != 1 or not log.rstrip().endswith('halted')):
        raise SystemExit('missing candidate halt')
    if keys and (not result['keys_typed'] or result['qemu_exit'] != 0 or 'proc 1: ready session' not in log):
        raise SystemExit('desktop input failed')
    with (OUT / 'evidence.txt').open('a', newline='\n') as f:
        print(stage, run.name, result['serial_sha256'], slot['image_sha'], slot['kernel_sha'], file=f)
    return log


def variant(cfg):
    """Swap the selected system image on a private copy, leaving drive C intact."""
    tree = os.environ.get('TOS_TREE', str(ROOT / 'extracted/TempleOS'))
    with tempfile.TemporaryDirectory() as tmp:
        over = ad.mkimage.session_overlay(tmp, [cfg], test_root=True)
        image = ad.mkimage.build_image([tree, str(ROOT / 'patches'), over])
    path = OUT / (cfg + '.IMG')
    path.write_bytes(image)
    man = path.with_suffix('.MAN')
    man.write_bytes(ad.ci.manifest((OUT / 'K.efi').read_bytes(), image))
    ad.ad19.write_slot('a', ad.path('K.efi'), str(path), str(man), ad.path('Inst.SIG'))
    return path


def snapshot():
    with tempfile.TemporaryDirectory() as tmp:
        ad.app_export.extract(DISK, tmp)
        base = Path(tmp) / 'Modern'
        files = {p.relative_to(base).as_posix(): ad.sha(p) for p in base.rglob('*') if p.is_file()
                 and (p.is_relative_to(base / 'Apps') or p.is_relative_to(base / 'History')
                      or p.is_relative_to(base / 'Files' / 'Large')
                      or p.name in ('Agent.CFG', 'Find.XFILE', 'Build.REC', 'App.TXT', 'App.ELF'))}
        # Agent session files can change on refusal. Only bind the compiler's inputs.
        record = base / 'Files/Find/Build.REC'
        if record.is_file():
            _, _, sources, _ = ad.app_export.record(record.read_bytes())
            for name in sources:
                if not ad.app_export.name_ok(name) or not (record.parent / name).is_file():
                    raise SystemExit(f'invalid or missing Find source: {name}')
                files[f'Files/Find/{name}'] = ad.sha(record.parent / name)
        return files


def retained():
    ad.ad19.copy(OUT / 'fresh.img', DISK)
    old = variant('session_legacy')
    boot('legacy', panel + close + quit_vm, image=old)
    before = snapshot()
    if 'Apps/Agent/App.ELF' not in before:
        raise SystemExit('missing older installed Agent')
    ad.ad19.write_slot('a', ad.path('K.efi'), ad.path('Slot.IMG'), ad.path('Inst.MAN'), ad.path('Inst.SIG'))
    log = boot('retained', new('Other') + DENY + '\n' + launch_yes('Find') + W(P + 'result 1 failed') + close + quit_vm)
    if 'sup launch refused: workspace mismatch' not in log or before != snapshot():
        raise SystemExit('retained Agent was overwritten or bypassed the image protocol')
    plain = variant('session_plain')
    log = boot('plain', launcher('Agent') + launcher('AgentPanel') + 'Other\n'
               + '\x05proc 3: panel start Other\n' + key('ctrl-q') + '\x05proc 3 exit 0\n' + quit_vm, image=plain)
    if 'sup started AgentPanel' in log or 'app install:' in log or before != snapshot():
        raise SystemExit('non-product launch used the privileged route')


def partial():
    ad.ad19.copy(OUT / 'fresh.img', DISK)
    image = variant('session_partial')
    first = boot('partial', key('alt-p') + key('left') + key('ret') + W('sup partial provisioning')
                 + ad.ui.mon('quit'), image=image)
    before = snapshot()
    if ('sup large workspace ready' not in first or 'Apps/AgentPanel/App.ELF' not in before
            or 'Files/Agent.CFG' not in before or sum(k.startswith('Files/Large/') for k in before) != 120
            or 'Apps/Agent/App.ELF' not in before or any(k.startswith(('Apps/build/', 'Apps/wasi/')) for k in before)):
        raise SystemExit('interrupted disk is not partially provisioned')
    ad.ad19.write_slot('a', ad.path('K.efi'), ad.path('Slot.IMG'), ad.path('Inst.MAN'), ad.path('Inst.SIG'))
    log = boot('partial-reboot', panel + 'Large\n' + W('panel start Large') + W(P + 'work waiting no task yet')
               + close + quit_vm)
    after = snapshot()
    if (not before.items() <= after.items() or any(f'app install: {n} version' in log for n in ('Agent', 'AgentPanel'))
            or any(log.count(f'app install: {s}') != 1 for s in ('wasi version 2', 'build version 1'))):
        raise SystemExit('provisioning retry changed existing state or missed a package')


def launches():
    # A fresh copy with the current packaged pair, not the legacy Agent of retained().
    ad.ad19.copy(OUT / 'create.img', DISK)
    before = snapshot()
    plain = variant('session_plain')
    keys = (launcher('AgentPanel') + 'Find\n\x05proc 2: panel agent agent resume Find\n'
            + DENY + '\n\x05proc 2: panel agent agent result 10 success\n'
            + key('ctrl-q') + '\x05proc 2 exit 0\n' + quit_vm)
    log = boot('plain-current', keys, image=plain)
    if ('proc 2: panel agent agent | ready: ' not in log or 'agent launch?' in log
            or 'sup started AgentPanel' in log or snapshot() != before):
        raise SystemExit('current installed panel and Agent did not complete an ordinary launch')
    for case, answer, status in [('no', 'n', 'refused'), ('cancel', key('ctrl-c'), 'cancelled'),
                                 ('expiry', '\x01' * 5 + 'y', 'deadline')]:
        ad.ad19.copy(OUT / 'create.img', DISK)
        keys = ad.RESUME + DENY + '\n' + W('panel launch? Find') + '\x01' + answer
        log = boot('launch-' + case, keys + W(P + 'result 10 ' + status) + close + quit_vm)
        if 'proc 4 start:' in log or 'panel launch confirmed' in log:
            raise SystemExit(f'unapproved launch: {case}')

    if not (OUT / 'Publish.efi').is_file():   # a stage resumed in a directory older than prepare()'s build
        publication_kernel()
    ad.ad19.copy(OUT / 'create.img', DISK)
    publication_slot()
    keys = ad.RESUME + DENY + '\n' + launch_yes('Find') + W(P + 'result 10 refused') + close + quit_vm
    log = boot('mapped-expiry', keys, kernel='Publish.efi')
    counts = re.findall(r'^modern counts (?:session|idle): free frames (\d+) heap \d+ files 0 handles 0 channels 0 queued 0',
                        log, re.M)
    if ('test: launch valid through mapping' not in log or 'proc launch expired after mapping' not in log
            or 'proc 4 start:' in log or len(counts) != 2 or counts[0] != counts[1]):
        raise SystemExit('expired staged launch published a child or leaked resources')


def publication_kernel():
    """Only this explicitly built kernel simulates time advancing after mapping and an I/O failure after
    header flush. The normal slot image is unchanged. It is built once, in prepare(), while nothing boots:
    the build replaces target/'s release kernel, which a boot in another process would otherwise rebuild
    between this build and the read."""
    subprocess.run([ad.run_kernel.cargo(), 'rustc', '-p', 'kernel', '--release', '--target',
                    'x86_64-unknown-uefi', '--', '--cfg', 'x4_publication_test'],
                   env=dict(os.environ, **NET), cwd=ROOT, check=True)
    fault = (ROOT / 'target/x86_64-unknown-uefi/release/kernel.efi').read_bytes()
    (OUT / 'Publish.efi').write_bytes(fault)
    (OUT / 'Publish.MAN').write_bytes(ad.ci.manifest(fault, (OUT / 'Slot.IMG').read_bytes()))


def publication_slot():
    ad.ad19.write_slot('a', ad.path('Publish.efi'), ad.path('Slot.IMG'), ad.path('Publish.MAN'), ad.path('Inst.SIG'))


def approvals():
    # All cases start from the same actual version 2 build. The positive control
    # installs those bytes and checks that export cannot replace version 1.
    ad.ad19.copy(OUT / 'create.img', DISK)
    log = boot('stage', ad.RESUME + STAGE + '\n' + W(P + 'result 10 success') + W(P + 'work waiting') + close + quit_vm)
    if 'build built: Find/App.ELF' not in log:
        raise SystemExit('missing valid staged build')
    before = snapshot()
    build = {path.removeprefix('Files/Find/'): digest for path, digest in before.items()
             if path.startswith('Files/Find/')}
    if not {'App.ELF', 'App.TXT', 'Build.REC', 'main.rs', 'tos.rs'} <= build.keys():
        raise SystemExit('incomplete staged Find build or missing recorded inputs')
    staged = OUT / 'staged.img'
    ad.ad19.copy(DISK, staged)
    ask = ad.RESUME + INSTALL + '\n'
    question = ask + W('panel confirm? Find') + '\x01'
    for case, answer, result in [('decline', 'n', 'refused'), ('cancel', key('ctrl-c'), 'cancelled'),
                                  ('expire', '\x01y', 'failed'), ('commit-expiry', 'y', 'failed'),
                                  ('mismatch', 'y', 'failed')]:
        ad.ad19.copy(staged, DISK)
        image = variant('session_short_approval') if case == 'expire' else None
        if case == 'commit-expiry':
            image = variant('session_commit_expiry')
        if case == 'mismatch':
            image = variant('session_record_mismatch')
        log = boot(case, question + answer + W(P + 'result 11 ' + result) + close + quit_vm, image=image)
        if (snapshot() != before or 'app install: Find' in log
                or case == 'mismatch' and ('panel confirmed Find' not in log
                                          or 'app install refused: staged record differs from approval' not in log)
                or case == 'expire' and ('panel confirmed Find' not in log or 'sup install expired' not in log)
                or case == 'commit-expiry' and 'app install expired before journal header' not in log):
            raise SystemExit(f'{case}: refusal failed or staged build, sources, installation or history changed')

    ad.ad19.copy(staged, DISK)
    path = variant('session_disconnect')
    keys = (ask + '\x05proc 4: ready session\n\x01'
            + panel.replace('proc 1:', 'proc 4:') + close.replace('proc 1:', 'proc 4:') + quit_vm)
    log = boot('restart', keys, image=path)
    if (snapshot() != before or 'sup install ' in log or 'modern: session supervisor restarted as proc 4' not in log
            or 'proc 3 cancelled' not in log or 'proc 2 exit 1' not in log
            or 'win counts idle: windows 0 pixels 0' not in log
            or not re.search(r'modern counts idle: .* files 0 handles 0 channels 0 queued 0', log)):
        raise SystemExit('panel disconnect did not release the old workspace')
    ad.ad19.copy(staged, DISK)
    log = boot('approve', question + 'y' + W(P + 'result 11 success') + close + panel
               + 'export Find\n' + W('panel export refused: Find.XFILE already exists') + close + quit_vm)
    after = snapshot()
    source = hashlib.sha256(b'source 1\nproject Find\nimage project\nrevision 2\n').hexdigest()
    if ('app install: Find version 2' not in log or before['Files/Find.XFILE'] != after['Files/Find.XFILE']
            or before['Apps/Find/Source.TXT'] == after['Apps/Find/Source.TXT']
            or after['Apps/Find/Source.TXT'] != source):
        raise SystemExit('approval did not advance the revision or changed the previous export')
    for name, digest in build.items():
        if after.get(f'History/Find/2/{name}') != digest:
            raise SystemExit(f'Find checkpoint differs from staged {name}')
        if name in ('App.ELF', 'App.TXT', 'Build.REC') and after.get(f'Apps/Find/{name}') != digest:
            raise SystemExit(f'Find installation differs from staged {name}')

    ad.ad19.copy(staged, DISK)
    publication_slot()
    log = boot('pending', question + 'y' + W(P + 'work incomplete install recovery pending') + close + quit_vm,
               kernel='Publish.efi')
    if ('test: install home write failed after header flush' not in log or 'sup install -12' not in log
            or 'result 11 failed' in log or 'result 11 success' in log):
        raise SystemExit('uncertain publication was not reported to the user')
    ad.ad19.write_slot('a', ad.path('K.efi'), ad.path('Slot.IMG'), ad.path('Inst.MAN'), ad.path('Inst.SIG'))
    log = boot('replayed', launcher('Find') + quit_vm)
    if not re.search(r'journal: .*replayed [1-9]\d* blocks', log) or snapshot() != after:
        raise SystemExit('recovered package and checkpoint differ from the successful install')


def trial():
    # A signed, digest-valid release trial without a desktop fails before confirmation.
    # Both tries use the release kernel, no debug fault switch.
    tree = os.environ.get('TOS_TREE', str(ROOT / 'extracted/TempleOS'))
    (OUT / 'Bad.IMG').write_bytes(ad.mkimage.build_image([tree, str(ROOT / 'patches')]))
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(ad.SIGN + ['init', '--dir', tmp], check=True, stdout=subprocess.DEVNULL)
        subprocess.run(ad.SIGN + ['sign', ad.path('K.efi'), ad.path('Bad.IMG'), 'missing-session',
                                   ad.path('Bad'), '--dir', tmp], check=True, stdout=subprocess.DEVNULL)
    ad.ad19.tool('write-slot', DISK, 'b', ad.path('K.efi'), ad.path('Bad.IMG'), ad.path('Bad.MAN'), ad.path('Bad.SIG'))
    _, nxt, _ = ad.ad19.state()
    ad.ad19.tool('write-record', DISK, str(nxt), 'trial=1', 'tries=2', 'stamp_b=slot')
    for n in (1, 2):
        log = boot(f'update-{n}', None, 120)
        if 'select: starting slot B as a trial' not in log or 'Session.ELF is missing' not in log:
            raise SystemExit('trial did not fail at the missing session')


def launcher(name):
    """Types the name into the drawer, whose whole match comes first, and launches it (GUI19)."""
    return key('alt-spc') + name + key('ret') + W('launch ' + name) + '\x01'


def judge(stage, log, *, historical_refusal=False):
    lines = [l.removeprefix('proc 1: ') for l in log.splitlines()]
    bad = []
    retry = [] if historical_refusal else [P + 'work waiting request refused', P + 'request retry']
    wants = {
        'refusal': ['panel previous failed', 'panel source restore failed',
                    P + 'exchange 1 ', P + 'tool 1 install ', P + 'install? Check 1 ',
                    'panel confirm? Check', 'panel refused Check', P + 'result 1 refused',
                    *retry, P + 'exchange 2 ', P + 'tool 2 install ', P + 'install? Check 2 ',
                    'panel confirm? Check', 'panel cancel', P + 'result 2 cancelled', P + 'work cancelled'],
        'create': [P + 'tool 4 build Find 1 location local', 'panel confirmed Find', 'sup install 0',
                   P + 'result 6 success', P + '| notes.txt:2: the needle is here', P + 'tool 9 launch Find needle',
                   P + 'result 9 success', 'panel view Status done', 'shell launch Find', 'launch Find',
                   'panel exported Find.XFILE'],
        'reboot': ['launch Find', P + 'resume Find: 9 invocations', 'app install: Find version 2',
                   P + 'result 14 failed', P + '| ' + ad.DIAG, 'panel version 1 active; restored Find revision 1',
                   P + '| notes.txt:2: the needle is here'],
        'fault': ['app install: App version 1', 'shell launch App', P + 'tool 4 log App',
                  P + '| App was installed from project Fix, this workspace', P + 'tool 10 build App 2 location local',
                  'app install: App version 2', P + 'result 12 success', P + '| ready: "the square of 7 is 49"',
                  'panel view Status done'],
        'offline': [P + 'work incomplete model error', 'shell launch Find', 'launch Find', P + 'resume Find',
                    'app install: Find version 3', P + 'tool 22 launch Find needle', P + 'result 22 success',
                    'panel view Status done'],
    }
    ad.ui.ordered(bad, lines, ['select: starting slot A', 'modern: session supervisor /Modern/Session.ELF',
                               *wants[stage], 'sup AgentPanel exit 0'])
    counts = [re.sub(r' heap \d+', '', l.split(': ', 1)[1]) for l in lines
              if l.startswith(('modern counts session:', 'modern counts idle:'))]
    if (len(counts) < 2 or len(set(counts)) != 1 or not counts[-1].endswith('files 0 handles 0 channels 0 queued 0')
            or lines.count('win counts idle: windows 0 pixels 0') != len(counts) - 1):
        bad.append(f'resource counts {counts}')
    if any(s in log for s in ('location remote', 'RBuild', 'halted', 'fault 0x', 'sup rejected')):
        bad.append('unexpected build host, halt or request')
    for app in ('Agent', 'AgentPanel', 'wasi', 'build'):
        if log.count(f'app install: {app} version ') != int(stage == 'refusal'):
            bad.append(f'unexpected provisioning count for {app}')
    if stage == 'refusal':
        # The fixture provisions four packages, starts the panel and runs Agent
        # as its sole installed child. Check the entire boot, including teardown.
        installs = [s for s in lines if s.startswith('app install:')]
        expected = [f'app install: {name} version {v}' for name, v in (('Agent', 1), ('AgentPanel', 1), ('wasi', 2), ('build', 1))]
        if sorted(installs) != sorted(expected) or 'sup install ' in log:
            bad.append('unexpected install')
        launches = [s for s in lines if s.startswith(('shell launch ', 'sup started ', 'sup launch ',
                                                     'launch ', 'app launch:'))]
        # Compare kernel events before stripping the supervisor prefix. Frame
        # counts vary between builds, but the process and image sequence is fixed.
        starts = [s.partition(',')[0] for s in log.splitlines() if re.match(r'proc \d+ start:', s)]
        if starts != ['proc 1 start: image 0', 'proc 2 start: image 2', 'proc 3 start: an installed app']:
            bad.append(f'unexpected refusal process starts: {starts}')
        if (launches != ['shell launch AgentPanel', 'sup started AgentPanel']
                or 'panel confirmed Check' in lines or 'panel launch confirmed' in lines):
            bad.append('unexpected launch or approval')
        confirmations = [s for s in lines if s.startswith('panel confirm?')]
        if (confirmations != ['panel confirm? Check'] * 2
                or sum(s.startswith(P + 'exchange ') for s in lines) != 2
                or sum(s.startswith(P + 'tool ') for s in lines) != 2
                or sum(s.startswith(P + 'request retry') for s in lines) != int(not historical_refusal)):
            bad.append('unexpected confirmation, exchange or retry')
        samples = [int(m[1]) for line in lines if (m := re.fullmatch(r'panel session state 1 ms (\d+)', line))]
        if len(samples) != 2 or not 0 <= samples[1] - samples[0] < 50:
            bad.append(f'expected a blocked session across two idle seconds, got {samples}')
    if stage == 'fault':
        r, _, valid = ad.ad19.state()
        if not all(valid) or (r['active'], r['failed'], r['reason']) != (0, 1, 2):
            bad.append(f'wrong rollback {r}')
        if not any(l.startswith(P + '| #') and ' fault App: proc ' in l and ' fault 14 ' in l for l in lines):
            bad.append('missing fault record')
    if bad:
        raise SystemExit(bad)


def x3_seed(port, service, mode):
    """Provision the installed adapter and profiles outside the measured release boot."""
    build = ad.ad15.build_server
    cfg = (f'model 10.0.2.2 {port} tls.test {ad.ad15.MODEL}\n'
           f'build {build.SERVICE} 10.0.2.2 {service.ports[mode]} tls.test {service.key_hex} '
           f'{service.tool} {build.TARGET}\n')
    tree = os.environ.get('TOS_TREE', str(ROOT / 'extracted/TempleOS'))
    image = OUT / 'seed.img'
    with tempfile.TemporaryDirectory() as tmp:
        elf = (OUT / 'RBuild.ELF').read_bytes()
        (Path(tmp) / 'App.ELF').write_bytes(elf)
        (Path(tmp) / 'App.TXT').write_text(ad.ad15.manifest('RBuild', elf), newline='\n')
        (Path(tmp) / 'Agent.CFG').write_text(cfg, newline='\n')
        image.write_bytes(ad.mkimage.build_image([tree, str(ROOT / 'patches'), tmp]))
    test = OUT / 'Seed.HC'
    test.write_text('U8 *s;I64 z,n=0;\nDirMk("C:/Modern/Apps");DirMk("C:/Modern/Apps/RBuild");\n'
                    + ''.join(f's=FileRead("B:/{name}",&z);n+=FileWrite("C:/Modern/{dest}/{name}",s,z)>0;\n'
                              for name, dest in [('App.ELF', 'Apps/RBuild'), ('App.TXT', 'Apps/RBuild'),
                                                 ('Agent.CFG', 'Files')])
                    + '"seed=%d\\n",n;\n', newline='\n')
    log = ad.ad15.ad14m.boot({'KERNEL_NVME': 'qemu'}, '-accel whpx -cpu host' + ad.ad15.DRIVE,
                             timeout=180, test=str(test), image=str(image))
    if 'seed=3' not in log:
        raise SystemExit('X3 adapter or profile seed failed')


X3_SHA = '14f282e4e680efa96e67e42584cb3f2c8cc31764ad8095c94b4937881f988d25'


def x3_down(log, port):
    lines = log.splitlines()
    endpoint = f'proc 1: {P}exchange 1 inference remote model {ad.ad15.MODEL} at tls.test:{port}'
    bad = []
    ad.ui.ordered(bad, lines, ['select: starting slot A', 'modern: session supervisor /Modern/Session.ELF',
                               'proc 1: panel start Down', endpoint,
                               'proc 1: ' + P + 'work incomplete model error Transport(', 'proc 1: sup AgentPanel exit 0'])
    # ordered() matches prefixes. Require the whole port, and no second attempt elsewhere.
    if bad or [l for l in lines if l.startswith('proc 1: ' + P + 'exchange ')] != [endpoint]:
        raise SystemExit(f'Down: expected only {endpoint} before transport failure; {bad}')


def x3_staged(project):
    """Follow only Modern/Files/<project>. A full drive C export would copy Model.KEY."""
    rs = ad.app_export.redsea_extract
    with open(DISK, 'rb') as disk:
        blocks = os.fstat(disk.fileno()).st_size // rs.BLK
        _, data, last = ad.ci.parts_ok(disk, blocks)[4]

        def read(cluster, size):
            if not (data <= cluster <= last and 0 < size <= min(4 << 20, (last + 1 - cluster) * rs.BLK)):
                raise SystemExit(f'{project}: invalid RedSea extent')
            disk.seek(cluster * rs.BLK)
            return disk.read(size)

        def children(attr, cluster, size):
            if not attr & rs.ATTR_DIR or size < 128 or size % 64:
                raise SystemExit(f'{project}: invalid RedSea directory')
            directory = read(cluster, size)
            entries = {}
            for flags, raw, start, length in struct.iter_unpack('<H38sqq8x', directory[128:]):
                key = raw.split(b'\0', 1)[0].decode('latin-1')
                if not key:
                    break
                if flags & rs.ATTR_DELETED:
                    continue
                if key in entries:
                    raise SystemExit(f'{project}: duplicate directory entry')
                entries[key] = flags, start, length
            return entries

        root, = struct.unpack_from('<q', read(data, rs.BLK), 24)
        size, = struct.unpack_from('<q', read(root, 64), 48)
        entries = children(rs.ATTR_DIR, root, size)
        for name in ('Modern', 'Files', project):
            if name not in entries:
                raise SystemExit(f'{project}: missing {name} directory')
            entries = children(*entries[name])
        staged = {}
        for name in ('App.ELF', 'App.TXT'):
            if name in entries:
                flags, start, length = entries[name]
                if flags & rs.ATTR_DIR:
                    raise SystemExit(f'{project}: {name} is a directory')
                staged[name] = read(start, length)
        return staged


def x3_outputs(case, jobs, staged):
    if case == 'Refused':
        if jobs or staged:
            raise SystemExit('Refused: unexpected job or staged output')
        return
    if set(jobs) != {'job-1'} or jobs['job-1']['mode'] != 'good' or jobs['job-1']['state'] != 'succeeded':
        raise SystemExit('Switch: expected one successful trusted job')
    if set(staged) != {'App.ELF', 'App.TXT'} or staged != jobs['job-1']['out']:
        raise SystemExit('Switch: staged files differ from trusted job')
    elf = staged['App.ELF']
    if len(elf) != 2184 or hashlib.sha256(elf).hexdigest() != X3_SHA:
        raise SystemExit('Switch: unexpected fixture ELF size or digest')


class X3Drain:
    """Only the accepting thread can acknowledge an empty backlog after the cutoff."""
    def __init__(self, modes):
        self.cutoff = threading.Event()
        self.empty = {mode: threading.Event() for mode in modes}

    def after_poll(self, mode, listener):
        if not self.cutoff.is_set() or self.empty[mode].is_set():
            return
        if not select.select([listener], [], [], 0)[0]:
            self.empty[mode].set()

    def wait(self, fixture, deadline):
        for mode, ack in self.empty.items():
            if not ack.wait(max(0, deadline - time.monotonic())):
                raise SystemExit(f'Down: timed out draining {fixture}/{mode} TCP accepts')


class X3Listener:
    """Let the model server acknowledge the cutoff even when idle in accept()."""
    def __init__(self, listener, mode, drain, accepts):
        self.listener, self.mode = listener, mode
        self.drain, self.accepts = drain, accepts

    def accept(self):
        while not self.drain.cutoff.is_set():
            if select.select([self.listener], [], [], 0.1)[0]:
                break
        self.drain.after_poll(self.mode, self.listener)
        conn, addr = self.listener.accept()
        self.accepts.put(self.mode)
        return conn, addr


def x3_pending_control():
    """Queue a connection before the cutoff, with no accept loop running yet."""
    drain = X3Drain(['pending'])
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen()
        listener.settimeout(5)
        accepts = queue.Queue()
        monitored = X3Listener(listener, 'pending', drain, accepts)
        with socket.create_connection(listener.getsockname(), timeout=5):
            drain.cutoff.set()
            conn, _ = monitored.accept()
            conn.close()
            if drain.empty['pending'].is_set() or accepts.qsize() != 1:
                raise SystemExit('pending TCP connection missed or acknowledged too early')
            drain.after_poll('pending', listener)
            drain.wait('control', time.monotonic() + 5)
    print('pending control: acknowledged only after accepting the queued connection')


class X3Model(ad.model_server.Server):
    def __init__(self, script):
        self.accepts = queue.Queue()
        self.drain = X3Drain([*ad.model_server.MODES, 'agent'])
        super().__init__(script=script)

    def serve(self, listener, mode):
        super().serve(X3Listener(listener, mode, self.drain, self.accepts), mode)


def x3_accept_control(model, builder, builds):
    """Hold each connection open without starting TLS. Closing can log a handshake failure."""
    for fixture, accepts, mode in [(model, model.accepts, 'agent'), (builder, builds, 'good')]:
        events = len(fixture.log)
        while not accepts.empty():
            accepts.get_nowait()
        with socket.create_connection(('127.0.0.1', fixture.ports[mode]), timeout=5):
            try:
                accepted = accepts.get(timeout=5)
            except queue.Empty:
                raise SystemExit(f'{mode}: missing TCP accept')
            if accepted != mode or not accepts.empty() or len(fixture.log) != events:
                raise SystemExit(f'{mode}: expected one TCP accept and no protocol event')
            print(f'accept control {mode}: 1 TCP accept, 0 protocol events')


def x3():
    """One TCP slot. The model must release it to the builder and get it back."""
    x3_pending_control()
    builds = queue.Queue()
    builder_drain = X3Drain(ad.ad15.build_server.MODES)
    service = ad.ad15.build_server.Service(on_accept=builds.put, after_poll=builder_drain.after_poll)
    source = ('#![no_std]\n#![no_main]\n#[panic_handler]\n'
              'fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }\n'
              '#[unsafe(no_mangle)]\npub extern "C" fn _start() -> ! { loop {} }')

    def respond(req):
        step = sum(m['role'] == 'assistant' for m in req['messages'])
        replies = ['Ready.'] if case == 'Control' else [
            '@tool patch main.rs new\n@with\n' + source + '\n@end', '@tool build App 1\n@end', 'Reviewed.']
        return replies[step], f'{case} {step}'

    srv = X3Model(script=respond)
    prepare(srv)
    ad.ad15.build_apps()
    port = srv.ports['agent']
    with (OUT / 'evidence.txt').open('w', newline='\n') as f:
        print(ad.git('rev-parse', 'HEAD'), ad.git('status', '--porcelain', '--untracked-files=no'), file=f)
        for name in ('Select.efi', 'K.efi', 'Slot.IMG', 'RBuild.ELF'):
            print(name, ad.sha(OUT / name), file=f)
    with socket.socket() as down:
        down.bind(('127.0.0.1', 0))
        reserved = down.getsockname()[1]
        x3_seed(reserved, service, 'good')
        log = boot('Down', new('Down') + 'Build App.\n' + W(P + 'work incomplete model error') + close + quit_vm, 150)
        x3_down(log, reserved)
        deadline = time.monotonic() + 5
        srv.drain.cutoff.set()
        builder_drain.cutoff.set()
        srv.drain.wait('model', deadline)
        builder_drain.wait('builder', deadline)
        print('Down: all model and builder listeners acknowledged empty TCP backlogs')
        counts = srv.accepts.qsize(), builds.qsize()
        print(f'Down TCP accepts: model={counts[0]} builder={counts[1]}')
        if counts != (0, 0) or srv.log or service.log:
            raise SystemExit('unexpected fallback while model unavailable')
    for case, mode in [('Control', 'rogue'), ('Refused', 'rogue'), ('Switch', 'good')]:
        if case != 'Refused':
            x3_seed(port, service, mode)
        start, calls = len(srv.log), len(service.log)
        prompt = 'Say ready.' if case == 'Control' else 'Build App.'
        log = boot(case, new(case) + prompt + '\n' + W(P + 'work waiting the model waits') + close + quit_vm, 200)
        expected = [f'exchange 1 inference remote model {ad.ad15.MODEL} at tls.test:{port}']
        events = []
        if case != 'Control':
            expected += ['result 1 success', 'exchange 2 inference remote model',
                         'tool 2 build App 1 location remote fixture-builder',
                         f'| rbuild Build location: Remote - fixture-builder (https://tls.test:{service.ports[mode]}']
            if case == 'Refused':
                expected += ['| rbuild failed tls_identity:', 'result 2 failed']
                events = ['handshake failed']
            else:
                expected += [f'| rbuild verified: Switch/App.ELF 2184 bytes sha256 {X3_SHA};', 'result 2 success']
                events = ['submit job-1', 'built job-1', 'result job-1', 'artifact App.ELF', 'artifact App.TXT']
            expected += [f'exchange 3 inference remote model {ad.ad15.MODEL} at tls.test:{port}']
        bad = []
        ad.ui.ordered(bad, log.splitlines(), ['select: starting slot A', 'modern: session supervisor /Modern/Session.ELF',
                                             *['proc 1: ' + P + e for e in expected], 'proc 1: sup AgentPanel exit 0'])
        if srv.log[start:] != [('agent', f'served {case} {i}') for i in range(3 if events else 1)]:
            bad.append('wrong model exchanges')
        actual = service.log[calls:]
        if len(actual) != len(events) or any(m != mode or not e.startswith(w) for (m, e), w in zip(actual, events)):
            bad.append(f'unexpected builder events {actual}')
        if bad:
            raise SystemExit(bad)
        if case != 'Control':
            staged = x3_staged(case)
            x3_outputs(case, service.jobs, staged)
            with (OUT / 'evidence.txt').open('a', newline='\n') as f:
                print(case, 'staged', {n: (len(b), hashlib.sha256(b).hexdigest()) for n, b in staged.items()}, file=f)
        print(case, srv.log[start:], actual)
    x3_accept_control(srv, service, builds)
    print('test_ad20_release x3: ok')


# #627 (AD34.6): the installed loop with one live direct provider, no host service.
# The agent keeps the first 256 bytes of a task: every prompt stays below that.
L_CREATE = ('Write notes.txt with the line: the needle is here. Create app Find: Find TEXT prints each workspace '
            'line holding TEXT as file:line: text. Build, test, install, launch it with needle.')
L_FAULT = ('Repair drill: change main.rs so Find matches only at the start of a line. Build it. '
           'Do not test, install or launch.')
L_REPAIR = ('Find misses the needle in notes.txt. Run it, diagnose why, fix main.rs to match anywhere in a line, '
            'rebuild, test, install and launch it with needle.')
L_OFFLINE = ('Append the line: offline check to notes.txt. Then run Find offline. Then report its output. '
             'One tool per reply. Do not install.')
L_PING = 'Reply with the single word pong. Use no tool.'
assert all(len(p) < 256 for p in (L_CREATE, L_FAULT, L_REPAIR, L_OFFLINE, L_PING))
HOSTS = {'anthropic': 'api.anthropic.com', 'openai': 'api.openai.com'}
# USD per million input and output tokens. Anthropic: claude-api skill table (cached 2026-11-03),
# claude-sonnet-5-5. OpenAI: gpt-4.1-mini, the user's choice (2026-12-18), as the provider's pricing page listed it
# that day; unverified against a bill. Change it with the model.
PRICES = {'anthropic': (2.0, 10.0), 'openai': (0.40, 1.60)}
PRICES['dry'] = PRICES['anthropic']
# Stop before an estimated worst case passes it (user, 2026-12-19). The hard cap is 5 USD at the provider; the
# estimate over-counts (about 2x on the carried transcript).
STOP_USD = 5.0
TOKENS = 4096       # Agent.CFG `tokens`: max_tokens of every request, thinking included
FIRST = 24 << 10    # bytes of a task's first request: instructions, tools and prompt (dry run: under 3 KiB)
CUT = 240           # the panel truncates a relayed line to 256 bytes: a line this long counts as OUTPUT_MAX
OUTPUT_MAX = 16 << 10
CAP, CAPS = 25, {'ping': 3, 'ppick': 3}   # exchanges a stage may announce before the watcher stops QEMU
SEEN = []           # dry run: the size of each request the fixture served, for the estimator check
LINK = 'ad13net'
EXCH = re.compile(r'^proc 1: panel agent agent exchange \d+ inference ', re.M)
FIXTURES = {'model_server', 'claude_bridge', 'codex_bridge', 'build_server', 'bridge_profile', 'https_server',
            'update_server'}


def service_pattern(scripts=None):
    """Host processes of this project that could answer for a provider: the bridges, fixtures and
    builders, every script of tools/scripts that imports one of them (transitively, this test too: only
    its own process tree is excluded, by pid), run as a file, with -m or imported by -c, and proxies."""
    deps = {}
    for p in (scripts or ROOT / 'tools/scripts').glob('*.py'):
        text = p.read_text(encoding='utf-8', errors='replace')
        deps[p.stem] = set(re.findall(r'^\s*(?:import|from)\s+(\w+)', text, re.M))
    names, grew = set(FIXTURES), True
    while grew:
        more = {n for n, d in deps.items() if d & names} - names
        names |= more
        grew = bool(more)
    forms = (rf'{re.escape(n)}\.py|-m\s*{re.escape(n)}\b|\b(?:import|from)\s+{re.escape(n)}\b' for n in sorted(names))
    return re.compile('|'.join(forms) + r'|mitm(?:proxy|dump|web)', re.I)


def flag(procs, pid, service):
    """The processes whose command line matches `service`, except `pid` and its ancestors."""
    parent = {p['ProcessId']: p['ParentProcessId'] for p in procs}
    mine = set()
    while pid in parent and pid not in mine:
        mine.add(pid)
        pid = parent[pid]
    return sorted(f"{p['ProcessId']} {p['Name']} " + service.search(p['CommandLine'] or '')[0] for p in procs
                  if p['ProcessId'] not in mine and service.search(p['CommandLine'] or ''))


def live_script(req):
    """The fixture model for the live prompts (dry run): the steps a model would take."""
    SEEN.append(len(json.dumps(req)))
    msgs = req['messages']
    prompts = (L_CREATE, L_FAULT, L_REPAIR, L_OFFLINE, L_PING)
    i, prompt = max(((i, l) for i, m in enumerate(msgs) if m['role'] == 'user'
                     for l in m['content'].splitlines() if l in prompts), default=(-1, ''))
    step = sum(m['role'] == 'assistant' for m in msgs[i:])
    v = ad.version(req)
    if prompt == L_CREATE:
        steps = ad.scripts(req)[ad.CREATE]
        steps.insert(1, '@tool patch notes.txt new\n@with\nthe needle is here\n@end')
    elif prompt == L_FAULT:
        steps = ['@tool read main.rs\n@end', f'@tool patch main.rs {v}\n{ad.MATCH}\n@with\n{ad.BAD}\n@end',
                 '@tool build Find 2\n@end', 'The fault is built, not installed.\n@done fault built']
    elif prompt == L_REPAIR:
        steps = ['@tool run Find needle\n@end', '@tool read main.rs\n@end',
                 f'Matching only at the start misses it.\n@tool patch main.rs {v}\n{ad.BAD}\n@with\n{ad.MATCH}\n@end',
                 '@tool build Find 3\n@end', '@tool install\n@end', '@tool test Find\n@end',
                 '@tool launch Find needle\n@end', 'Repaired.\n@done Find 3 repaired']
    elif prompt == L_OFFLINE:
        # By state, not by step: the cut can lose an exchange, and `continue` resumes after it.
        if 'notes.txt:2' in msgs[-1]['content']:
            return 'Done.\n@done offline checked', 'live offline done'
        if step == 0:
            return '@tool read notes.txt\n@end', 'live offline read'
        if any('offline check' in m['content'] for m in msgs[i + 1:]):
            return '@tool run Find offline\n@end', 'live offline run'
        return (f'@tool patch notes.txt {v}\nthe needle is here\n@with\nthe needle is here\noffline check\n@end',
                'live offline patch')
    elif prompt == L_PING:
        steps = ['pong']
    else:
        return 'Nothing is scripted for this task.', '?'
    return (steps[step] if step < len(steps) else 'Stopped.'), f'live {prompts.index(prompt)} {step}'


class Ledger:
    """Estimated worst-case spend per provider, from the serial log alone: TLS hides the reply's usage.
    Input: FIRST plus twice every agent line the panel relayed so far (the transcript the next request
    repeats), at 3 bytes a token; a truncated line counts as OUTPUT_MAX bytes. Output: the full TOKENS of
    every announced exchange. The totals persist in spend.json across invocations; only `live dry`
    resets its own entry. An estimate, not a bound: the provider's prepaid balance is the hard cap."""

    def __init__(self, provider, reset=False):
        self.provider, self.carry, self.stages = provider, 0, []
        self.path = OUT / 'spend.json'
        self.total = 0.0 if reset else self.load().get(provider, 0.0)
        if reset:
            self.save()

    def load(self):
        return json.loads(self.path.read_text()) if self.path.exists() else {}

    def save(self, value=None):
        """Atomically: a kill leaves the old or the new file. `value` is a running reservation."""
        data = self.load()
        data[self.provider] = round(self.total if value is None else value, 6)
        tmp = self.path.with_suffix('.tmp')
        with tmp.open('w', newline='\n') as f:
            f.write(json.dumps(data, sort_keys=True) + '\n')
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.path)

    def estimate(self, text, carry):
        rows, size = [], carry
        for line in text.splitlines():
            if line.startswith('proc 1: ' + P):
                if EXCH.match(line):
                    rows.append(((FIRST + 2 * size) // 3, TOKENS))
                size += len(line) if len(line.removeprefix('proc 1: ')) < CUT else OUTPUT_MAX
        return rows, size

    def usd(self, rows):
        pin, pout = PRICES[self.provider]
        return sum(i * pin + o * pout for i, o in rows) / 1e6

    def seed(self, texts):
        """A resumed run's carry: the transcript the earlier stages' logs leave for the next request, as
        a full run would have accumulated it. Their spend is already in spend.json."""
        for text in texts:
            _, self.carry = self.estimate(text, self.carry)
        return self

    def next_worst(self, text):
        rows, size = self.estimate(text, self.carry)
        return self.total + self.usd(rows + [((FIRST + 2 * size) // 3, TOKENS)])

    def admit(self, stage):
        """Refuses a stage whose first exchange could pass STOP_USD; otherwise reserves it on disk."""
        worst = self.next_worst('')
        if not (self.total >= 0 and math.isfinite(worst) and worst <= STOP_USD):
            raise SystemExit(f'{stage}: refused, {self.provider} estimated {worst:.4f} USD with one more exchange '
                             f'passes {STOP_USD}')
        self.save(worst)

    def close(self, stage, text):
        rows, self.carry = self.estimate(text, self.carry)
        self.total += self.usd(rows)
        self.stages.append((stage, rows))
        self.save()
        with (OUT / 'ledger.txt').open('a', newline='\n') as f:
            print(stage, self.provider, len(rows), 'exchanges, estimated worst case', f'{self.usd(rows):.4f}',
                  'USD, provider total', f'{self.total:.4f}', file=f)


def halt_qemu(stage, why):
    """Stops the running boot first, then records why: a failing write cannot keep QEMU running."""
    ad.run_kernel.STOP.set()
    with (OUT / 'ledger.txt').open('a', newline='\n') as f:
        print(stage, 'stopped:', why, file=f)


def guarded(ledger, stage, keys, timeout, image):
    """boot() with a watcher that stops QEMU before the next exchange could pass STOP_USD or the stage's
    exchange cap; any failure of the watcher stops QEMU too. The ledger closes even when the boot fails."""
    ledger.admit(stage)
    cap = CAPS.get(stage, CAP)
    before, halt = ad.smoke_runs(), threading.Event()

    def serial():
        run = next(iter(ad.smoke_runs() - before), None)
        return ad.run_kernel.read_log(run / 'serial.log') if run and (run / 'serial.log').exists() else ''

    stop = lambda why: halt_qemu(stage, why)  # noqa: E731

    def watch():
        try:
            while not halt.wait(1):
                text = serial()
                if len(EXCH.findall(text)) >= cap:
                    return stop(f'the stage cap of {cap} exchanges')
                worst = ledger.next_worst(text)
                if not worst <= STOP_USD:
                    return stop(f'the next exchange could pass {STOP_USD} USD')
                ledger.save(worst)   # the reservation survives a hard kill
        except Exception as e:  # noqa: BLE001 - fail closed
            stop(f'watcher failed: {type(e).__name__}')

    t = threading.Thread(target=watch, daemon=True)
    t.start()
    try:
        return boot(stage, keys, timeout, image=image)
    finally:
        halt.set()
        t.join()
        ledger.close(stage, serial())


def host_services(stage, base=None):
    """The host's processes and TCP listeners (IPv4 and IPv6). Returns the processes of this project's
    bridges, fixtures, builders or proxies, other than this test and its parents, and the listeners new
    since `base`, other than this process's own."""
    procs = json.loads(subprocess.run(
        ['powershell', '-NoProfile', '-Command', 'Get-CimInstance Win32_Process | '
         'Select-Object ProcessId,ParentProcessId,Name,CommandLine | ConvertTo-Json -Compress'],
        capture_output=True, text=True, check=True).stdout)
    names = {p['ProcessId']: p['Name'] for p in procs}
    hits = flag(procs, os.getpid(), service_pattern())
    listen = set()
    for proto in ('tcp', 'tcpv6'):
        for l in subprocess.run(['netstat', '-ano', '-p', proto], capture_output=True, text=True,
                                check=True).stdout.splitlines():
            f = l.split()
            if 'LISTENING' in f and f[-1].isdigit():
                listen.add((f[1], int(f[-1])))
    new = sorted((a, p, names.get(p, '?')) for a, p in listen - (listen if base is None else base)
                 if p != os.getpid())
    with (OUT / 'services.txt').open('a', newline='\n') as f:
        print(stage, 'project services:', hits or 'none', file=f)
        print(stage, 'new listeners:', new or 'none', file=f)
        if base is None:
            for a, p in sorted(listen):
                print(stage, 'listen', a, p, names.get(p, '?'), file=f)
            print(stage, 'processes:', ' '.join(sorted({n.lower() for n in names.values()})), file=f)
    return hits, new, listen


def judge_live(stage, log, host, model=None):
    """The outcome of each stage, whatever steps the model chose."""
    lines = [l.removeprefix('proc 1: ') for l in log.splitlines()]
    ex = [l for l in lines if re.match(P + r'exchange \d+ inference ', l)]
    out = '\n'.join(l for l in lines if l.startswith(P + '| '))
    tools = [(m[1], m[2]) for l in lines if (m := re.match(P + r'tool (\d+) (.*)', l))]
    status = {m[1]: m[2] for l in lines if (m := re.match(P + r'result (\d+) (\S+)', l))}
    ok = lambda what: any(t.startswith(what) and status.get(n) == 'success' for n, t in tools)  # noqa: E731
    has = lambda what: any(t.startswith(what) for _, t in tools)  # noqa: E731
    needle = re.search(r'notes\.txt:1: ?the needle is here', out)
    installed = any(l.startswith('app install: Find version') for l in lines)
    first = lambda *what: min((i for i, (_, t) in enumerate(tools) if t.startswith(what)), default=1 << 30)  # noqa: E731
    incomplete = any(l.startswith(P + 'work incomplete model error') for l in lines)
    # The chosen model reached the chosen provider: the agent announces both before each request.
    chosen = model is None or (len(ex) == 1 and re.fullmatch(
        P + rf'exchange \d+ inference remote model {re.escape(model)} at {re.escape(host)}:443', ex[0]))
    bad = [f'exchange away from {host}: {l}' for l in ex if not re.search(rf' at {re.escape(host)}:\d+$', l)]
    if any(s in log for s in ('location remote', 'RBuild')) or (host != 'tls.test' and '10.0.2.2:' in log):
        bad.append('remote build or host address')
    # A refused key's error can quote its last characters (OpenAI) and reaches the log through the panel.
    if REFUSAL.search(log):
        bad.append('the provider refused the key: the log may hold a key fragment, do not publish it')
    want = {
        'create': [ok('build Find'), ok('test Find'), installed, ok('launch Find'), needle],
        'fault': [has('patch main.rs'), has('build Find'), not installed, not has('launch'), not has('install')],
        # Diagnosis: Find ran or was tested before main.rs changed.
        'repair': [first('run Find', 'test Find') < first('patch main.rs'), ok('patch main.rs'), ok('build Find'),
                   ok('test Find'), installed, ok('launch Find'), needle],
        # The edit made before or around the cut survives once, and the retry finishes the task.
        'offline': [incomplete, re.search(r'notes\.txt:2: ?offline check', out), 'notes.txt:3' not in out,
                    not installed],
        'ping': [len(ex) == 1, chosen, any(re.fullmatch(P + r'say pong\.?', l, re.I) for l in lines)],
        'pcreate': [len(ex) == 1, incomplete],
        'ppick': [len(ex) == 1, chosen, incomplete],
        'reboot': [not ex, any(l.startswith(P + 'model unavailable: locked') for l in lines),
                   not any(l.startswith(P + 'native session ready') for l in lines)],
    }
    want['preboot'] = want['reboot']
    bad += [f'check {i}' for i, good in enumerate(want[stage]) if not good]
    with (OUT / 'evidence.txt').open('a', newline='\n') as f:
        print(stage, len(ex), 'exchanges to', host, '(post-hoc: from the announced host)', 'ok' if not bad else bad,
              file=f)
    if bad:
        raise SystemExit(f'{stage}: {bad}')


# Each provider's key forms; an Anthropic key never passes as an OpenAI key and the reverse.
KEY_FORMS = {'anthropic': re.compile(r'sk-ant-[A-Za-z0-9_-]+'),
             'openai': re.compile(r'sk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]+|sk-[A-Za-z0-9]+')}


def read_key(path, provider):
    """The key file's single line (a UTF-8 BOM and a final line feed are dropped): 40 to 512 characters
    of A-Z a-z 0-9 _ - in the provider's form. Anything else, a second line included, is refused without
    naming a byte, and a refused file is left as it is."""
    data = b''
    try:
        with open(path, 'rb') as f:
            data = f.read(601)
        text = data.removeprefix(b'\xef\xbb\xbf').decode('ascii').rstrip('\r\n')
    except (OSError, UnicodeError):
        text = ''
    if not (len(data) <= 600 and re.fullmatch(r'[A-Za-z0-9_-]{40,512}', text)
            and KEY_FORMS[provider].fullmatch(text)):
        raise SystemExit('key file invalid') from None
    return text


REFUSAL = re.compile(r'Incorrect API key|invalid_api_key|invalid x-api-key|authentication_error')


def scrubbed(secret, text):
    """`text` with the secret's last four characters masked in every provider refusal line and the line
    after it, where a wrapped refusal continues."""
    tail, lines = secret[-4:], text.split('\n')
    hit = [bool(REFUSAL.search(l)) for l in lines]
    return '\n'.join(l.replace(tail, '****') if hit[i] or (i and hit[i - 1]) else l for i, l in enumerate(lines))


def scrub(secret, paths):
    """Masks the tail in refusal lines of `paths` in place; a changed file no longer matches run.json's digest,
    which evidence.txt then records."""
    for path in paths:
        if path.is_file():
            text = path.read_bytes().decode('latin-1')
            new = scrubbed(secret, text)
            if new != text:
                path.write_bytes(new.encode('latin-1'))
                with (OUT / 'evidence.txt').open('a', newline='\n') as f:
                    print('scrubbed a key fragment from', path.name, file=f)


def wipe(path, secret):
    """Overwrites and removes the key file, only when it is a plain file that still holds `secret`: a
    symbolic link, or a file replaced during a long run, is left alone."""
    try:
        if os.path.islink(path):
            print('the key file is a symbolic link; not wiped, remove it by hand')
            return
        with open(path, 'rb') as f:
            held = f.read(601).removeprefix(b'\xef\xbb\xbf').rstrip(b'\r\n')
        if held != secret.encode():
            print('the key file changed during the run; not wiped, remove it by hand')
            return
        size = os.path.getsize(path)
        with open(path, 'r+b') as f:
            f.write(b'\0' * size)
            f.flush()
            os.fsync(f.fileno())
        os.remove(path)
    except OSError:
        print('could not wipe the key file; remove it by hand')


def probes(secret):
    """The secret as bytes, hex, UTF-16 and base64 (standard and URL-safe) at all three alignments."""
    import base64
    raw = secret.encode()
    found = {raw, raw.hex().encode(), raw.hex().upper().encode(), secret.encode('utf-16-le')}
    for k in range(3):
        part = raw[k:]
        whole = len(part) // 3 * 3   # only the characters that encode bytes of the secret alone
        for enc in (base64.b64encode, base64.urlsafe_b64encode):
            found.add(enc(part[:whole]))
    return found


def scan(secret, runs):
    """Every file this run wrote that holds a probe of the secret: OUT (logs, stage records, screen
    dumps, the installed drive C and its copies) and this process's run directories."""
    import mmap
    want = probes(secret)
    found = []
    for root in (OUT, *runs):
        for path in Path(root).rglob('*'):
            if path.is_file() and path.stat().st_size:
                with path.open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
                    if any(data.find(p) >= 0 for p in want):
                        found.append(path.name)
    return found


def live(argv):
    """`live dry`: the unbilled rehearsal: the fixture model with the test root for the loop, then the
    production image with a synthetic key, the link down and a reboot that must not restore it.
    `live anthropic KEYFILE` and `live openai KEYFILE MODEL`: the billed runs. KEYFILE's first line is
    read once, typed into Ctrl+K from memory, scanned for after every stage and wiped at the end, also on
    failure; a key file that is refused, or a run refused before reading it, leaves the file alone."""
    import secrets
    argv, resume = list(argv), None
    # --keep-key (user instruction, 2026-12-19): the key file stays after typing; every other key rule holds.
    keep = '--keep-key' in argv
    argv = [a for a in argv if a != '--keep-key']
    if argv[-2:-1] == ['--resume']:
        argv, resume = argv[:-2], argv[-1]
    mode = argv[0] if argv else ''
    if (mode not in ('dry', 'anthropic', 'openai') or len(argv) != {'dry': 1, 'anthropic': 2, 'openai': 3}[mode]
            or (resume and (mode == 'openai' or resume not in RESUME))):
        raise SystemExit('usage: test_ad20_release.py live dry [--resume repair] | live anthropic KEYFILE '
                         '[--keep-key] [--resume repair] | live openai KEYFILE MODEL [--keep-key]')
    if mode == 'openai' and PRICES['openai'][0] is None:
        raise SystemExit("set PRICES['openai'] from the provider's page for the chosen model first")
    if mode == 'openai' and not re.fullmatch(r'[a-z0-9][a-z0-9._:-]{0,63}', argv[2]):
        raise SystemExit('invalid model name')
    unlock = lambda pick='': (key('ctrl-k') + W(P + 'native locked ') + pick + '\n' + '\x06key\n'  # noqa: E731
                              + '\n' + W(P + 'native session ready') + key('esc'))
    # The product panel prints no note when a model is chosen. Ctrl+K after the sign-in would lock the
    # session again, so the exchange's announcement proves the choice (judge_live).
    pick = lambda model: '2' + model + '\n\x01'  # noqa: E731
    link = lambda on: ad.ui.mon(f'set_link {LINK} {"on" if on else "off"}') + '\x01'  # noqa: E731
    reopen = panel + 'Find\n' + W(P + 'resume Find')
    # After a reboot the agent's start and the resumed record report in either order.
    locked = panel + 'Find\n' + '\x05proc 1: ' + P + 'resume Find\x1fproc 1: ' + P + 'model unavailable: locked\n'
    reboot = locked + 'continue\n' + W(P + 'work incomplete model unavailable') + key('ctrl-k') \
        + W(P + 'native locked Anthropic') + key('esc') + close
    # A reopened workspace first shows its record's status: the task's end is the first `work` line after
    # the task's first exchange.
    end = W(P + 'exchange ') + W(P + 'work ')
    loop = lambda u, h: [  # noqa: E731
        ('create', new('Find') + u + L_CREATE + '\n' + confirm('Find') + launch_yes('Find') + W(P + 'work ')
         + '\x01' + ad.shot('live-created') + close, h, 2100),
        ('fault', reopen + u + L_FAULT + '\n' + end + close, h, 1200),
        ('repair', reopen + u + L_REPAIR + '\n' + confirm('Find') + launch_yes('Find') + W(P + 'work ')
         + '\x01' + ad.shot('live-repaired') + close, h, 2100),
        # The cut follows the second exchange's announcement: in flight or just after it, never before the first.
        ('offline', reopen + u + L_OFFLINE + '\n' + W(P + 'exchange ') + W(P + 'exchange ') + link(False)
         + W(P + 'work incomplete model error') + '\x01' + ad.shot('live-offline') + link(True)
         + 'continue\n' + end + close, h, 1200),
    ]
    runs_before = ad.smoke_runs()
    base = host_services(mode)
    if mode == 'dry':
        # Dry runs only record a running host service: the guest reaches the fixture alone.
        if base[0]:
            print('WARNING host services running (recorded in services.txt):', base[0])
        secret = 'sk-ant-dry-' + secrets.token_hex(24)
        ad.run_kernel.SECRETS['key'] = secret
        leaks = []
        try:
            if resume:
                # The stages before `resume` on a fresh fixture disk, then a resumed run from its last.img,
                # through the same check and stage filter as a billed resume.
                srv = ad.model_server.Server(script=live_script)
                cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad.ad15.MODEL}\ntokens {TOKENS}\n'
                fixture = loop('', 'tls.test')
                run_live(cfg, True, ad.model_server.KEY, [s for s in fixture if s[0] in RESUME[resume]],
                         Ledger('dry', reset=True), secret, runs_before)
                history = resume_check(resume, 'tls.test')
                stages = [s for s in fixture if s[0] not in RESUME[resume]]
                run_live('', True, '', [*stages, ('ping', reopen + L_PING + '\n' + end + close, 'tls.test', 600)],
                         Ledger('dry').seed(history), secret, runs_before, fresh=False)
            else:
                full_dry(secret, runs_before, loop, unlock, pick, link, reopen, end, reboot)
        finally:
            ad.run_kernel.SECRETS.clear()
            leaks = scan(secret, ad.smoke_runs() - runs_before)
            if leaks:
                print('synthetic key found in', leaks)
        if leaks:
            raise SystemExit(f'synthetic key found in {leaks}')
        print('test_ad20_release live dry' + (' --resume ' + resume if resume else '') + ': ok')
        return 0
    keyfile = Path(argv[1])
    # Each refusal before the key is read leaves the key file for the next attempt.
    if base[0]:
        raise SystemExit(f'host services running: {base[0]}')
    history = resume_check(resume, HOSTS[mode]) if resume else []
    secret = read_key(keyfile, mode)
    ad.run_kernel.SECRETS['key'] = secret
    ad.run_kernel.SECRETS_USED.discard('key')
    leaks = []
    try:
        if mode == 'openai':
            stages = [('ping', new('Ping') + unlock(pick(argv[2])) + L_PING + '\n' + end + close, HOSTS['openai'],
                       600, argv[2])]
        else:
            stages = [s for s in loop(unlock(), HOSTS['anthropic']) if not resume or s[0] not in RESUME[resume]]
            stages.append(('reboot', reboot, HOSTS['anthropic'], 600))
        cfg = f'model dns 443 {HOSTS["anthropic"]} claude-sonnet-5-5\ntokens {TOKENS}\n'
        run_live(cfg, False, '', stages, Ledger(mode).seed(history), secret, runs_before,
                 fresh=mode == 'anthropic' and not resume, services=base[2])
    finally:
        ad.run_kernel.SECRETS.clear()
        # Only a key that was typed is wiped: a run that failed before (a build, a missing disk) keeps the file.
        typed = 'key' in ad.run_kernel.SECRETS_USED
        if typed and keep:
            print('key file kept on user instruction')
        elif typed:
            wipe(keyfile, secret)
        leaks = scan(secret, ad.smoke_runs() - runs_before)
        with (OUT / 'evidence.txt').open('a', newline='\n') as f:
            print(' '.join([mode, *(['--resume', resume] if resume else []), 'key scan:',
                            'clean' if not leaks else f'{len(leaks)} files',
                            'key file kept on user instruction' if typed and keep else
                            'key file wiped' if typed else 'key never typed, key file kept']), file=f)
        if leaks:
            print('the key appears in', leaks, ': do not publish target/ad20live or target/runs')
    if leaks:
        raise SystemExit(f'the key appears in {leaks}: do not publish target/ad20live or target/runs')
    print(f'test_ad20_release live {mode}: ok; see ledger.txt, services.txt and evidence.txt')
    return 0


def full_dry(secret, runs_before, loop, unlock, pick, link, reopen, end, reboot):
    """The whole rehearsal: the fixture loop, the estimator check, then the production image with the
    synthetic key, the link down before the first exchange (Anthropic, then OpenAI chosen in the panel)
    and a reboot."""
    srv = ad.model_server.Server(script=live_script)
    cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad.ad15.MODEL}\ntokens {TOKENS}\n'
    ledger = Ledger('dry', reset=True)
    # The test-root agent reads its fixture Model.KEY and has no native slot: no Ctrl+K here.
    run_live(cfg, True, ad.model_server.KEY,
             [*loop('', 'tls.test'), ('ping', reopen + L_PING + '\n' + end + close, 'tls.test', 600)],
             ledger, secret, runs_before)
    est = iter([i for _, rows in ledger.stages for i, _ in rows])
    # Each served request has an estimate at least as large, in order; an exchange the cut
    # kept from the fixture has an estimate without a served request.
    matched = all(any(i >= s // 3 for i in est) for s in SEEN)
    if not matched or sum(len(r) for _, r in ledger.stages) - len(SEEN) not in (0, 1):
        raise SystemExit(f'estimator below the served requests: {SEEN} {ledger.stages}')
    with (OUT / 'ledger.txt').open('a', newline='\n') as f:
        print('dry served request tokens (bytes/3):', [s // 3 for s in SEEN], file=f)
    prod = [('pcreate', new('Find') + unlock() + link(False) + L_CREATE + '\n'
             + W(P + 'work incomplete model error') + link(True) + close, HOSTS['anthropic'], 600),
            ('ppick', new('Ping') + unlock(pick('gpt-dry-model')) + link(False) + L_PING + '\n'
             + W(P + 'work incomplete model error') + link(True) + close, HOSTS['openai'], 600,
             'gpt-dry-model'),
            ('preboot', reboot, HOSTS['anthropic'], 600)]
    run_live(f'model dns 443 {HOSTS["anthropic"]} claude-sonnet-5-5\ntokens {TOKENS}\n', False, '',
             prod, Ledger('dry'), secret, runs_before)


def run_live(cfg, test_root, credential, stages, ledger, secret, runs_before, *, fresh=True, services=None):
    if fresh:
        tree = os.environ.get('TOS_TREE', str(ROOT / 'extracted/TempleOS'))
        with tempfile.TemporaryDirectory() as tmp:
            # Production Agent and roots; only the panel's transcript reaches the serial log, for the key waits.
            overlay = ad.mkimage.session_overlay(tmp, test_root=test_root, trace=True)
            (OUT / 'Slot.IMG').write_bytes(ad.mkimage.build_image([tree, str(ROOT / 'patches'), overlay]))
        subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                       env=dict(os.environ, **NET), cwd=ROOT, check=True)
        (OUT / 'K.efi').write_bytes((ROOT / 'target/x86_64-unknown-uefi/release/kernel.efi').read_bytes())
        os.environ['TOS_RELEASE'] = '1'
        ad.setup('-accel whpx -cpu host', cfg, install_profile=b'modern\n', key=credential)
        ad.ad19.copy(ROOT / DISK, OUT / 'fresh.img')
        with (OUT / 'evidence.txt').open('a', newline='\n') as f:
            # untracked: only files git does not track differ, so the tracked sources are the revision's.
            state = ('dirty' if ad.git('status', '--porcelain', '--untracked-files=no')
                     else 'untracked' if ad.git('status', '--porcelain') else 'clean')
            print('revision', ad.git('rev-parse', 'HEAD'), state, file=f)
            print('Agent.CFG', repr(cfg), 'test root' if test_root else 'Mozilla roots',
                  'AgentPanel session_trace', file=f)
            for path in (ROOT / SDK, OUT / 'K.efi', OUT / 'Slot.IMG'):
                print(path.name, ad.sha(path), file=f)
    else:
        os.environ['TOS_RELEASE'] = '1'   # set here too: a resumed run inherits nothing from the first
        ad.ad19.copy(OUT / 'last.img', ROOT / DISK)
    for stage, keys, host, timeout, *model in stages:
        before = ad.smoke_runs()
        try:
            log = guarded(ledger, stage, keys + quit_vm, timeout, OUT / 'Slot.IMG')
        finally:
            scrub(secret, [OUT / (stage + '.log'), *(r / 'serial.log' for r in ad.smoke_runs() - before)])
        log = scrubbed(secret, log)
        for l in (l.removeprefix('proc 1: ') for l in log.splitlines()):
            if REFUSAL.search(l):
                print('  (a provider refusal: not printed)')
            elif (l.startswith(P) and ' | ' not in l) or l.startswith(('panel confirm', 'panel launch',
                                                                      'app install:', 'launch ', 'shell launch')):
                print(' ', l[:200])
        judge_live(stage, log, host, *model)
        leaks = scan(secret, ad.smoke_runs() - runs_before)
        if leaks:
            raise SystemExit(f'{stage}: the key appears in {leaks}')
        if services is not None:
            hits, new, _ = host_services(stage, services)
            if hits or new:
                raise SystemExit(f'{stage}: host service or new listener appeared: {hits} {new}')
        ad.ad19.copy(ROOT / DISK, OUT / 'last.img')
        with (OUT / 'evidence.txt').open('a', newline='\n') as f:
            print('saved last.img after', stage, ad.sha(OUT / 'last.img'), file=f)


RESUME = {'repair': ('create', 'fault')}   # a resumed stage and the stages its disk must come from


def resume_check(stage, host):
    """Refuses a resume unless OUT holds the disk the previous run saved after the stages before `stage`:
    evidence.txt's last run started at a revision this head descends from, judged each of them ok
    against `host`, judged no later stage ok, and (when it recorded one) saved last.img with this digest."""
    ev, last = OUT / 'evidence.txt', OUT / 'last.img'
    if stage not in RESUME:
        raise SystemExit(f'resume: no stage {stage!r}; only {sorted(RESUME)}')
    if not (ev.is_file() and last.is_file()):
        raise SystemExit('resume: no previous run in ' + OUT.name)
    text = ev.read_text(encoding='utf-8', errors='replace')
    revs = re.findall(r'^revision ([0-9a-f]{40}) (clean|untracked|dirty)$', text, re.M)
    if not revs or subprocess.run(['git', 'merge-base', '--is-ancestor', revs[-1][0], 'HEAD'], cwd=ROOT,
                                  capture_output=True).returncode:
        raise SystemExit('resume: the previous run is not from this head or an ancestor')
    # A dirty run's sources are not those of its revision: only the same head, itself dirty-checked, can resume it.
    if revs[-1][1] == 'dirty' and revs[-1][0] != ad.git('rev-parse', 'HEAD'):
        raise SystemExit('resume: the previous run was dirty and from another head')
    run = text[text.rindex('revision ' + revs[-1][0]):]
    ok = lambda s: re.search(rf'^{s} \d+ exchanges to {re.escape(host)} \(post-hoc: from the announced host\) ok$',  # noqa: E731
                             run, re.M)
    before = RESUME[stage]
    later = [s for s in ('repair', 'offline', 'ping', 'reboot') if ok(s)]
    if not all(ok(s) for s in before) or later:
        raise SystemExit(f'resume: the previous run judged {[s for s in before if ok(s)]} ok and later {later}')
    saved = re.findall(r'^saved last\.img after (\S+) ([0-9a-f]{64})$', run, re.M)
    if saved and saved[-1] != (before[-1], ad.sha(last)):
        raise SystemExit('resume: last.img is not the disk saved after ' + before[-1])
    # Without a recorded digest, the run must have judged nothing but the stages last.img came from.
    stages = re.findall(r'^\S+ \d+ exchanges to .*$', run, re.M)
    if not saved and any(not any(ok(s) and l == ok(s)[0] for s in before) for l in stages):
        raise SystemExit('resume: the previous run judged other stages; last.img may come from them')
    for name in ('K.efi', 'Slot.IMG'):
        recorded = re.findall(rf'^{re.escape(name)} ([0-9a-f]{{64}})$', run, re.M)
        if not recorded or not (OUT / name).is_file() or ad.sha(OUT / name) != recorded[-1]:
            raise SystemExit(f'resume: {name} differs from the one the previous run recorded')
    logs = [OUT / f'{s}.log' for s in before]
    if not all(p.is_file() for p in logs):
        raise SystemExit('resume: the previous stages\' logs are missing; the ledger cannot carry their history')
    return [p.read_bytes().decode('latin-1') for p in logs]


class Side:
    """The branch stages, each as its own process, beside the main chain: one at a time while the chain
    boots, and a second one in the main thread once the chain has ended, so two VMs run throughout."""
    ORDER = ('partial', 'retained', 'restart', 'launch')   # the longest of the two that wait for `create` first

    def __init__(self):
        self.created, self.stopped, self.error = threading.Event(), False, None
        self.todo, self.children, self.lock = list(self.ORDER), [], threading.Lock()
        self.thread = threading.Thread(target=self.guarded, daemon=True)
        self.thread.start()

    def guarded(self):
        try:
            self.work()
        except BaseException as e:   # raised in the main thread, by chain() at its next stage or by finish()
            self.error = e
            self.halt()

    def work(self):
        while True:
            with self.lock:
                if not self.todo or self.stopped:
                    return
                stage = self.todo.pop(0)
            if BRANCHES[stage][0] == 'create':
                self.created.wait()
            (OUT / stage).mkdir(exist_ok=True)
            with open(OUT / stage / 'branch.log', 'wb') as log:
                with self.lock:
                    if self.stopped:
                        return
                    child = subprocess.Popen([sys.executable, '-I', __file__, 'branch', stage], cwd=ROOT,
                                             stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
                    self.children.append(child)
                code = child.wait()
            print((OUT / stage / 'branch.log').read_text(encoding='utf-8', errors='replace'), end='', flush=True)
            if code and not self.stopped:
                raise SystemExit(f'branch {stage} failed with {code}: see target/ad20release/{stage}/')

    def halt(self):
        """No new branch starts and the running ones end, with their QEMU."""
        with self.lock:
            self.stopped = True
            children = list(self.children)
        self.created.set()
        for child in children:
            if child.poll() is None:
                if os.name == 'nt':
                    subprocess.run(['taskkill', '/T', '/F', '/PID', str(child.pid)], capture_output=True)
                else:
                    child.kill()

    def stop(self):
        """The main chain or a branch failed, or the run was interrupted: no branch outlives it."""
        self.halt()
        self.thread.join()

    def finish(self):
        """After the main chain: helps with the branches left, then adds their evidence, in stage order."""
        self.work()
        self.thread.join()
        if self.error:
            raise self.error
        with (OUT / 'evidence.txt').open('a', newline='\n') as f:
            for stage in BRANCHES:
                f.write((OUT / stage / 'evidence.txt').read_text())


def branch(stage):
    """One branch stage in its own directory: the shared kernels and images and its starting disk are copied
    in, so the stage's function runs as it does in the main process."""
    global OUT, DISK
    base, function = BRANCHES[stage]
    top = OUT
    OUT = top / stage
    DISK = f'target/ad20release/{stage}/disk.img'
    OUT.mkdir(exist_ok=True)
    for name in (*SHARED, base + '.img'):
        ad.ad19.copy(top / name, OUT / name)
    (OUT / 'evidence.txt').write_text('')
    os.environ['TOS_RELEASE'] = '1'   # as prepare() leaves it in the main process
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = DISK
    ad.DRIVE = ad.DRIVE.replace('target/ad20/disk.img', DISK)
    globals()[function]()
    (OUT / (base + '.img')).unlink()   # 512 MiB, and the main directory keeps it
    print(f'test_ad20_release: branch {stage} ok')


def main():
    global OUT, DISK
    os.chdir(ROOT)
    if sys.argv[1:2] == ['branch'] and len(sys.argv) == 3 and sys.argv[2] in BRANCHES:
        for k in (*NET, 'KERNEL_NET_CASE', 'KERNEL_TRACE', 'TOS_DEBUGKEY_TRACE', 'KERNEL_UPDATE_FAULT',
                  'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB', 'KERNEL_AD5',
                  'KERNEL_AHCI'):
            os.environ.pop(k, None)
        return branch(sys.argv[2])
    remote = sys.argv[1:] == ['x3']
    if remote:
        OUT = ROOT / 'target/ad20x3'
        DISK = 'target/ad20x3/disk.img'
    if sys.argv[1:2] == ['live']:
        # The rehearsal keeps its own directory: it never replaces a billed run's disks or ledger.
        name = 'ad20live-dry' if sys.argv[2:3] == ['dry'] else 'ad20live'
        OUT = ROOT / 'target' / name
        DISK = f'target/{name}/disk.img'
    if not Path(SDK).is_file():
        raise SystemExit('missing target/sdk/sdk.img (docs/AD17-SDK.md)')
    OUT.mkdir(parents=True, exist_ok=True)
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = DISK
    ad.ad15.DRIVE = ad.ad15.DRIVE.replace('target/ad20/disk.img', DISK)
    ad.DRIVE = ad.ad15.DRIVE if remote else ad.DRIVE.replace('target/ad20/disk.img', DISK)
    for k in (*NET, 'KERNEL_NET_CASE', 'KERNEL_TRACE', 'TOS_DEBUGKEY_TRACE', 'KERNEL_UPDATE_FAULT', 'KERNEL_NVME_FAULT',
              'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB', 'KERNEL_AD5', 'KERNEL_AHCI'):
        os.environ.pop(k, None)
    if remote:
        return x3()
    if sys.argv[1:2] == ['live']:
        return live(sys.argv[2:])
    resume = sys.argv[1] if len(sys.argv) > 1 else None
    jobs = verification.kernel_jobs()   # a bad TOS_KERNEL_JOBS is refused before the long builds
    srv = ad.model_server.Server(script=script, agent_port=int((OUT / 'port.txt').read_text()) if resume else 0)
    if not resume:
        prepare(srv)
        with (OUT / 'evidence.txt').open('w', newline='\n') as f:
            print(ad.git('rev-parse', 'HEAD'), ad.git('status', '--porcelain'), file=f)
            for path in (ROOT / SDK, OUT / 'Select.efi', OUT / 'K.efi', OUT / 'Slot.IMG'):
                print(path.name, ad.sha(path), file=f)
    stages = {
        'partial': None,
        'retained': None,
        'refusal': panel + '\x01' + key('ctrl-i') + W('panel session state') + '\x01'
                   + key('ctrl-i') + W('panel session state') + 'previous Missing\n' + W('panel previous failed')
                   + 'restore Missing\n' + W('panel source restore failed')
                   + 'new Check\n' + W(P + 'work waiting no task yet') + REFUSE + '\n' + W('panel confirm? Check') + '\x01n'
                   + W(P + 'result 1 refused') + W(P + 'work waiting request refused') + 'retry\n'
                   + W(P + 'request retry') + W('panel confirm? Check') + key('ctrl-c')
                   + W(P + 'work cancelled') + close,
        'create': new('Find') + ad.CREATE + '\n' + confirm('Find') + launch_yes('Find') + done + '\x01' + ad.shot('created')
                  + close + launcher('Find') + panel + 'new Find\n' + W('panel Create failed')
                  + 'export Find\n' + W('panel exported Find.XFILE') + close,
        'launch': None,
        'restart': None,
        'reboot': launcher('Find') + ad.RESUME + launcher('Find') + ad.FAIL + '\n'
                  + confirm('Find') + W(P + 'work waiting')
                  + close + panel + 'previous Find\n' + W('panel version 1 active; restored Find revision 1')
                  + 'Find\n' + W(P + 'resume Find') + CHECK + '\n' + W(P + '| notes.txt:2: the needle is here')
                  + W(P + 'work waiting') + close,
        'update': None,
        'fault': new('Fix') + BROKEN + '\n' + confirm('Fix') + W(P + 'work waiting') + close
                 + launcher('App') + panel + 'Fix\n' + W(P + 'resume Fix') + ad.ad25.PROMPT + '\n'
                 + confirm('Fix') + launch_yes('App') + done + '\x01' + ad.shot('repaired') + close,
        'offline': ad.RESUME + ad.OFFLINE + '\n' + W(P + 'work incomplete model error') + close
                   + launcher('Find') + ad.RESUME + 'continue\n' + confirm('Find') + launch_yes('Find') + done + close,
    }
    # The branches run beside the main chain only in a full run with a second job (TOS_KERNEL_JOBS=2).
    side = Side() if not resume and jobs > 1 else None
    try:
        chain(stages, resume, srv, side)
        if side:
            side.finish()
    except BaseException:
        if side:
            side.stop()
        raise
    print('test_ad20_release: ok')


def chain(stages, resume, srv, side):
    previous = 'fresh'
    for stage, keys in stages.items():
        if side and side.error:   # a failed branch ends the run at the next stage, not after the chain
            raise side.error
        if resume == stage:
            resume = None
        if not resume:
            if stage in BRANCHES:
                if not side:
                    globals()[BRANCHES[stage][1]]()
                continue
            ad.ad19.copy(OUT / (previous + '.img'), ROOT / DISK)
            if keys is None:
                trial()
            else:
                log = boot(stage, keys + quit_vm)
                judge(stage, log)
                if stage == 'offline' and not any(m == 'agent' and n.startswith('dropped offline 0')
                                                  for m, n in srv.log):
                    raise SystemExit('missing model disconnect')
            if stage == 'create':
                bad = ad.check_package(DISK)
                if bad:
                    raise SystemExit(bad)
            ad.ad19.copy(ROOT / DISK, OUT / (stage + '.img'))
            if stage == 'create' and side:
                side.created.set()
        if stage not in BRANCHES:
            previous = stage
    if resume:
        raise SystemExit('unknown stage')


if __name__ == '__main__':
    main()
