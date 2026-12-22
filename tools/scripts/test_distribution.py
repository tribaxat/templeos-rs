"""Build every distribution, check AD18 packages and compile outside the checkout.
With --boot <directory> install the distribution on a fresh QEMU disk and boot twice.
With --first-use <directory> exercise GUI53 at both scales on disposable copies.
"""
import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from unittest import TestCase
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import app_export
import distribution as dist
import check_install as ci


def scratch(path, *, folder=False):
    """Reject redirects and non-files before removing or creating test outputs."""
    full = dist.ROOT / path
    if (not full.is_relative_to(dist.ROOT / 'target/install') or full.resolve() != full
            or full.is_symlink() or (full.exists() and not (full.is_dir() if folder else full.is_file()))):
        raise SystemExit(f'refused unsafe scratch path: {path}')
    return full


def preflight(directory, feature, desktop):
    """Validate the entire selected output set before creating even the install directory."""
    disk = Path('target/install/distribution.img')
    scratch(disk.parent, folder=True)
    scratch(disk)
    work = disk.with_name('first-use.img')
    shots = {}
    if feature:
        scratch(work)
        if desktop:
            out = disk.parent / 'screenshots' / directory.name
            scratch(out.parent, folder=True)
            scratch(out, folder=True)
            for scale in (1, 2):
                for name in ('launcher', 'recovered', 'saved', 'reopened', 'removed'):
                    if name == 'removed' and scale == 2:
                        continue
                    path = out / f'{name}-{scale}.ppm'
                    scratch(path)
                    shots[name, scale] = path
    return disk, work, shots


def check_payload(disk, ram):
    with disk.open('rb') as f:
        header, why = ci.verify_slot(f, ci.SLOT_A)
    if not header:
        raise SystemExit(f'invalid installed slot A: {why}')
    if header['image_sha'] != hashlib.sha256(ram.read_bytes()).hexdigest():
        raise SystemExit('installed slot A differs from the bundle RAM disk')


def scale_two(disk):
    """Add Display.TXT to the fresh installer FAT32 ESP, never the host ESP."""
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


def first_use(directory, disk, args, packages, work, shots):
    import run_kernel
    import test_ad8_install
    from test_install import need
    desktop = 'Edit' in packages
    with tempfile.TemporaryDirectory() as tmp:
        fixtures = {stage: interrupted_image(directory, Path(tmp), stage)
                    for stage in ('interrupted', 'committed', 'removed') if desktop}
        package = (directory / 'packages/shell.XFILE').read_bytes()
        launcher = 'shell launcher:' + (' AgentPanel' if 'AgentPanel' in packages else '')
        installed = args.replace(disk.as_posix(), work.as_posix())
        ready = ('proc 1: ready session', 1)
        quit_vm = '\x01\x02quit\n'
        for scale in (1, 2):
            def capture(name):
                path = shots[name, scale]
                scratch(path.parent, folder=True).mkdir(parents=True, exist_ok=True)
                scratch(path).unlink(missing_ok=True)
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
                log = run_kernel.run(timeout=180, esp=False, image=str(directory / 'TempleOS.IMG'),
                                     ready=ready, keys=keys + quit_vm)
                need(log, 'select: starting slot A', 'boot profile: modern', f'scale {scale},',
                     'modern: session supervisor /Modern/Session.ELF', 'proc 1: start-up Term')
                return log

            for retry in (False, True):
                target = scratch(work)
                target.unlink(missing_ok=True)
                shutil.copyfile(dist.ROOT / disk, target)
                if scale == 2:
                    scale_two(target)
                if not desktop:
                    log = boot_installed('')
                    assert sorted(line.split()[2] for line in log.splitlines()
                                  if line.startswith('app install:')) == sorted(packages)
                    assert 'app install:' not in boot_installed('')
                    print(f'ok: scale {scale} minimal first use and reboot')
                    break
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
                        # A regular file in the place of Modern/Apps has its own notice (#827).
                        saved = Path(tmp) / 'committed.img'
                        shutil.copyfile(target, saved)
                        test_ad8_install.flatten(target)
                        log = boot_installed('')
                        need(log, 'proc 1: shell blocked: check Modern/Apps', 'blocked: check Modern/Apps')
                        assert 'app install:' not in log and 'move Base-shell' not in log
                        shutil.copyfile(saved, target)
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


def install_bundle(directory, disk, base):
    import run_kernel
    import test_release as release
    ram = directory / 'TempleOS.IMG'
    medium = directory / 'Boot.img'
    with tempfile.TemporaryDirectory(dir=release.media.TARGET) as tmp:
        root = Path(tmp)
        if not medium.exists():
            # GUI31 and image-only builds supply just the distribution RAM disk.
            shutil.copyfile(ram, root / ram.name)
            release.media.build(bundle=root)
            medium = root / 'Boot.img'
        source, target = [p.resolve().relative_to(release.media.TARGET).as_posix() for p in (medium, disk)]
        if any(c.isspace() or c == ',' for c in source + target):
            raise SystemExit('expected local QEMU image paths without commas or spaces')
        with medium.open('rb') as f:
            files = release.read_medium(f)
        if files.pop('TempleOS.IMG') != ram.read_bytes():
            raise SystemExit('boot medium and distribution RAM disk differ')
        for name, data in files.items():
            path = root / name
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_bytes(data)
        os.environ['TOS_QEMU_ARGS'] = (
            f'{base} -cpu host -nic none -drive file=target/{source},format=raw,if=none,id=src,snapshot=on '
            f'-device ide-hd,drive=src,bootindex=0 -drive file=target/{target},format=raw,if=none,id=nv0 '
            '-device nvme,serial=ad27,drive=nv0')
        keys = release.MENU + release.INSTALL_DISK_ONE + release.QUIT_VM
        log = run_kernel.run(timeout=180, esp=False, image=str(ram), keys=keys, ready=('select', 0))
        release.require(all(s in log for s in ('Try Eve', 'boot profile: modern', 'hand-over: live, installer=true',
                                               'modern: session supervisor /Modern/Live.ELF', 'install: done'))
                        and 'Try Adam' not in log and 'panic' not in log, log[-3000:])
        release.check.check(disk, root / 'EFI/TOS/KERNEL.EFI', ram)
        check_payload(disk, ram)


def boot(directory, feature=False):
    import test_install as install
    import run_kernel
    packages = list((directory / 'packages').glob('*.XFILE'))
    if not (directory / 'TempleOS.IMG').is_file():
        raise SystemExit('expected a distribution directory with TempleOS.IMG')
    if not packages or not all((directory / 'overlay/Modern' / name).is_file()
                               for name in ('Session.ELF', 'Live.ELF')):
        raise SystemExit('expected installed and live supervisors and packages')
    optional = set(' '.join(dist.OPTIONAL.values()).split())
    expected = {p.stem for p in packages} - optional
    disk, work, shots = preflight(directory, feature, 'Edit' in expected)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    install.env()
    os.environ['TOS_RELEASE'] = '1'
    scratch(disk.parent, folder=True).mkdir(parents=True, exist_ok=True)
    install.blank(scratch(disk), '512M')
    install_bundle(directory, dist.ROOT / disk, base)
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -cpu host -machine q35 -smp 1 -nic none '
                                   f'-drive file={disk.as_posix()},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=dist0,drive=nv0,bootindex=0')
    if feature:
        return first_use(directory, disk, os.environ['TOS_QEMU_ARGS'], expected, work, shots)
    sample = (directory / 'packages/Edit.XFILE').is_file()
    for first in [True, False]:
        keys = '\x01cat Sample/hello.txt > proof.txt\n' if sample and first else ''
        log = run_kernel.run(timeout=180, image=str(directory / 'TempleOS.IMG'), keys=keys + '\x01\x02quit\n',
                             ready=('proc 1: ready session', 1), esp=False)
        install.need(log, 'select: starting slot A', 'boot profile: modern', 'modern: session supervisor /Modern/Session.ELF',
                     'proc 1: start-up Term', 'win 1 open', 'ready session')
        if any(s in log for s in ('panic', ' missing:', 'No tools.')):
            raise SystemExit(log[-4000:])
        installed = sorted(line for line in log.splitlines() if line.startswith('app install:'))
        if installed != (sorted(f'app install: {name} version {2 if name == "wasi" else 1}' for name in expected) if first else []):
            raise SystemExit(f'unexpected installs: {installed}')
        print('ok: fresh installation' if first else 'ok: reboot without reinstalling')
    if sample:
        with tempfile.TemporaryDirectory() as tmp:
            app_export.extract(disk, tmp)
            files = Path(tmp) / 'Modern/Files'
            assert (files / 'proof.txt').read_bytes() == (files / 'Sample/hello.txt').read_bytes()
            print('ok: cat output persisted across reboot')


def check_install_inputs():
    import test_install as install
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        folder = root / 'target/install'
        disk = folder / 'distribution.img'
        bundle = root / 'first-use.img'
        for name in ('TempleOS.IMG', 'packages/Edit.XFILE', 'overlay/Modern/Session.ELF', 'overlay/Modern/Live.ELF'):
            path = bundle / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        work = folder / 'first-use.img'
        out = folder / 'screenshots' / bundle.name
        module = sys.modules[__name__]
        with (patch.object(dist, 'ROOT', root), patch.dict(os.environ),
              patch.object(install, 'blank') as blank, patch.object(module, 'install_bundle') as submit,
              patch.object(module, 'first_use') as exercise):
            resolve = Path.resolve
            _, _, selected = preflight(bundle, True, True)
            with patch.object(Path, 'mkdir') as mkdir, patch.object(Path, 'unlink') as unlink:
                for bad in (folder, disk, work, out.parent, out, *(root / p for p in selected.values())):
                    def redirected(path):
                        return root / 'outside' if path == bad else resolve(path)
                    with patch.object(Path, 'resolve', redirected):
                        with TestCase().assertRaisesRegex(SystemExit, 'unsafe scratch'):
                            boot(bundle, True)
                mkdir.assert_not_called()
                unlink.assert_not_called()
            assert not folder.exists()
            disk.mkdir(parents=True)
            with TestCase().assertRaisesRegex(SystemExit, 'unsafe scratch'):
                boot(bundle, True)
            disk.rmdir()
            disk.write_bytes(b'keep')
            with patch.object(Path, 'resolve', side_effect=[folder, root / 'outside.img']):
                with TestCase().assertRaisesRegex(SystemExit, 'unsafe scratch'):
                    boot(bundle, True)
            work.mkdir()
            with TestCase().assertRaisesRegex(SystemExit, 'unsafe scratch'):
                boot(bundle, True)
            work.rmdir()
            blank.assert_not_called()
            submit.assert_not_called()
            exercise.assert_not_called()
            assert disk.read_bytes() == b'keep'
            boot(bundle, True)
            blank.assert_called_once_with(disk, '512M')
            submit.assert_called_once()
            exercise.assert_called_once()
            copy, shots = exercise.call_args.args[-2:]
            assert root / copy == work and len(shots) == 9
            assert all(root / path.parent == out for path in shots.values())

        ram = root / 'TempleOS.IMG'
        ram.write_bytes(b'one')
        # Compact slot with a valid header and all three payload digests.
        with patch.multiple(ci, SLOT_A=0, MANIFEST_AT=1, KERNEL_AT=2, IMAGE_AT=3):
            parts = [b'manifest', b'kernel', b'one']
            disk.write_bytes(ci.slot_header(1, parts[0], b'', *parts[1:]) +
                             b''.join(part.ljust(ci.BLK, b'\0') for part in parts))
            check_payload(disk, ram)
            ram.write_bytes(b'two')
            with TestCase().assertRaisesRegex(SystemExit, 'differs from the bundle'):
                check_payload(disk, ram)


def check_notices():
    """The file matches what ships. A stale, unknown or textless library is refused."""
    notices = dist.notices
    notices.check()
    text = notices.FILE.read_text(encoding='utf-8')
    crates = {(name, version): licence for name, version, licence in notices.ROW.findall(text)}
    mpl, spin = (next(key for key in crates if key[0] == name) for name in ('ucs2', 'spin'))
    assert crates[mpl] == 'MPL-2.0' and 'Mozilla Public License' in text and 'Bitstream Vera' in text
    assert notices.problems(text, crates) == []
    assert notices.external('spin v0.9.9|MIT (*)') == ('spin', '0.9.9', 'MIT')
    assert notices.external(f'klib v0.1.0 ({dist.ROOT / "klib"})|') is None
    for foreign in ('(https://example.org/x?rev=1#abc)', '(C:/elsewhere/x)', f'({dist.ROOT}-other/x)'):
        with TestCase().assertRaisesRegex(SystemExit, 'not from crates.io'):
            notices.external(f'x v1.0.0 {foreign}|MIT')
    other = {**crates, ('added', '1.0.0'): 'MIT', mpl: 'GPL-3.0'}
    del other[spin]
    assert [line.split(':')[0] for line in notices.problems(text, other)] == ['missing', 'no longer ships', 'licence changed']
    with patch.object(notices, 'shipped', return_value=other):
        with TestCase().assertRaisesRegex(SystemExit, '(?s)stale.*missing: added 1.0.0'):
            notices.check()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for name in ('Apache-2.0.txt', 'LLVM-exception.txt', 'Unicode-3.0.txt', 'fonts.txt'):
            (root / name).write_text(f'text of {name}', encoding='utf-8')
        crate = root / 'crate'
        crate.mkdir()

        def compose(licence):
            return notices.compose({('demo', '1.0.0'): licence}, {('demo', '1.0.0'): crate}, root, root / 'fonts.txt')

        assert '  demo 1.0.0  MIT OR Apache-2.0' in compose('MIT OR Apache-2.0')
        with TestCase().assertRaisesRegex(SystemExit, 'no licence file'):
            compose('MIT')
        for unknown in ('GPL-3.0', 'Apache-2.0 AND GPL-2.0', ''):
            with TestCase().assertRaisesRegex(SystemExit, 'needs a decision'):
                compose(unknown)
        (crate / 'LICENSE').write_text('Copyright Demo', encoding='utf-8')
        (crate / 'NOTICE').write_text('Demo notice', encoding='utf-8')
        assert 'Copyright Demo' in compose('MIT') and 'Demo notice' in compose('MIT OR Apache-2.0')


def check():
    check_notices()
    check_install_inputs()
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
        notice = dist.notices.FILE.read_bytes()
        assert (kit / dist.notices.FILE.name).read_bytes() == notice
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
        assert set(dist.PROFILES) == {'minimal', 'desktop', 'developer'}
        rejected = subprocess.run([sys.executable, '-I', HERE / 'distribution.py', 'compatibility', 'x'],
                                  capture_output=True, text=True)
        assert rejected.returncode == 2 and 'invalid choice' in rejected.stderr
        for profile, apps in dist.PROFILES.items():
            dest = Path(tmp) / profile
            dest.mkdir()
            dist.produce(profile, dest)
            assert (dest / dist.notices.FILE.name).read_bytes() == notice
            assert notice in (dest / 'TempleOS.IMG').read_bytes(), 'the image lacks the licence notices'
            expected = {name for names in apps.values() for name in names.split()}
            # Tasks opens by shortcut only.
            listed = expected - {'Tasks'}
            assert len(listed) <= 17
            if profile == 'developer':
                assert len(listed) == 17 and {'Settings', 'Tasks', 'Files'} <= expected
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
                assert ('Icon.RAW' in members) == (path.stem in {'Edit', 'Files', 'Term', 'AgentPanel'})
                if path.stem == 'Edit':
                    # A manual AD18 update has a higher version than the bundled package.
                    update = dist.xfile.binary('Edit', 2, members['App.ELF'], opens=['rs', 'txt', 'md'],
                                               icon=members['Icon.RAW'])
                    manifest = dict(app_export.unpack(update))['App.TXT']
                    assert b'version=1\n' in members['App.TXT']
                    assert manifest == members['App.TXT'].replace(b'version=1\n', b'version=2\n')
                assert (b'memory=1024\n' in members['App.TXT']) == (path.stem == 'wasi')
                assert (b'\nversion=2\n' in members['App.TXT']) == (path.stem == 'wasi')
            live = (dest / 'overlay/Modern/Live.ELF').read_bytes()
            installer = (dest / 'Install.XFILE').read_bytes()
            assert installer in live and installer not in session
            assert {p.stem for p in files if p.read_bytes() in live} == (
                bundled & set(' '.join(dist.DESKTOP.values()).split()))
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
