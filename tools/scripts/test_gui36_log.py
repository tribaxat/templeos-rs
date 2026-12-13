"""GUI36 (#387). Exercise installed Logs in Eve on a disposable QEMU NVMe image."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distribution as dist
import mkimage
import run_kernel
import test_install as install
from test_display import ppm

ROOT = dist.ROOT
OUT = ROOT / 'target/gui36'
DISK = 'target/gui36/disk.img'


def build():
    tests = OUT / 'logtest.exe'
    subprocess.run(['rustc', '--edition', '2024', '--test', ROOT / 'tools/apps/logview.rs',
                    '-o', tests], check=True)
    subprocess.run([tests], check=True)
    tree = os.environ.get('TOS_TREE') or ROOT / 'extracted/TempleOS'
    image = OUT / 'TempleOS.IMG'
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        shutil.copyfile(ROOT / 'tools/fixtures/gui36/fault.rs', kit / 'apps/probe.rs')
        over = dist.overlay(kit, dict(dist.DESKTOP, probe='Probe'), stage)
        shutil.copyfile(stage / 'packages/Logs.XFILE', OUT / 'Logs.XFILE')
        image.write_bytes(mkimage.build_image([str(tree), str(ROOT / 'patches'), str(over)]))
    return str(image)


def key(name):
    return '\x02sendkey ' + name + '\n'


def launch(name):
    # The AD12 launcher lists installed names in byte order.
    apps = sorted(['Probe', *(app for names in dist.DESKTOP.values() for app in names.split())])
    return key('meta_l-spc') + '\x01' + key('down') * apps.index(name) + key('ret')


def scenario(shot):
    # Session, Term and shell precede Probe. Its confined Logs sees only its own
    # start. Closing it lets Probe fault. Launch Logs again from the desktop.
    esc = key('esc')
    return ('\x01' + launch('Probe') + '\x05proc 5: logs page 1 matches 1\n'
            + 'synthetic' + '\x05proc 5: logs page 1 matches 0\n' + esc + esc
            + '\x05proc 4 fault 6 \n' + launch('Logs') + '\x05proc 6: logs page 1 matches \n'
            + key('down') * 3 + key('up') * 3 + 'zzzz' + esc + key('ret')
            + 'synthetic' + esc + 'fault' + esc + 'probe' + '\x01'
            + f'\x02screendump {shot.as_posix()}\n\x02quit\n')


def check(log, shot, size, fresh):
    for name in ('Probe', 'Logs'):
        assert log.count(f'app install: {name} version 1') == int(fresh), name
        assert f'shell launch {name}' in log and f'proc 1: launch {name}' in log
    assert re.findall(r'^proc (\d+) fault (\d+) ', log, re.M) == [('4', '6')]
    assert not any(s in log for s in ('panic', 'halted', 'Cannot install', 'proc.deadlock'))
    states = re.findall(r'^proc (\d+): logs page (\d+) matches (\d+)\r?$', log, re.M)
    own = [(p, n) for pid, p, n in states if pid == '5']
    assert own[0] == own[-1] == ('1', '1') and ('1', '0') in own, own
    assert all(int(n) <= 1 for _, n in own)
    pages = [(int(p), int(n)) for pid, p, n in states if pid == '6']
    count = pages[0][1]
    # Twenty short records occupy forty rows at fourteen rows per page.
    assert count == 20
    expected = [(1, count), (2, count), (3, count), (3, count), (2, count),
                (1, count), (1, count), (1, 0), (1, count),
                (1, 12), (1, count), (1, 1), (1, count), (1, 14)]
    seen = iter(pages)
    assert all(step in seen for step in expected) and pages[-1] == expected[-1], pages
    w, h, px = ppm(shot)
    assert (w, h) == size
    assert px.count(b'\xff\x99\x88') > 10, 'missing fault heading'
    print(f'ok {w}x{h}: confined, pagination, empty, reset, diagnostic, fault and Probe')


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    image = build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    install.env()
    install.DIR = str(OUT)
    os.environ['TOS_RELEASE'] = '1'
    os.environ['TOS_QEMU_ARGS_BASE'] = base
    install.blank(DISK, '512M')
    install.need(install.source_boot(DISK, image=image, install_profile=b'modern\n'),
                 'install: done', 'r=1')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=gui36,drive=nv0')
    for scale, display, size in [(1, None, (1280, 800)), (2, b'1920x1080\n', (1920, 1080))]:
        shot = OUT / f'scale{scale}.ppm'
        shot.unlink(missing_ok=True)
        log = run_kernel.run(timeout=90, keys=scenario(shot), ready=('session', 1),
                             image=image, boot_profile=b'modern\n', boot_display=display)
        (OUT / f'scale{scale}.log').write_text(log, encoding='utf-8', newline='\n')
        if 'refused: CPU lacks' in log:
            raise SystemExit(2)
        check(log, shot, size, scale == 1)


if __name__ == '__main__':
    main()
