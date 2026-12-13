"""Build every distribution, check AD18 packages and compile outside the checkout.
With --boot <directory> install the distribution on a fresh QEMU disk and boot twice.
With --first-use <directory> exercise GUI53 at both scales on disposable copies.
"""
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from unittest import TestCase

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import app_export
import distribution as dist


def scale_two(disk):
    """Add Display.TXT to the fresh installer FAT32 ESP, never the host ESP."""
    import check_install as ci
    with disk.open('r+b') as f:
        start = ci.parts_ok(f, disk.stat().st_size // ci.BLK)[0][1]
        bs = ci.read_blocks(f, start, 1)
        reserved, = struct.unpack_from('<H', bs, 14)
        size, root = struct.unpack_from('<I4xI', bs, 36)
        fat = start + reserved
        data = fat + 2 * size
        ci.fat_read(f, start)  # validates sector geometry and both FATs
        directory = ci.read_blocks(f, data + root - 2, 1)
        slot = next(i for i in range(0, ci.BLK, 32) if not directory[i])
        table = ci.read_blocks(f, fat, size)
        cluster = next(i for i in range(2, 65535) if not any(table[4 * i:4 * i + 4]))
        mode = b'1920x1080\n'
        for copy in (fat, fat + size):
            f.seek(copy * ci.BLK + 4 * cluster)
            f.write(struct.pack('<I', 0x0fffffff))
        f.seek((data + cluster - 2) * ci.BLK)
        f.write(mode)
        f.seek((data + root - 2) * ci.BLK + slot)
        f.write(struct.pack('<11sB14xHI', b'DISPLAY TXT', 32, cluster, len(mode)))
        assert ci.fat_read(f, start)([b'DISPLAY TXT']) == mode


def interrupted_image(directory, tmp):
    """Boot the fault fixture separately. Leave the installed slot unchanged."""
    modern = tmp / 'Modern'
    modern.mkdir()
    subprocess.run(['rustc', *dist.guest_sdk.FLAGS, '-C', 'opt-level=z',
                    '--cfg', 'distribution', '--cfg', 'session_interrupted',
                    '-o', modern / 'Session.ELF', dist.ROOT / 'tools/apps/session.rs'],
                   env=dict(os.environ, TOS_PACKAGES=str(directory / 'packages/packages.rs')), check=True)
    image = tmp / 'cut.img'
    image.write_bytes(dist.mkimage.build_image([str(tmp)]))
    return str(image)


def verify_files(disk, retry):
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(disk, tmp)
        files = Path(tmp) / 'Modern/Files'
        assert (files / 'Base-shell/App.XFILE').is_file()
        assert not (files / 'Base-shell/Pending.XFILE').exists()
        if retry:
            assert (files / 'Base-Logs/App.XFILE').read_bytes() == b'private'
            assert (files / 'Sample/hello.txt').read_bytes() == b'keep me'
        else:
            assert (files / 'Sample/hello.txt').read_bytes().startswith(b'Welcome to Eve!')
            assert (files / 'Sample/notes.txt').read_bytes() == b'offline'


def first_use(directory, disk, args, packages):
    import run_kernel
    from test_install import need
    if 'Edit' not in packages:
        raise SystemExit('expected desktop or developer')
    work = disk.with_name('first-use.img')
    out = disk.parent / directory.name
    out.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        fixture = interrupted_image(directory, Path(tmp))
        for scale in (1, 2):
            def capture(name):
                path = out / f'{name}-{scale}.ppm'
                path.unlink(missing_ok=True)
                return f'\x01\x02screendump {path.as_posix()}\n'

            for retry in (False, True):
                work.unlink(missing_ok=True)
                shutil.copyfile(disk, work)
                if scale == 2:
                    scale_two(work)
                installed = args.replace(disk.as_posix(), work.as_posix())
                ready = ('proc 1: ready session', 1)
                quit_vm = '\x01\x02quit\n'
                if retry:
                    os.environ['TOS_QEMU_ARGS'] = installed.replace(',bootindex=0', '').replace('-machine q35 ', '')
                    log = run_kernel.run(timeout=180, image=fixture, boot_profile=b'modern\n',
                                         boot_display=b'1920x1080\n' if scale == 2 else None,
                                         ready=ready, keys='\x02sendkey meta_l-spc\n' + capture('empty') + quit_vm)
                    need(log, 'setup interrupted before install', 'shell notice No tools. Reboot to retry setup',
                         'shell launcher:', f'scale {scale},')
                    assert 'app install:' not in log
                    assert any(line.rstrip() == 'shell launcher:' for line in log.splitlines())
                os.environ['TOS_QEMU_ARGS'] = installed
                keys = '\x01cd Sample\nEdit hello.txt\n'
                if retry:
                    keys += capture('recovered')
                else:
                    keys += ('\x01\x02sendkey esc\n\x01Edit notes.txt\n\x01offline'
                             '\x02sendkey ctrl-s\n' + capture('saved'))
                log = run_kernel.run(timeout=180, esp=False, ready=ready, keys=keys + quit_vm)
                need(log, 'select: starting slot A', f'scale {scale},', 'proc 1: start-up Term',
                     'open /Sample/hello.txt line 1 col 1',
                     'shell notice Logs missing: check Base-Logs' if retry else 'saved /Sample/notes.txt 7 bytes')
                expected = packages - ({'Logs'} if retry else set())
                assert sorted(line.split()[2] for line in log.splitlines()
                              if line.startswith('app install:')) == sorted(expected)
                verify_files(work, retry)
                print(f'ok: scale {scale} {"recovery" if retry else "first use"}')


def boot(directory, feature=False):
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
    if feature:
        optional = set(' '.join(dist.OPTIONAL.values()).split())
        return first_use(directory, Path(disk), os.environ['TOS_QEMU_ARGS'], {p.stem for p in packages} - optional)
    sample = (directory / 'packages/Edit.XFILE').is_file()
    for first in [True, False]:
        if not modern:
            log = run_kernel.run(timeout=180, esp=False, keys='\x02quit\n', ready=('Adam serves', 1))
            install.need(log, 'boot profile: compatibility', 'Adam serves')
            continue
        keys = '\x01cat Sample/hello.txt > proof.txt\n' if sample and first else ''
        log = run_kernel.run(timeout=180, keys=keys + '\x01\x02quit\n', ready=('proc 1: ready session', 1), esp=False)
        install.need(log, 'modern: session supervisor', 'proc 1: start-up Term', 'win 1 open', 'ready session')
        if any(s in log for s in ('panic', ' missing:', 'No tools.', 'more apps than the launcher lists')):
            raise SystemExit(log[-4000:])
        for path in packages:
            optional = any(path.stem in names.split() for names in dist.OPTIONAL.values())
            if (f'app install: {path.stem} version 1' in log) != (first and not optional):
                raise SystemExit(f'unexpected install state for {path.stem}')
        print('ok: fresh installation' if first else 'ok: reboot without reinstalling')
    if modern and sample:
        with tempfile.TemporaryDirectory() as tmp:
            app_export.extract(disk, tmp)
            files = Path(tmp) / 'Modern/Files'
            assert (files / 'proof.txt').read_bytes() == (files / 'Sample/hello.txt').read_bytes()
            print('ok: cat output persisted across reboot')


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
            if apps:
                # Check the actual supervisor payload independently of the
                # package directory, which also contains optional commands.
                session = (dest / 'overlay/Modern/Session.ELF').read_bytes()
                bundled = {p.stem for p in (dest / 'packages').glob('*.XFILE') if p.read_bytes() in session}
                assert bundled == expected
                if profile == 'minimal':
                    assert bundled == {'Term', 'shell'}
                else:
                    assert {'Term', 'shell', 'Edit', 'pwd', 'ls', 'cp', 'mkdir', 'cat', 'grep', 'Logs'} <= bundled
                assert b'setup interrupted before install' not in session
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
    if len(sys.argv) == 3 and sys.argv[1] in ('--boot', '--first-use'):
        boot(Path(sys.argv[2]).resolve(), sys.argv[1] == '--first-use')
    elif len(sys.argv) == 1:
        check()
    else:
        raise SystemExit(__doc__)
