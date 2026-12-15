"""#641. Follow one disposable NVMe from the live selector through installed Eve."""
import json
import os
import subprocess
import tempfile
from unittest.mock import patch
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as x
from test_ad20_release import (BROKEN, CHECK, DENY, P, REFUSE, W, close, confirm, done,
                               key, launch_yes, launcher, new, panel)
from test_release import media, require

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
    st = DISK.stat()
    return [st.st_dev, st.st_ino, st.st_size]


def capture(name):
    return f'\x01\x02screendump {OUT.as_posix()}/{name}.ppm\n'


def save(record):
    (OUT / 'chain.json').write_text(json.dumps(record, indent=2) + '\n', newline='\n')


def verify(record):
    require(identity() == record['disk'] and ad.sha(DISK) == record['digest'], 'NVMe continuity lost')
    require(ad.sha(media.OUTPUT) == record['medium'] and ad.sha(SDK) == record['sdk'], 'input changed')
    for row in record['steps']:
        for path, digest in row['files'].items():
            require(ad.sha(Path(path)) == digest, f'missing or changed evidence {path}')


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
            and all(s in log for s in checks) and 'panic' not in log, log[-2400:])
    paths = [manifest, serial]
    if stage.startswith('stock-'):
        require(result['keys_typed'] and result['qemu_exit'] == 0, 'input failed')
        paths.append(OUT / (stage + '.ppm'))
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


def fixture(record):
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
    with tempfile.TemporaryDirectory() as tmp:
        overlay = ad.mkimage.session_overlay(tmp, test_root=True)
        image = ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches'), overlay])
        (OUT / 'Slot.IMG').write_bytes(image)
    subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                   env=dict(os.environ, **x.NET), check=True)
    kernel = OUT / 'K.efi'
    kernel.write_bytes(Path('target/x86_64-unknown-uefi/release/kernel.efi').read_bytes())
    stage_slot(record, kernel, OUT / 'Slot.IMG', 'session_test_ca-session_trace')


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
        if name == 'fault':
            with patch.object(x, 'boot', trial_boot):
                x.trial()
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


def main():
    os.chdir(ROOT)
    x.OUT = OUT
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = x.DISK = DISK.as_posix()
    ad.DRIVE = ad.DRIVE.replace('target/ad20/disk.img', x.DISK)
    for name in list(os.environ):
        if name.startswith('KERNEL_'):
            del os.environ[name]
    os.environ['TOS_RELEASE'] = '1'
    if sys.argv[1:] == ['--resume']:
        record = json.loads((OUT / 'chain.json').read_bytes())
        verify(record)
    else:
        require(not sys.argv[1:], 'expected --resume or no arguments')
        OUT.mkdir()
        with DISK.open('xb') as disk:
            disk.truncate(512 << 20)
        blank = ad.sha(DISK)
        record = dict(revision=ad.git('rev-parse', 'HEAD'), disk=identity(), blank=blank, digest=blank,
                      medium=ad.sha(media.OUTPUT), sdk=ad.sha(SDK), steps=[])
        save(record)
    if len(record['steps']) < 5:
        stock(record)
    require([s['stage'] for s in record['steps'][:5]] ==
            ['stock-' + s for s in ('live-adam', 'live-eve', 'install', 'default', 'alternate')], 'stock gap')
    product(record)


if __name__ == '__main__':
    main()
