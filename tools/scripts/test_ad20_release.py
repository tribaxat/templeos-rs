"""I120 (#543): drive the installed release desktop against the scripted model only."""
import hashlib
import json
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
    subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                   env=dict(os.environ, **NET), cwd=ROOT, check=True)
    kernel = (ROOT / 'target/x86_64-unknown-uefi/release/kernel.efi').read_bytes()
    (OUT / 'K.efi').write_bytes(kernel)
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
    log = boot('plain', launcher(0, 'Agent') + launcher(1, 'AgentPanel') + 'Other\n'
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
            or any(log.count(f'app install: {n} version 1') != 1 for n in ('wasi', 'build'))):
        raise SystemExit('provisioning retry changed existing state or missed a package')


def launches():
    # A fresh copy with the current packaged pair, not the legacy Agent of retained().
    ad.ad19.copy(OUT / 'create.img', DISK)
    before = snapshot()
    plain = variant('session_plain')
    keys = (launcher(1, 'AgentPanel') + 'Find\n\x05proc 2: panel agent agent resume Find\n'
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

    # Only this explicitly built kernel simulates time advancing after mapping
    # and an I/O failure after header flush. The normal slot image is unchanged.
    subprocess.run([ad.run_kernel.cargo(), 'rustc', '-p', 'kernel', '--release', '--target',
                    'x86_64-unknown-uefi', '--', '--cfg', 'x4_publication_test'],
                   env=dict(os.environ, **NET), cwd=ROOT, check=True)
    fault = Path('target/x86_64-unknown-uefi/release/kernel.efi').read_bytes()
    (OUT / 'Publish.efi').write_bytes(fault)
    (OUT / 'Publish.MAN').write_bytes(ad.ci.manifest(fault, (OUT / 'Slot.IMG').read_bytes()))
    ad.ad19.copy(OUT / 'create.img', DISK)
    publication_slot()
    keys = ad.RESUME + DENY + '\n' + launch_yes('Find') + W(P + 'result 10 refused') + close + quit_vm
    log = boot('mapped-expiry', keys, kernel='Publish.efi')
    counts = re.findall(r'^modern counts (?:session|idle): free frames (\d+) heap \d+ files 0 handles 0 channels 0 queued 0',
                        log, re.M)
    if ('test: launch valid through mapping' not in log or 'proc launch expired after mapping' not in log
            or 'proc 4 start:' in log or len(counts) != 2 or counts[0] != counts[1]):
        raise SystemExit('expired staged launch published a child or leaked resources')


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
    log = boot('replayed', launcher(2, 'Find') + quit_vm)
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


def launcher(row, name):
    return key('alt-spc') + key('down') * row + key('ret') + W('launch ' + name) + '\x01'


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
        expected = [f'app install: {name} version 1' for name in ('Agent', 'AgentPanel', 'wasi', 'build')]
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
L_OFFLINE = 'Append the line: offline check to notes.txt, then run Find offline and report its output. Do not install.'
L_PING = 'Reply with the single word pong. Use no tool.'
assert all(len(p) < 256 for p in (L_CREATE, L_FAULT, L_REPAIR, L_OFFLINE, L_PING))
HOSTS = {'anthropic': 'api.anthropic.com', 'openai': 'api.openai.com'}
# USD per million input and output tokens. Anthropic: claude-api skill table (cached 2026-11-03),
# claude-sonnet-5-5. OpenAI: set from the provider's page before its turn (live run evidence).
PRICES = {'anthropic': (2.0, 10.0), 'openai': (None, None)}
STOP_USD = 4.0      # stop before an estimated worst case passes it; the fifth dollar is the reserve
TOKENS = 4096       # Agent.CFG `tokens`: max_tokens of every request, thinking included
FIRST = 24 << 10    # bound of the bytes of a task's first request: instructions, tools and prompt
SEEN = []           # dry run: the size of each request the fixture served, for the estimator check
LINK = 'ad13net'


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
        steps = ['@tool read notes.txt\n@end',
                 f'@tool patch notes.txt {v}\nthe needle is here\n@with\nthe needle is here\noffline check\n@end',
                 '@tool run Find offline\n@end', 'Done.\n@done offline checked']
    elif prompt == L_PING:
        steps = ['pong']
    else:
        with (OUT / 'unmatched.txt').open('a', newline='\n') as f:
            print(json.dumps([m['content'][-2000:] for m in msgs if m['role'] == 'user']), file=f)
        return 'Nothing is scripted for this task.', '?'
    return (steps[step] if step < len(steps) else 'Stopped.'), f'live {prompts.index(prompt)} {step}'


class Ledger:
    """Worst-case spend per provider from the serial log alone: TLS hides the reply's usage.
    Input: FIRST plus twice every agent line the panel relayed so far (the transcript the next
    request repeats), at 3 bytes a token. Output: the full TOKENS for every exchange."""

    def __init__(self, provider):
        self.provider, self.carry, self.rows, self.stages = provider, 0, [], []

    def estimate(self, text, carry):
        rows, size = [], carry
        for line in text.splitlines():
            if line.startswith('proc 1: ' + P):
                if re.match(r'proc 1: panel agent agent exchange \d+ inference ', line):
                    rows.append(((FIRST + 2 * size) // 3, TOKENS))
                size += len(line)
        return rows, size

    def usd(self, rows):
        pin, pout = PRICES[self.provider]
        return sum(i * pin + o * pout for i, o in rows) / 1e6

    def next_worst(self, text):
        rows, size = self.estimate(text, self.carry)
        return self.usd(self.rows + rows + [((FIRST + 2 * size) // 3, TOKENS)])

    def close(self, stage, text):
        rows, self.carry = self.estimate(text, self.carry)
        self.rows += rows
        self.stages.append((stage, rows))
        with (OUT / 'ledger.txt').open('a', newline='\n') as f:
            print(stage, self.provider, len(rows), 'exchanges, worst-case', f'{self.usd(rows):.4f}',
                  'USD, total', f'{self.usd(self.rows):.4f}', file=f)


def guarded(ledger, stage, keys, timeout, image):
    """boot() with a watcher that stops QEMU before the next exchange could pass STOP_USD."""
    before, halt = ad.smoke_runs(), threading.Event()

    def watch():
        while not halt.wait(1):
            new = ad.smoke_runs() - before
            log = next(iter(new), None)
            if log and (log / 'serial.log').exists():
                if ledger.next_worst(ad.run_kernel.read_log(log / 'serial.log')) > STOP_USD:
                    with (OUT / 'ledger.txt').open('a', newline='\n') as f:
                        print(stage, 'stopped: the next exchange could pass', STOP_USD, 'USD', file=f)
                    ad.run_kernel.STOP.set()
                    return

    t = threading.Thread(target=watch, daemon=True)
    t.start()
    try:
        return boot(stage, keys, timeout, image=image)
    finally:
        halt.set()
        t.join()


def host_services():
    """The host's listeners and processes: no bridge, fixture, proxy or build service may run."""
    ps = subprocess.run(['powershell', '-NoProfile', '-Command',
                         'Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId) $($_.Name) '
                         '$([bool]($_.CommandLine -match \'model_server|claude_bridge|codex_bridge|build_server|'
                         'bridge_profile|mitmproxy|proxy\'))" }'], capture_output=True, text=True, check=True).stdout
    listen = [l.split() for l in subprocess.run(['netstat', '-ano', '-p', 'tcp'], capture_output=True, text=True,
                                                check=True).stdout.splitlines() if 'LISTENING' in l]
    names = {f[0]: f[1] for f in (l.split(' ', 2) for l in ps.splitlines()) if len(f) == 3}
    hits = [l for l in ps.splitlines() if l.endswith(' True')]
    with (OUT / 'services.txt').open('w', newline='\n') as f:
        print('processes whose command line names a host service:', hits or 'none', file=f)
        for l in listen:
            print('listen', l[1], l[-1], names.get(l[-1], '?'), file=f)
        print('processes:', ' '.join(sorted({n.lower() for n in names.values()})), file=f)
    return hits


def live(argv):
    """`live dry`: the deterministic rehearsal, without billing: the fixture model with the test
    root for every stage, then the production image with a synthetic key and the link down, and a
    reboot that must not restore it. `live anthropic KEYFILE` and `live openai KEYFILE MODEL`: the
    billed runs; KEYFILE's first line is typed into Ctrl+K, never written elsewhere."""
    import secrets
    mode = argv[0] if argv else ''
    if mode not in ('dry', 'anthropic', 'openai') or len(argv) != {'dry': 1, 'anthropic': 2, 'openai': 3}[mode]:
        raise SystemExit('usage: test_ad20_release.py live dry | live anthropic KEYFILE | live openai KEYFILE MODEL')
    OUT.joinpath('ledger.txt').unlink(missing_ok=True)
    unlock = lambda path, pick='': (key('ctrl-k') + W(P + 'native locked ') + pick + '\n' + '\x06' + path + '\n'  # noqa: E731
                                    + '\n' + W(P + 'native session ready') + key('esc'))
    pick = lambda model: '2' + model + '\n' + W('panel vault note Selected.')  # noqa: E731
    link = lambda on: ad.ui.mon(f'set_link {LINK} {"on" if on else "off"}') + '\x01'  # noqa: E731
    reopen = panel + 'Find\n' + W(P + 'resume Find')
    # After a reboot the agent's start and the resumed record report in either order.
    locked = panel + 'Find\n' + '\x05proc 1: ' + P + 'resume Find\x1fproc 1: ' + P + 'model unavailable: locked\n'
    loop = lambda u: {  # noqa: E731
        'create': new('Find') + u + L_CREATE + '\n' + confirm('Find') + launch_yes('Find') + W(P + 'work ')
                  + '\x01' + ad.shot('live-created') + close,
        'fault': reopen + u + L_FAULT + '\n' + W(P + 'work ') + close,
        'repair': reopen + u + L_REPAIR + '\n' + confirm('Find') + launch_yes('Find') + W(P + 'work ')
                  + '\x01' + ad.shot('live-repaired') + close,
        'offline': reopen + u + link(False) + L_OFFLINE + '\n' + W(P + 'work incomplete model error') + '\x01'
                   + ad.shot('live-offline') + link(True) + 'continue\n' + W(P + 'work ') + close,
    }
    if mode == 'dry':
        sample = OUT / 'dry.key'
        sample.write_text('sk-ant-dry-' + secrets.token_hex(24) + '\n', newline='\n')
        srv = ad.model_server.Server(script=live_script)
        cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad.ad15.MODEL}\ntokens {TOKENS}\n'
        ledger = Ledger('anthropic')
        # The test-root agent reads its fixture Model.KEY and has no native slot: no Ctrl+K here.
        run_live(cfg, True, ad.model_server.KEY, [*loop('').items(),
                 ('ping', reopen + L_PING + '\n' + W(P + 'work ') + close)],
                 ledger, 'tls.test')
        # Every served request against its estimate; the offline stage's first exchange never left the guest.
        est = [r for stage, rows in ledger.stages for r in (rows[1:] if stage == 'offline' else rows)]
        if len(SEEN) != len(est) or any(s // 3 > i for s, (i, _) in zip(SEEN, est)):
            raise SystemExit(f'estimator below the served requests: {SEEN} {est}')
        with (OUT / 'ledger.txt').open('a', newline='\n') as f:
            print('dry served tokens (bytes/3) and estimates:', [(s // 3, i) for s, (i, _) in zip(SEEN, est)], file=f)
        # The production image: a synthetic key, the link down before the first exchange, then a reboot.
        prod = {'pcreate': new('Find') + unlock(sample.as_posix()) + link(False) + L_CREATE + '\n'
                           + W(P + 'work incomplete model error') + link(True) + close,
                'preboot': locked + 'continue\n' + W(P + 'work incomplete')
                           + key('ctrl-k') + W(P + 'native locked Anthropic') + key('esc') + close}
        run_live(f'model dns 443 {HOSTS["anthropic"]} claude-sonnet-5-5\ntokens {TOKENS}\n', False, '',
                 list(prod.items()), Ledger('anthropic'), HOSTS['anthropic'], expect_calls=1)
        secret = sample.read_text().strip()
        sample.unlink()
        leaks = scan([secret])
        if leaks:
            raise SystemExit(f'synthetic key found in {leaks}')
        print('test_ad20_release live dry: ok')
        return 0
    keyfile = Path(argv[1]).resolve().as_posix()
    if mode == 'openai':
        if PRICES['openai'][0] is None:
            raise SystemExit('set the OpenAI prices from the provider page first')
        stages = [('ping', new('Ping') + unlock(keyfile, pick(argv[2])) + L_PING + '\n' + W(P + 'work ') + close)]
    else:
        stages = [*loop(unlock(keyfile)).items(),
                  ('reboot', locked + 'continue\n' + W(P + 'work incomplete') + key('ctrl-k')
                   + W(P + 'native locked Anthropic') + key('esc') + close)]
    cfg = f'model dns 443 {HOSTS["anthropic"]} claude-sonnet-5-5\ntokens {TOKENS}\n'
    hits = host_services()
    if hits:
        raise SystemExit(f'host services running: {hits}')
    run_live(cfg, False, '', stages, Ledger(mode), HOSTS[mode], fresh=mode == 'anthropic')
    print(f'test_ad20_release live {mode}: ran; judge the lines above and ledger.txt')
    return 0


def run_live(cfg, test_root, credential, stages, ledger, host, *, expect_calls=None, fresh=True):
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
            print('revision', ad.git('rev-parse', 'HEAD'), 'dirty' if ad.git('status', '--porcelain') else 'clean',
                  file=f)
            print('Agent.CFG', repr(cfg), 'test root' if test_root else 'Mozilla roots',
                  'AgentPanel session_trace', file=f)
            for path in (ROOT / SDK, OUT / 'K.efi', OUT / 'Slot.IMG'):
                print(path.name, ad.sha(path), file=f)
    else:
        ad.ad19.copy(OUT / 'last.img', ROOT / DISK)
    calls = 0
    for stage, keys in stages:
        log = guarded(ledger, stage, keys + quit_vm, 2100, OUT / 'Slot.IMG')
        ledger.close(stage, log)
        lines = [l.removeprefix('proc 1: ') for l in log.splitlines()]
        for l in lines:
            if (l.startswith(P) and ' | ' not in l) or l.startswith(('panel confirm', 'panel launch', 'app install:',
                                                                    'launch ', 'shell launch')):
                print(' ', l[:200])
        ex = [l for l in lines if re.match(P + r'exchange \d+ inference ', l)]
        calls += len(ex)
        bad = [l for l in ex if not re.search(rf' at {re.escape(host)}:\d+$', l)]
        if bad or (host != 'tls.test' and any(s in log for s in ('location remote', 'RBuild', '10.0.2.2:'))):
            raise SystemExit(f'{stage}: exchange or build away from {host}: {bad}')
        with (OUT / 'evidence.txt').open('a', newline='\n') as f:
            print(stage, len(ex), 'exchanges to', host, file=f)
        ad.ad19.copy(ROOT / DISK, OUT / 'last.img')
    if expect_calls is not None and calls != expect_calls:
        raise SystemExit(f'expected {expect_calls} exchanges, got {calls}')


def scan(secrets_):
    """Every file the run wrote that holds a secret or its hex."""
    import mmap
    probes = [p for s in secrets_ for p in (s.encode(), s.encode().hex().encode())]
    found = []
    for root in (OUT, ROOT / ad.run_kernel.RUNS):
        for path in Path(root).rglob('*'):
            if path.is_file() and path.stat().st_size:
                with path.open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
                    if any(data.find(p) >= 0 for p in probes):
                        found.append(str(path))
    return found


def main():
    global OUT, DISK
    os.chdir(ROOT)
    remote = sys.argv[1:] == ['x3']
    if remote:
        OUT = ROOT / 'target/ad20x3'
        DISK = 'target/ad20x3/disk.img'
    if sys.argv[1:2] == ['live']:
        OUT = ROOT / 'target/ad20live'
        DISK = 'target/ad20live/disk.img'
    if not Path(SDK).is_file():
        raise SystemExit('missing target/sdk/sdk.img (docs/AD17-SDK.md)')
    OUT.mkdir(parents=True, exist_ok=True)
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = DISK
    ad.ad15.DRIVE = ad.ad15.DRIVE.replace('target/ad20/disk.img', DISK)
    ad.DRIVE = ad.ad15.DRIVE if remote else ad.DRIVE.replace('target/ad20/disk.img', DISK)
    for k in (*NET, 'KERNEL_NET_CASE', 'KERNEL_UPDATE_FAULT', 'KERNEL_NVME_FAULT',
              'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB', 'KERNEL_AD5', 'KERNEL_AHCI'):
        os.environ.pop(k, None)
    if remote:
        return x3()
    if sys.argv[1:2] == ['live']:
        return live(sys.argv[2:])
    resume = sys.argv[1] if len(sys.argv) > 1 else None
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
                  + close + launcher(2, 'Find') + panel + 'new Find\n' + W('panel Create failed')
                  + 'export Find\n' + W('panel exported Find.XFILE') + close,
        'launch': None,
        'restart': None,
        'reboot': launcher(2, 'Find') + ad.RESUME + launcher(2, 'Find') + ad.FAIL + '\n'
                  + confirm('Find') + W(P + 'work waiting')
                  + close + panel + 'previous Find\n' + W('panel version 1 active; restored Find revision 1')
                  + 'Find\n' + W(P + 'resume Find') + CHECK + '\n' + W(P + '| notes.txt:2: the needle is here')
                  + W(P + 'work waiting') + close,
        'update': None,
        'fault': new('Fix') + BROKEN + '\n' + confirm('Fix') + W(P + 'work waiting') + close
                 + launcher(2, 'App') + panel + 'Fix\n' + W(P + 'resume Fix') + ad.ad25.PROMPT + '\n'
                 + confirm('Fix') + launch_yes('App') + done + '\x01' + ad.shot('repaired') + close,
        'offline': ad.RESUME + ad.OFFLINE + '\n' + W(P + 'work incomplete model error') + close
                   + launcher(3, 'Find') + ad.RESUME + 'continue\n' + confirm('Find') + launch_yes('Find') + done + close,
    }
    previous = 'fresh'
    for stage, keys in stages.items():
        if resume == stage:
            resume = None
        if not resume:
            if stage in ('restart', 'retained', 'partial', 'launch'):
                {'restart': approvals, 'retained': retained, 'partial': partial, 'launch': launches}[stage]()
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
        if stage not in ('restart', 'retained', 'partial', 'launch'):
            previous = stage
    if resume:
        raise SystemExit('unknown stage')
    print('test_ad20_release: ok')


if __name__ == '__main__':
    main()
