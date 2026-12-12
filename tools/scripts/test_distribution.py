"""Build every distribution, check AD18 packages and compile outside the checkout.
With --boot <directory> install the distribution on a fresh QEMU disk and boot twice.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest import TestCase

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import app_export
import distribution as dist


def boot(directory):
    import test_install as install
    import run_kernel
    packages = list((directory / 'packages').glob('*.XFILE'))
    if not (directory / 'TempleOS.IMG').is_file():
        raise SystemExit('expected a distribution directory with TempleOS.IMG')
    modern = (directory / 'overlay/Modern/Session.ELF').is_file()
    if modern != bool(packages):
        raise SystemExit('incomplete distribution: session and package set must be present together')
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    install.env()
    os.environ['TOS_RELEASE'] = '1'
    Path(install.DIR).mkdir(parents=True, exist_ok=True)
    disk = 'target/install/distribution.img'
    install.blank(disk, '512M')
    ram = directory / 'TempleOS.IMG'
    medium = directory / 'Boot.img'
    if medium.exists():
        import test_release
        test_release.install_medium(medium, ram, dist.ROOT / disk, base)
    else:
        profile = b'modern\n' if modern else b'compatibility\n'
        log = install.source_boot(disk, image=str(ram), boot_profile=b'compatibility\n', install_profile=profile)
        install.need(log, 'install: done', 'r=1')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -cpu host -machine q35 -smp 1 -nic none '
                                   f'-drive file={disk},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=dist0,drive=nv0,bootindex=0')
    for first in [True, False]:
        if not modern:
            log = run_kernel.run(timeout=180, esp=False, keys='\x02quit\n', ready=('Adam serves', 1))
            install.need(log, 'boot profile: compatibility', 'Adam serves')
            continue
        log = run_kernel.run(timeout=180, keys='\x01\x02quit\n', ready=('proc 1: ready session', 1), esp=False)
        install.need(log, 'modern: session supervisor', 'proc 1: start-up Term', 'win 1 open', 'ready session')
        if any(s in log for s in ('panic', 'Cannot install', 'more apps than the launcher lists')):
            raise SystemExit(log[-4000:])
        for path in packages:
            optional = any(path.stem in names.split() for names in dist.OPTIONAL.values())
            if (f'app install: {path.stem} version 1' in log) != (first and not optional):
                raise SystemExit(f'unexpected install state for {path.stem}')
        print('ok: fresh installation' if first else 'ok: reboot without reinstalling')


def check():
    for args in [('bad/name', 1, b'x'), ('bad.Z', 1, b'x'), ('Test', 0, b'x'),
                 ('Test', 1, b'x', 15), ('Test', 1, bytes(4 << 20))]:
        with TestCase().assertRaises(SystemExit):
            dist.xfile.binary(*args)
    data = dist.xfile.binary('Test', 1, b'x')
    with TestCase().assertRaises(SystemExit):
        app_export.unpack(data[:-1] + b'!')
    with tempfile.TemporaryDirectory() as tmp:
        kit = Path(tmp) / 'kit'
        dist.export(kit, dist.DEVELOPER)
        for source in ('sdk/Hello.rs', 'apps/edit.rs'):
            subprocess.run([sys.executable, '-I', 'build.py', source, 'app.ELF'], cwd=kit, check=True)
            assert (kit / 'app.ELF').read_bytes().startswith(b'\x7fELF')
        assert not list(kit.rglob('*klib*.rlib'))
        subprocess.run([sys.executable, '-I', 'build.py', 'sdk/Hello.rs', 'Hello.XFILE', '--version', '2'],
                       cwd=kit, check=True)
        hello = dict(app_export.unpack((kit / 'Hello.XFILE').read_bytes()))
        assert hello['App.TXT'].startswith(b'name=Hello\nabi=1\nversion=2\n')
        tree = Path(tmp) / 'base'
        tree.mkdir()
        for profile, apps in dist.PROFILES.items():
            dest = Path(tmp) / profile
            dest.mkdir()
            dist.produce(profile, dest, tree)
            expected = {name for names in apps.values() for name in names.split()}
            assert len(expected) <= 16
            for app in apps:
                expected.update(dist.OPTIONAL.get(app, '').split())
            files = list((dest / 'packages').glob('*.XFILE'))
            assert {f.stem for f in files} == expected
            for path in files:
                members = dict(app_export.unpack(path.read_bytes()))
                assert members['App.TXT'].startswith(f'name={path.stem}\nabi=1\n'.encode())
                assert members['App.ELF'].startswith(b'\x7fELF')
                assert (b'memory=1024\n' in members['App.TXT']) == (path.stem == 'wasi')
            assert (dest / 'overlay/Modern/Session.ELF').exists() == bool(apps)
            for name in ('Agent', 'AgentPanel', 'wasi', 'build'):
                image = dest / 'overlay/Modern' / (name + '.ELF')
                assert image.exists() == (profile == 'developer')
                if image.exists():
                    package = dest / 'packages' / (name + '.XFILE')
                    assert image.read_bytes() == dict(app_export.unpack(package.read_bytes()))['App.ELF']
            assert not (dest / 'overlay/Modern/Run.TXT').exists()


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--boot':
        boot(Path(sys.argv[2]).resolve())
    elif len(sys.argv) == 1:
        check()
    else:
        raise SystemExit(__doc__)
