"""#641. Follow one disposable NVMe from the live selector through installed Eve."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as x
from test_ad20_release import (BROKEN, CHECK, P, REFUSE, W, close, confirm, done,
                               key, launch_yes, launcher, new, panel)
from test_release import media, require
import distribution as dist
from test_display import ppm

ad = x.ad
ROOT = x.ROOT
OUT = Path('target/preview')
DISK = OUT / 'disk.img'
RAM = OUT / 'TempleOS.IMG'
SDK = Path(x.SDK)
BASE = '-accel whpx -cpu host -nic none'
SOURCE = f' -drive file={media.OUTPUT.relative_to(ROOT).as_posix()},format=raw,if=none,id=src,snapshot=on -device ide-hd,drive=src,bootindex=0'
NVME = f' -drive file={DISK.as_posix()},format=raw,if=none,id=nv0 -device nvme,serial=prod0,drive=nv0'
WAIT = lambda line: '\x05' + line + '\n'


def identity():
    require(DISK.is_file() and not DISK.is_symlink() and DISK.resolve() == ROOT / DISK,
            'expected a local disposable NVMe file')
    st = DISK.stat()
    return [st.st_dev, st.st_ino, st.st_size]


def capture(name):
    return f'\x01\x02screendump {OUT.as_posix()}/{name}.ppm\n'


def save(record):
    tmp = OUT / 'chain.tmp'
    tmp.write_text(json.dumps(record, indent=2) + '\n', newline='\n')
    tmp.replace(OUT / 'chain.json')


STOCK = ['stock-' + s for s in ('live-adam', 'live-eve', 'install', 'default', 'alternate')]
AD20 = ['refusal', 'create', 'reboot', 'update-1', 'update-2', 'fault', 'offline']
SLOT = 'session_test_ca-session_trace'
GUI = ['terminal', 'history', 'edit', 'settings', 'logs', 'tasks', 'reopen', 'read-settings']
ORDER = STOCK + ['seed', SLOT] + AD20 + ['colour', 'desktop'] + GUI


def check_order(record):
    steps = record['steps']
    require([s['stage'] for s in steps] == ORDER[:len(steps)], 'missing or reordered stage')
    digest = record['blank']
    for i, stage in enumerate(ORDER):
        for attempt in record.get('diagnostics', {}).get(stage, []):
            require(attempt['before'] == digest, 'lost disk before diagnostic')
            digest = attempt['after']
            for path, sha in attempt['files'].items():
                require(ad.sha(path) == sha, 'missing diagnostic')
        if i == len(steps):
            break
        step = steps[i]
        require(step['before'] == digest and step['files'], 'unlinked disk or missing evidence')
        name = step['stage']
        if name in AD20 and not name.startswith('update-'):
            events = record.get('exchanges', {}).get(name)
            require(events and all(mode == 'agent' for mode, _ in events), 'missing model exchanges')
            if name == 'offline':
                require(any(n.startswith('dropped offline 0') for _, n in events), 'missing disconnect')
        digest = step['after']
    require(digest == record['digest'], 'unexpected final digest')
    if len(steps) > len(STOCK):
        require(record.get('model') == f'model 10.0.2.2 {record["port"]} tls.test {ad.ad15.MODEL}\n',
                'expected model-only profile')


def check_boot(stage, data, serial):
    extra = data['qemu']['extra']
    if stage in STOCK:
        drives = [SOURCE, SOURCE, SOURCE + NVME, NVME + ',bootindex=0', NVME + ',bootindex=0']
        expected = BASE + drives[STOCK.index(stage)]
    elif stage in AD20:
        expected = ad.QEMU + ad.DRIVE.format(sdk=x.SDK).replace('drive=nv0', 'drive=nv0,bootindex=0')
    elif stage in GUI:
        expected = BASE + NVME + ',bootindex=0'
    else:
        expected = BASE + NVME
    result = data['result']
    drives = [s for s in data['qemu']['args'] if s.startswith('file=') and 'id=' in s]
    require(extra == expected.split() and drives == [s for s in extra if s.startswith('file=')]
            and result['serial_sha256'] == ad.sha(serial)
            and not result['timed_out'] and data['build']['profile'] == 'release', f'{stage} manifest mismatch')


def check_files(row):
    stage = row['stage']
    files = {Path(p): digest for p, digest in row['files'].items()}
    if stage in (SLOT, 'desktop'):
        image = 'Slot.IMG' if stage == SLOT else 'Desktop.IMG'
        require(OUT / image in files and OUT / 'K.efi' in files, 'missing slot proof')
    else:
        run = ROOT / ad.run_kernel.RUNS / row['run']
        manifest, serial = run / 'run.json', OUT / (stage + '.log')
        require(manifest in files and serial in files, 'missing run proof')
        data = json.loads(manifest.read_bytes())
        require(data['id'] == run.name and data['source']['head']
                and ad.sha(run / 'serial.log') == files[serial], 'wrong run')
        check_boot(stage, data, serial)
        if stage in STOCK + GUI:
            require(OUT / (stage + '.ppm') in files, 'missing screen')
        if stage in AD20:
            log = serial.read_text(encoding='latin-1')
            require('nvme: sdk: 1 of 1 partitions mounted read-only' in log
                    and 'location remote' not in log and 'RBuild' not in log, 'local build proof missing')
            if stage in ('create', 'fault'):
                screen = OUT / ('created.ppm' if stage == 'create' else 'repaired.ppm')
                require(ppm(screen)[:2] == (1280, 800), 'missing scripted screen')
                require('Build location: Local - rustc.wasm and wild.wasm' in log, 'missing toolchain proof')
    for path, digest in files.items():
        require(path.is_file() and ad.sha(path) == digest, f'missing or changed evidence {path}')


def check_disk(record):
    require(identity() == record['disk'] and ad.run_kernel.sha256(DISK) == record['digest'], 'NVMe continuity lost')


def verify(record):
    check_disk(record)
    require(ad.run_kernel.sha256(media.OUTPUT) == record['medium']
            and ad.run_kernel.sha256(SDK) == record['sdk'], 'input changed')
    check_evidence(record)


def check_evidence(record):
    check_order(record)
    for row in record['steps']:
        check_files(row)
    for name, digest in record.get('payloads', {}).items():
        require(ad.sha(OUT / name) == digest, f'changed payload {name}')


def healthy(log):
    return all('panic' not in line.lower() for line in log.splitlines()
               if not line.startswith('proc 1: panel agent agent | '))


def record_boot(record, stage, before, log, *checks):
    run, = ad.smoke_runs() - before
    manifest = run / 'run.json'
    serial = OUT / (stage + '.log')
    serial.write_bytes(log.encode('latin-1'))
    data = json.loads(manifest.read_bytes())
    result = data['result']
    print(stage, run.name, result, flush=True)
    require(identity() == record['disk'] and result['serial_sha256'] == ad.sha(serial)
            and not result['timed_out'] and data['build']['profile'] == 'release'
            and all(s in log for s in checks) and healthy(log), log[-2400:])
    paths = [manifest, serial]
    if stage in STOCK + GUI:
        require(result['keys_typed'] and result['qemu_exit'] == 0, 'input failed')
        paths.append(OUT / (stage + '.ppm'))
    for shot in {'edit': ['edit-files'], 'reopen': ['reopen-files'], 'tasks': ['hung']}.get(stage, []):
        paths.append(OUT / (shot + '.ppm'))
    record['steps'].append(dict(stage=stage, run=run.name, before=record['digest'],
                                after=ad.sha(DISK), files={str(p): ad.sha(p) for p in paths}))
    record['digest'] = record['steps'][-1]['after']
    save(record)


def stock(record):
    with media.OUTPUT.open('rb') as f:
        find = ad.ci.fat_read(f, 2048)
        for path in ('EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/KERNEL.EFI', 'EFI/TOS/PROFILE.TXT',
                     'Fonts/Sans.TTF', 'Fonts/Mono.TTF', 'TempleOS.IMG'):
            dest = OUT / path
            dest.parent.mkdir(exist_ok=True, parents=True)
            dest.write_bytes(find([f'{p.stem:8}{p.suffix[1:]:3}'.encode()
                                   for p in map(Path, path.upper().split('/'))]))
    os.environ.update(TOS_RELEASE='1', KERNEL_NVME='qemu', KERNEL_USB='qemu')

    def boot(name, drives, keys, *checks):
        verify(record)
        stage = 'stock-' + name
        if stage in [s['stage'] for s in record['steps']]:
            return
        os.environ['TOS_QEMU_ARGS'] = BASE + drives
        before = ad.smoke_runs()
        log = ad.run_kernel.run(timeout=180, esp=False, image=str(RAM), ready=('select', 0),
                                keys=keys + capture(stage) + '\x02quit\n')
        record_boot(record, stage, before, log, *checks)

    menu = WAIT('select: waiting for A, E or I')
    adam = WAIT('Adam serves')
    eve = WAIT('proc 1: ready session')
    boot('live-adam', SOURCE, menu + 'a' + adam, 'boot profile: compatibility', 'hand-over: live')
    boot('live-eve', SOURCE, menu + 'e' + eve + '\x01Edit live.txt\n\x01hello' + x.key('ctrl-s'),
         'boot profile: modern', 'hand-over: live', 'saved /live.txt 5 bytes')
    if len(record['steps']) == 2:
        require(record['digest'] == record['blank'], 'live boot wrote target')
    boot('install', SOURCE + NVME, menu + 'e' + eve + '\x01' + x.key('meta_l-spc') + x.key('down') * 2
         + '\n' + WAIT('proc 4: Select a blank NVMe disk by number.') + '1e'
         + WAIT('proc 4: Install on disk 1 with Eve as default?') + 'y'
         + WAIT('proc 4: Installed. Remove live media and reboot.'),
         'install: done')
    ad.ci.check(DISK, OUT / 'EFI/TOS/KERNEL.EFI', RAM)
    installed = NVME + ',bootindex=0'
    own = ("the selector's own disk has the layout", 'hand-over: slot A,')
    boot('default', installed, eve, *own, 'boot profile: modern', 'modern: session supervisor /Modern/Session.ELF')
    boot('alternate', installed, WAIT('select: any key opens the menu') + ' '
         + WAIT('select: menu: [r] Restart') + 'c' + adam,
         *own, 'boot profile: compatibility')


def stage_slot(record, kernel, image, label):
    verify(record)
    manifest = OUT / (label + '.MAN')
    signature = OUT / (label + '.SIG')
    manifest.write_bytes(ad.ci.manifest(kernel.read_bytes(), image.read_bytes()))
    signature.write_bytes(b'')
    ad.ad19.write_slot('a', kernel, image, manifest, signature)
    require(identity() == record['disk'], 'slot write replaced disk')
    record['steps'].append(dict(stage=label, before=record['digest'], after=ad.sha(DISK),
                                files={str(p): ad.sha(p) for p in (kernel, image, manifest)}))
    record['digest'] = record['steps'][-1]['after']
    save(record)


def seed_model(record):
    verify(record)
    cfg = record['model']
    token = ad.model_server.KEY + '\n'
    seed = OUT / 'Seed.HC'
    seed.write_text(''.join(f'"{name}=%d\\n",FileWrite("C:/Modern/Files/{name}",'
                            f'"{text.strip()}\\n",{len(text)})>0;\n'
                            for name, text in [('Model.KEY', token), ('Agent.CFG', cfg)]), newline='\n')
    before = ad.smoke_runs()
    log = ad.ad15.ad14m.boot({'KERNEL_NVME': 'qemu'}, BASE + NVME, timeout=180, test=str(seed))
    record_boot(record, 'seed', before, log, 'Model.KEY=1', 'Agent.CFG=1')


def fixture(record):
    with tempfile.TemporaryDirectory() as tmp:
        overlay = ad.mkimage.session_overlay(tmp, test_root=True)
        image = ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches'), overlay])
        (OUT / 'Slot.IMG').write_bytes(image)
    subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                   env=dict(os.environ, **x.NET), check=True)
    kernel = OUT / 'K.efi'
    kernel.write_bytes(Path('target/x86_64-unknown-uefi/release/kernel.efi').read_bytes())
    stage_slot(record, kernel, OUT / 'Slot.IMG', SLOT)


def check_model(record):
    with tempfile.TemporaryDirectory() as tmp:
        ad.app_export.extract(DISK, tmp)
        modern = Path(tmp) / 'Modern'
        require((modern / 'Files/Agent.CFG').read_bytes() == record['model'].encode()
                and not (modern / 'Apps/RBuild').exists(), 'unexpected build service')


def product(record):
    port = record.get('port', 0)
    srv = ad.model_server.Server(script=x.script, agent_port=port)
    if not port:
        record['port'] = srv.ports['agent']
        record['model'] = f'model 10.0.2.2 {record["port"]} tls.test {ad.ad15.MODEL}\n'
    if record['steps'][-1]['stage'] == STOCK[-1]:
        seed_model(record)
    if record['steps'][-1]['stage'] == 'seed':
        fixture(record)
    stages = {
        'refusal': panel + '\x01' + key('ctrl-i') + W('panel session state') + '\x01'
                   + key('ctrl-i') + W('panel session state') + 'previous Missing\n' + W('panel previous failed')
                   + 'restore Missing\n' + W('panel source restore failed')
                   + 'new Check\n' + W(P + 'work waiting no task yet') + REFUSE + '\n' + W('panel confirm? Check') + '\x01n'
                   + W(P + 'result 1 refused') + W('panel confirm? Check') + key('ctrl-c')
                   + W(P + 'work cancelled') + close,
        'create': new('Find') + ad.CREATE + '\n' + confirm('Find') + launch_yes('Find') + done + '\x01' + ad.shot('created')
                  + close + launcher(2, 'Find') + panel + 'new Find\n' + W('panel Create failed')
                  + 'export Find\n' + W('panel exported Find.XFILE') + close,
        'reboot': launcher(2, 'Find') + ad.RESUME + launcher(2, 'Find') + ad.FAIL + '\n'
                  + confirm('Find') + W(P + 'work waiting')
                  + close + panel + 'previous Find\n' + W('panel version 1 active; restored Find revision 1')
                  + 'Find\n' + W(P + 'resume Find') + CHECK + '\n' + W(P + '| notes.txt:2: the needle is here')
                  + W(P + 'work waiting') + close,
        'fault': new('Fix') + BROKEN + '\n' + confirm('Fix') + W(P + 'work waiting') + close
                 + launcher(2, 'App') + panel + 'Fix\n' + W(P + 'resume Fix') + ad.ad25.PROMPT + '\n'
                 + confirm('Fix') + launch_yes('App') + done + '\x01' + ad.shot('repaired') + close,
        'offline': ad.RESUME + ad.OFFLINE + '\n' + W(P + 'work incomplete model error') + close
                   + launcher(3, 'Find') + ad.RESUME + 'continue\n' + confirm('Find') + launch_yes('Find') + done + close,
    }
    original = x.boot

    def trial_boot(stage, keys, timeout):
        before = ad.smoke_runs()
        log = original(stage, keys, timeout)
        record_boot(record, stage, before, log, 'select: starting slot B as a trial', 'Session.ELF is missing')
        return log

    for name, keys in stages.items():
        if name in [s['stage'] for s in record['steps']]:
            continue
        verify(record)
        check_model(record)
        if name == 'fault' and record['steps'][-1]['stage'] == 'reboot':
            with patch.object(x, 'boot', trial_boot):
                x.trial()
        elif name == 'fault' and record['steps'][-1]['stage'] == 'update-1':
            trial_boot('update-2', None, 120)
        before = ad.smoke_runs()
        start = len(srv.log)
        log = original(name, keys + x.quit_vm)
        x.judge(name, log)
        events = srv.log[start:]
        require(events and all(mode == 'agent' for mode, _ in events), 'missing scripted exchanges')
        if name == 'offline':
            require(any(n.startswith('dropped offline 0') for _, n in events), 'missing disconnect')
        if name == 'create':
            require(not ad.check_package(x.DISK), 'export mismatch')
        check_model(record)
        record.setdefault('exchanges', {})[name] = events
        record_boot(record, name, before, log)


def desktop_image(record):
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        for name, src in [('probe', 'gui36/fault.rs'), ('spin', 'gui27/spin.rs')]:
            shutil.copyfile(ROOT / 'tools/fixtures' / src, kit / 'apps' / (name + '.rs'))
        over = dist.overlay(kit, dict(dist.DESKTOP, probe='Probe', spin='Spin'), stage)
        image = OUT / 'Desktop.IMG'
        image.write_bytes(ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches'), str(over)]))
    stage_slot(record, OUT / 'K.efi', image, 'desktop')


def stored(source, setting):
    require(source == b'//fn main() {}\n', 'wrong source bytes')
    require(setting == b'settings=1\nutc_offset_minutes=330\n', 'wrong persisted offset')


def inspect_bytes(stage):
    with tempfile.TemporaryDirectory() as tmp:
        ad.app_export.extract(DISK, tmp)
        modern = Path(tmp) / 'Modern'
        source = (modern / 'Files/A/src/main.rs').read_bytes()
        if stage in ('terminal', 'history'):
            require(source == b'fn main() {}\n', 'wrong initial source')
        elif stage == 'edit':
            require(source == b'//fn main() {}\n', 'save failed')
        else:
            stored(source, (modern / 'Settings.TXT').read_bytes())


def gui_keys(stage, apps):
    def launch(name):
        return key('meta_l-spc') + '\x01' + key('down') * apps.index(name) + key('ret') + W('launch ' + name)

    def term(line):
        return WAIT('proc 4: term ' + line)

    if stage in ('terminal', 'history'):
        start = 'Term log\n' + term('shell started')
        if stage == 'history':
            return start + key('up') * 2 + '\n' + term('out persisted')
        return (start + 'echo prompt\n' + term('out / $ echo prompt')
                + 'mkdir A\n\x01mkdir A/src\n\x01cd A/src\n' + "echo 'fn main() {}' >main.rs\n"
                + term('out /A/src $ echo') + 'cat ma' + key('tab') + '\n' + term('out fn main() {}')
                + 'ec' + key('tab') + ' completed\n' + term('out completed')
                + 'clear\n' + term('cleared') + 'ps\n' + term('out PID NAME')
                + 'kill 1\n' + term('err shell: kill: permission denied')
                + 'cat /colour' + key('up') + key('down') + '\n' + term('out GREENREADY plain')
                + 'echo persisted\n' + term('out persisted'))
    if stage in ('edit', 'reopen'):
        browse = (launch('Files') + '\x01' + key('ret') + WAIT('proc 4: files list /A ')
                  + key('ret') + WAIT('proc 4: files list /A/src ') + capture(stage + '-files')
                  + key('ret') + WAIT('proc 5: open /A/src/main.rs line 1 col 1'))
        return browse if stage == 'reopen' else browse + '\x01//' + key('ctrl-s') + WAIT('proc 5: saved /A/src/main.rs 15 bytes')
    if stage in ('settings', 'read-settings'):
        start = launch('Settings')
        if stage == 'read-settings':
            return start + WAIT('proc 4: settings stored Some(330)')
        return (start + WAIT('proc 4: settings stored Some(0)') + key('tab') + '\x01+15:00\n'
                + WAIT('proc 4: settings write -8 stored Some(0)') + key('ctrl-a') + '+5:30\n'
                + WAIT('proc 4: settings write 0 stored Some(330)'))
    if stage == 'logs':
        return (launch('Probe') + WAIT('proc 5: logs page 1 matches 1') + key('esc')
                + WAIT('proc 4 fault 6 ') + launch('Logs') + WAIT('proc 6: logs page 1 matches ')
                + 'fault' + WAIT('proc 6: logs page 1 matches 1'))
    require(stage == 'tasks', 'unknown GUI step')
    return (launch('Spin') + WAIT('proc 4: spin spinning') + key('meta_l-w') + WAIT('win not responding ')
            + key('ctrl-shift-esc') + WAIT('proc 5: tasks sort ') + '\x01' + '1' + key('down') * 2
            + WAIT('proc 5: tasks sort 0+ sel 4 rows 5 end 1 hung 4') + capture('hung')
            + key('ret') + '\x01' + key('ret') + WAIT('proc 5: tasks end 4 cancelled')
            + key('ret') + '\x01' + key('shift-tab') + key('ret') + WAIT('proc 5: tasks end 4 0')
            + WAIT('proc 5: tasks sort 0+ sel 5 rows 4 end 0 hung none'))


def desktop(record):
    if record['steps'][-1]['stage'] == 'offline':
        verify(record)
        record['payloads'] = {name: ad.sha(OUT / name) for name in (
            'EFI/TOS/KERNEL.EFI', 'EFI/BOOT/BOOTX64.EFI', 'TempleOS.IMG', 'Bad.IMG',
            'created.ppm', 'repaired.ppm', 'Find.XFILE')}
        # The terminal's colour input is data, not an alternate terminal binary.
        test = OUT / 'Colour.HC'
        test.write_text('U8 *t=StrNew("![32mGREENREADY![0m plain\\n");\n'
                        't[0]=27;t[15]=27;\n'
                        '"colour=%d\\n",FileWrite("C:/Modern/Files/colour",t,StrLen(t))>0;\n', newline='\n')
        before = ad.smoke_runs()
        log = ad.ad15.ad14m.boot({'KERNEL_NVME': 'qemu'}, BASE + NVME, timeout=180, test=str(test))
        record_boot(record, 'colour', before, log, 'colour=1')
    if record['steps'][-1]['stage'] == 'colour':
        desktop_image(record)
    apps = sorted(set('Agent AgentPanel App Find build wasi Probe Spin'.split() +
                      ' '.join(dist.DESKTOP.values()).split()) - {'Tasks'})
    for stage in GUI:
        if stage in [row['stage'] for row in record['steps']]:
            continue
        verify(record)
        check_model(record)
        before = ad.smoke_runs()
        os.environ.update(x.NET)
        keys = '\x01' + gui_keys(stage, apps) + capture(stage) + x.quit_vm
        try:
            log = ad.run_kernel.run(timeout=150, esp=False, ready=('proc 1: ready session', 1),
                                    qemu_args=BASE + NVME + ',bootindex=0', keys=keys)
            # klib::win::APPS_MAX caps the list when AD20 apps are already installed.
            require('shell apps: ' + ' '.join(apps[:17]) in log.splitlines()
                    and 'shell notice more apps than the launcher lists' in log, 'unexpected launcher')
            inspect_bytes(stage)
            w, h, px = ppm(OUT / (stage + '.ppm'))
            require((w, h) == (1280, 800), 'wrong desktop size')
            if stage == 'terminal':
                require(b'\x70\xdb\xa0' in px, 'missing green SGR output')
            if stage == 'tasks':
                require(log.index('tasks end 4 cancelled') < log.index('proc 4 ended by proc 5'), 'premature kill')
            record_boot(record, stage, before, log, 'select: starting slot A', 'proc 1: ready session')
        except (SystemExit, ValueError, FileNotFoundError) as exc:
            # A failed boot can change history or provision packages. Keep both
            # digests and its own serial/manifest. It cannot advance the stage.
            run, = ad.smoke_runs() - before
            manifest = run / 'run.json'
            data = json.loads(manifest.read_bytes())
            require(identity() == record['disk'] and data['qemu']['extra'] ==
                    (BASE + NVME + ',bootindex=0').split(), 'lost desktop continuity')
            paths = [manifest, run / 'serial.log']
            shot = OUT / (stage + '.ppm')
            if shot.is_file():
                paths.append(shot.rename(run / 'diagnostic.ppm'))
            attempt = dict(run=run.name, error=str(exc), before=record['digest'], after=ad.run_kernel.sha256(DISK),
                           files={str(p): ad.sha(p) for p in paths})
            record.setdefault('diagnostics', {}).setdefault(stage, []).append(attempt)
            record['digest'] = attempt['after']
            save(record)
            raise


def controls():
    require(healthy('proc 1: panel agent agent | the panic handler') and
            not healthy('kernel panic: failed'), 'panic detection')
    def reject(fn, *args):
        try:
            fn(*args)
        except SystemExit:
            return
        raise AssertionError(f'{fn.__name__} accepted a negative control')

    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / 'first.img'
        other = disk.with_name('second.img')
        disk.write_bytes(b'blank')
        other.write_bytes(b'blank')
        with patch.dict(globals(), DISK=disk):
            record = dict(disk=identity(), digest=ad.sha(disk))
            check_disk(record)
            with patch.dict(globals(), DISK=other):
                reject(check_disk, record)
            disk.write_bytes(b'other')
            reject(check_disk, record)
    steps = [dict(stage=name, files={'manifest': 'sha'}, before=i, after=i+1)
             for i, name in enumerate(ORDER)]
    record = dict(steps=steps, blank=0, digest=len(steps), port=1234,
                  model=f'model 10.0.2.2 1234 tls.test {ad.ad15.MODEL}\n',
                  exchanges={name: [('agent', 'dropped offline 0' if name == 'offline' else 'served')]
                             for name in AD20})
    check_order(record)
    reject(check_order, dict(record, steps=steps[1:]))
    reject(check_order, dict(record, steps=[dict(steps[0], files={}), *steps[1:]]))
    reject(check_order, dict(record, steps=[dict(steps[0], after=-1), *steps[1:]]))
    reject(check_order, dict(record, model=''))
    reject(check_order, dict(record, model=record['model'] + 'build remote\n'))
    reject(check_order, dict(record, exchanges={}))
    src, cfg = b'//fn main() {}\n', b'settings=1\nutc_offset_minutes=330\n'
    stored(src, cfg)
    reject(stored, src[2:], cfg)
    reject(stored, src, cfg[:-1])
    print('preview controls passed')


def main():
    os.chdir(ROOT)
    controls()
    x.OUT = OUT
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = x.DISK = DISK.as_posix()
    ad.DRIVE = ad.DRIVE.replace('target/ad20/disk.img', x.DISK)
    if sys.argv[1:] == ['--check']:
        if (OUT / 'chain.json').is_file():
            record = json.loads((OUT / 'chain.json').read_bytes())
            check_evidence(record)
            print(f"validated {len(record['steps'])} recorded steps, disk not checked")
        return
    for name in list(os.environ):
        if name.startswith('KERNEL_'):
            del os.environ[name]
    os.environ['TOS_RELEASE'] = '1'
    # run_kernel normally prunes after twenty boots, shorter than this chain.
    os.environ['TOS_RUNS_KEEP'] = str(max(64, int(os.environ.get('TOS_RUNS_KEEP') or 20)))
    if sys.argv[1:] == ['--resume']:
        record = json.loads((OUT / 'chain.json').read_bytes())
        verify(record)
    else:
        require(not sys.argv[1:], 'expected --resume or no arguments')
        OUT.mkdir()
        with DISK.open('xb') as disk:
            disk.truncate(512 << 20)
        blank = ad.run_kernel.sha256(DISK)
        record = dict(revision=ad.git('rev-parse', 'HEAD'), disk=identity(), blank=blank, digest=blank,
                      medium=ad.sha(media.OUTPUT), sdk=ad.sha(SDK), steps=[])
        save(record)
    if len(record['steps']) < len(STOCK):
        stock(record)
    verify(record)
    if len(record['steps']) < ORDER.index('colour'):
        product(record)
    desktop(record)
    verify(record)
    require(len(record['steps']) == len(ORDER), 'incomplete preview')
    check_model(record)
    inspect_bytes('read-settings')
    print('test_eve_preview: ok')


if __name__ == '__main__':
    main()
