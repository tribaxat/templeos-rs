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


def interrupted_image(directory, tmp, stage):
    """Boot the fault fixture separately. Leave the installed slot unchanged."""
    overlay = tmp / stage
    modern = overlay / 'Modern'
    shutil.copytree(directory / 'overlay/Modern', modern)
    product = ['--cfg', 'session_product'] if (modern / 'AgentPanel.ELF').exists() else []
    subprocess.run(['rustc', *dist.guest_sdk.FLAGS, '-C', 'opt-level=z',
                    '--cfg', 'distribution', '--cfg', 'session_' + stage, *product,
                    '-o', modern / 'Session.ELF', dist.ROOT / 'tools/apps/session.rs'],
                   env=dict(os.environ, TOS_PACKAGES=str(directory / 'packages/packages.rs')), check=True)
    image = tmp / (stage + '.img')
    image.write_bytes(dist.mkimage.build_image([str(overlay)]))
    return str(image)


def check_pending(files, package, committed):
    pending = files / 'Base-shell/Pending.XFILE'
    assert pending.is_file() and pending.read_bytes() == package
    assert not (files / 'Base-shell/App.XFILE').exists()
    shell = files.parent / 'Apps/shell'
    if committed:
        assert (shell / 'App.ELF').read_bytes() == dict(app_export.unpack(package))['App.ELF']
    else:
        assert not shell.exists()


def verify_files(disk, retry, package, stage=None):
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(disk, tmp)
        files = Path(tmp) / 'Modern/Files'
        if stage in ('interrupted', 'committed'):
            check_pending(files, package, stage == 'committed')
        else:
            assert (files / 'Base-shell/App.XFILE').read_bytes() == package
            assert not (files / 'Base-shell/Pending.XFILE').exists()
            if stage == 'removed':
                assert not (files.parent / 'Apps/shell').exists()
        if retry:
            assert (files / 'Original').read_bytes() == b'private'
            assert (files / 'Setup0/keep').read_bytes() == b'original'
            assert (files / 'Setup62').is_dir() and not (files / 'Setup63').exists()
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
        fixtures = {stage: interrupted_image(directory, Path(tmp), stage)
                    for stage in ('interrupted', 'committed', 'removed')}
        package = (directory / 'packages/shell.XFILE').read_bytes()
        launcher = 'shell launcher:' + (' AgentPanel' if 'AgentPanel' in packages else '')
        installed = args.replace(disk.as_posix(), work.as_posix())
        ready = ('proc 1: ready session', 1)
        quit_vm = '\x01\x02quit\n'
        for scale in (1, 2):
            def capture(name):
                path = out / f'{name}-{scale}.ppm'
                path.unlink(missing_ok=True)
                return f'\x01\x02screendump {path.as_posix()}\n'

            def fixture(stage, keys=''):
                os.environ['TOS_QEMU_ARGS'] = installed.replace(',bootindex=0', '').replace('-machine q35 ', '')
                log = run_kernel.run(timeout=180, image=fixtures[stage], boot_profile=b'modern\n',
                                     boot_display=b'1920x1080\n' if scale == 2 else None,
                                     ready=ready, keys=keys + quit_vm)
                need(log, f'scale {scale},', 'proc 1: ready session')
                verify_files(work, True, package, stage)
                return log

            def boot_installed(keys):
                os.environ['TOS_QEMU_ARGS'] = installed
                log = run_kernel.run(timeout=180, esp=False, ready=ready, keys=keys + quit_vm)
                need(log, 'select: starting slot A', f'scale {scale},', 'proc 1: start-up Term')
                return log

            for retry in (False, True):
                work.unlink(missing_ok=True)
                shutil.copyfile(disk, work)
                if scale == 2:
                    scale_two(work)
                expected = packages.copy()
                if retry:
                    log = fixture('interrupted', '\x02sendkey meta_l-spc\n' + capture('launcher'))
                    need(log, 'setup scratch controls passed', 'setup interrupted before install',
                         'shell notice shell: check drive C and reboot')
                    assert 'app install:' not in log
                    assert [s.rstrip() for s in log.splitlines() if s.startswith('shell launcher:')] == [launcher]
                    expected.remove('Logs')
                    if scale == 1:
                        log = fixture('committed')
                        need(log, 'setup interrupted after install', 'app install: shell version 1')
                        expected.remove('shell')
                keys = '\x01cd Sample\nEdit hello.txt\n'
                if retry:
                    keys += capture('recovered')
                else:
                    keys += ('\x01\x02sendkey esc\n\x01Edit notes.txt\n\x01offline'
                             '\x02sendkey ctrl-s\n' + capture('saved'))
                log = boot_installed(keys)
                need(log, 'open /Sample/hello.txt line 1 col 1',
                     'shell notice Logs missing: move Base-Logs aside' if retry else 'saved /Sample/notes.txt 7 bytes')
                assert sorted(line.split()[2] for line in log.splitlines()
                              if line.startswith('app install:')) == sorted(expected)
                verify_files(work, retry, package)
                if not retry:
                    log = boot_installed('\x01Edit Sample/notes.txt\n' + capture('reopened'))
                    need(log, 'open /Sample/notes.txt line 1 col 1')
                    assert 'app install:' not in log
                    verify_files(work, False, package)
                elif scale == 1:
                    log = fixture('removed', capture('removed'))
                    need(log, 'setup removed shell', 'Logs missing: move Base-Logs aside',
                         'shell notice shell missing: move Base-shell aside')
                    assert 'app install:' not in log
                    log = boot_installed('')
                    need(log, 'shell notice shell missing: move Base-shell aside')
                    assert 'app install:' not in log
                    verify_files(work, True, package, 'removed')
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
    for endings in ['rs', '', None, b'rs', {'rs'}, [None], [[]], ('rs', 'rs'), ('TXT',),
                    ('',), ('toolong99',), tuple('123456789')]:
        with TestCase().assertRaises(SystemExit):
            dist.xfile.binary('Edit', 1, b'x', opens=endings)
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
        # A boot that only logs the interruption must fail the disk oracle.
        files = Path(tmp) / 'Files'
        (files / 'Base-shell').mkdir(parents=True)
        with TestCase().assertRaises(AssertionError):
            check_pending(files, data, False)
        pending = files / 'Base-shell/Pending.XFILE'
        pending.write_bytes(data[:-1])
        with TestCase().assertRaises(AssertionError):
            check_pending(files, data, False)
        pending.write_bytes(data)
        check_pending(files, data, False)
        assert hello['App.TXT'].startswith(b'name=Hello\nabi=1\nversion=2\n')
        tree = Path(tmp) / 'base'
        tree.mkdir()
        for profile, apps in dist.PROFILES.items():
            dest = Path(tmp) / profile
            dest.mkdir()
            dist.produce(profile, dest, tree)
            expected = {name for names in apps.values() for name in names.split()}
            # Tasks opens by shortcut only.
            listed = expected - {'Tasks'}
            assert len(listed) <= 17
            if profile == 'developer':
                assert len(listed) == 17 and {'Settings', 'Tasks', 'Files'} <= expected
            if apps:
                # Check the actual supervisor payload independently of the
                # package directory, which also contains optional commands.
                session = (dest / 'overlay/Modern/Session.ELF').read_bytes()
                bundled = {p.stem for p in (dest / 'packages').glob('*.XFILE') if p.read_bytes() in session}
                assert bundled == expected
                if profile == 'minimal':
                    assert bundled == {'Term', 'shell'}
                else:
                    assert {'Term', 'shell', 'Edit', 'pwd', 'ls', 'cp', 'mkdir', 'cat', 'grep', 'Logs',
                            'Settings', 'Tasks', 'Files'} <= bundled
                assert b'setup interrupted before install' not in session
            for app in apps:
                expected.update(dist.OPTIONAL.get(app, '').split())
            files = list((dest / 'packages').glob('*.XFILE'))
            assert {f.stem for f in files} == expected
            for path in files:
                members = dict(app_export.unpack(path.read_bytes()))
                assert members['App.TXT'].startswith(f'name={path.stem}\nabi=1\n'.encode())
                assert members['App.ELF'].startswith(b'\x7fELF')
                endings = [line for line in members['App.TXT'].splitlines() if line.startswith(b'opens=')]
                assert endings == ([b'opens=rs,txt,md'] if path.stem == 'Edit' else [])
                if path.stem == 'Edit':
                    # A manual AD18 update has a higher version than the bundled package.
                    update = dist.xfile.binary('Edit', 2, members['App.ELF'], opens=['rs', 'txt', 'md'])
                    manifest = dict(app_export.unpack(update))['App.TXT']
                    assert b'version=1\n' in members['App.TXT']
                    assert manifest == members['App.TXT'].replace(b'version=1\n', b'version=2\n')
                assert (b'memory=1024\n' in members['App.TXT']) == (path.stem == 'wasi')
            assert (dest / 'overlay/Modern/Session.ELF').exists() == bool(apps)
            for name in ('Agent', 'AgentPanel', 'wasi', 'build', 'Settings'):
                image = dest / 'overlay/Modern' / (name + '.ELF')
                fixed = ('desktop', 'developer') if name == 'Settings' else ('developer',)
                assert image.exists() == (profile in fixed)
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
