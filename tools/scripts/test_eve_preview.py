"""#641. Follow one disposable NVMe from the live selector through installed Eve."""
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as x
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
         'boot profile: modern', 'hand-over: live', 'launch Edit')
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


def main():
    os.chdir(ROOT)
    OUT.mkdir()
    for name in list(os.environ):
        if name.startswith('KERNEL_'):
            del os.environ[name]
    with DISK.open('xb') as disk:
        disk.truncate(512 << 20)
    blank = ad.sha(DISK)
    record = dict(revision=ad.git('rev-parse', 'HEAD'), disk=identity(), blank=blank, digest=blank,
                  medium=ad.sha(media.OUTPUT), sdk=ad.sha(SDK), steps=[])
    save(record)
    stock(record)


if __name__ == '__main__':
    main()
