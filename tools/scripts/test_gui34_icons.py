"""GUI34 icons, legacy and malformed hints, refresh while Edit is open, at both scales."""
import os
from pathlib import Path
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_export
import xfile
import run_kernel
import test_gui55_keys as gui55
import test_gui56_pins as pins
from test_ad11_windows import mon
from test_display import ppm
from test_gui56_pins import key, wait
from tos_ref import ROOT

OUT = Path(ROOT, 'target', 'gui34')


def inputs(scale):
    def shot(name):
        return pins.dump(f'{name}{scale}.ppm')

    def launch(name):
        return (name + key('ret') + wait('proc 1: gui34 launch ' + name)
                + wait('win focus ') + '\x01')

    drawer = key('alt-spc') + wait('shell focus launcher')
    keys = wait('proc 1: gui34 ready') + drawer + shot('drawer') + launch('Edit') + shot('window')
    keys += mon('sendkey alt-tab 5000') + wait('win preview 1') + shot('switch') + wait('win focus 1')
    keys += key('r') + wait('proc 1: gui34 version 2') + shot('replace')
    keys += key('n') + wait('proc 1: gui34 version 3') + shot('remove')
    for name in ('Broken', 'Cut', 'Legacy'):
        keys += drawer + launch(name) + pins.panel(1) + key('ret') + wait('win focus 1')
    return keys + key('q')


def check(scale, size):
    for name in ('drawer', 'window', 'switch', 'replace', 'remove'):
        w, h, pixels = ppm(OUT / f'{name}{scale}.ppm')
        assert (w, h) == size and len(pixels) == w*h*3
        panel = pixels[-28*scale*w*3:]
        body = pixels[:-28*scale*w*3]
        paper = bytes.fromhex('e0f5ff')
        folder = bytes.fromhex('46b8ef')
        if name == 'drawer':
            assert paper in body and folder in body
        elif name == 'replace':
            assert folder in panel and folder in body and paper not in pixels
        elif name == 'remove':
            assert folder not in pixels and paper not in pixels
        else:
            assert paper in body and paper in panel, name
            if name == 'switch':
                assert body.count(paper) >= panel.count(paper) * 2


def product(directory):
    """Check the fresh drive left by test_distribution.py --boot against the built packages."""
    disk = Path(ROOT, 'target/install/distribution.img')
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(disk, tmp)
        for name in ('Edit', 'Files', 'Term'):
            package = (directory / 'packages' / (name + '.XFILE')).read_bytes()
            members = dict(xfile.unpack(package))
            assert members['App.TXT'].endswith(b'icon=Icon.RAW\n')
            assert members['Icon.RAW'] == Path(ROOT, 'desktop/src/win', name + '.raw').read_bytes()
            installed = Path(tmp, 'Modern/Apps', name)
            assert (installed / 'Icon.RAW').read_bytes() == members['Icon.RAW']
            assert app_export.export(disk, name, Path(tmp, name + '.XFILE')) == package
            print(f'GUI34 {name} installed artwork and export match')


def interrupted(args):
    # Version 1 was reinstalled from its export. Interrupt version 2 before commit.
    for mode, fault in [('cut', 'data'), ('recover', None)]:
        log = run_kernel.run(timeout=180, keys=None, image=pins.image(mode), boot_profile=b'modern\n',
                             ready=('modern', 1), qemu_args=args,
                             build_env={'KERNEL_NVME': 'qemu', 'KERNEL_JOURNAL_FAULT': fault},
                             finish_after=None if fault else 'proc 1: gui34 done',
                             shot=None if fault else str(OUT / 'recover.ppm'))
        (OUT / f'{mode}.log').write_text(log, encoding='utf-8', newline='\n')
        if fault:
            assert 'gui34 cutting install' in log and 'journal: fault data stops the machine' in log
        else:
            assert 'proc 1: gui34 pass' in log and 'win screen hash' in log
        assert 'gui34 fail' not in log
        print(f'GUI34 {mode} passed')


def main():
    if len(sys.argv) == 3 and sys.argv[1] == '--product':
        return product(Path(sys.argv[2]))
    OUT.mkdir(parents=True, exist_ok=True)
    # Use the pins harness's two image slots, disk builder and monitor paths.
    pins.OUT = gui55.OUT = str(OUT)
    pins.BUILDS = [(elf, 'tools/fixtures/gui34/icons.rs') for elf in ('Pins.ELF', 'Edit.ELF')]
    pins.build()
    for scale, size, display in [(1, (1280, 800), None), (2, (1920, 1080), b'1920x1080\n')]:
        for old in OUT.glob(f'*{scale}.ppm'):
            old.unlink()
        drive = gui55.disk().replace('serial=gui55', 'serial=gui34')
        base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
        start = time.monotonic()
        log = run_kernel.run(timeout=180, shot=str(OUT / f'end{scale}.ppm'), keys=inputs(scale),
                             ready=('modern', 1), image=pins.image('icons'), boot_profile=b'modern\n',
                             boot_display=display, finish_after='proc 1: gui34 done',
                             qemu_args=base + ' -smp 1 -nic none' + drive, build_env={'KERNEL_NVME': 'qemu'})
        (OUT / f'boot{scale}.log').write_text(log, encoding='utf-8', newline='\n')
        assert not any(word in log for word in ('fault 0x', 'halted', 'panic', 'gui34 fail'))
        assert 'proc 1: gui34 pass' in log and log.count(': gui34 running') == 4
        check(scale, size)
        print(f'GUI34 scale {scale} passed in {time.monotonic()-start:.1f}s')
    interrupted(base + ' -smp 1 -nic none' + drive)


if __name__ == '__main__':
    main()
