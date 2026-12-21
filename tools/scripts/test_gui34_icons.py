"""GUI34 icons, legacy and malformed hints, refresh while Edit is open, at both scales."""
import hashlib
import os
import shutil
import subprocess
from pathlib import Path
import sys
import tempfile
import time
import zlib
from unittest.mock import patch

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
        # The dedicated launch button is the rightmost 64 pixels before the margin.
        shield = b''.join(panel[3*(row*w-65*scale):3*(row*w-49*scale)] for row in range(1, 28*scale+1))
        assert bytes.fromhex('165688') in shield, 'Agent launch button has no winged shield'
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


def source_cases(image):
    """The compiler read Icon.RAW. Only an explicit source can satisfy its record."""
    art = Path(ROOT, 'desktop/src/win/Files.raw').read_bytes()
    inputs = [('Icon.RAW', art), ('main.rs', b'fn main() {}')]
    digest = '1' * 64 + ' 1'
    record = ('build 1\napp Edit 3\ntarget x86_64-unknown-none\nabi 1\nflags test\n'
              f'rustc {digest}\nwild {digest}\ndep sysroot/lib/core {digest}\n')
    for name, data in inputs:
        record += f'src {name} {len(data)} {zlib.crc32(data):08x}\n'
    record += f'image {len(image)} {zlib.crc32(image):08x}\n'
    manifest = dict(xfile.unpack(xfile.binary('Edit', 3, image, icon=art)))['App.TXT']
    good = xfile.pack(manifest, image, record.encode(), inputs)
    wrong = xfile.pack(manifest, image, record.encode(), [inputs[1], ('other.rs', b'x')], icon=art)
    missing = xfile.pack(manifest.replace(b'version=3', b'version=4'), image, None, [])
    return good, wrong, missing


def seed(folder=OUT, mode=''):
    image = (OUT / 'Edit.ELF').read_bytes()
    good, wrong, missing = source_cases(image)
    edit = [('missing.XFILE', missing)]
    inputs = [('source.XFILE', good), ('wrong.XFILE', wrong)]
    modern = [('Files', [('Import', inputs), ('Edit', edit)])]
    tree = [('Modern', modern)]
    rs = gui55.redsea_mkiso
    if mode.startswith('shared'):
        # Files plus 1020 leaves put the terminator in the last slot.
        modern.extend((f'Pad{i}', b'') for i in range(1020))
        assert rs.dir_blks(modern) == 128
    if mode.startswith(('app', 'guard')):
        # Fill the Apps directory without adding launcher entries.
        entries = [(f'Pad{i}', b'') for i in range(1021)]
        assert rs.dir_blks(entries) == 128
        modern.append(('Apps', entries))
    if mode.startswith('guard'):
        inputs[:] = [(name.removeprefix('src/'), data) for name, data in xfile.unpack(good)]
        edit.extend([('Guard', mode.encode()), ('reference.XFILE', good)])
    if mode.startswith(('grow', 'guard')):
        # Two header entries, 1021 numbered revisions and the terminator
        # fill 128 blocks. Creating 1022 relocates the entire directory.
        revisions = [(str(i), []) for i in range(1, 1022)]
        assert rs.dir_blks(revisions) == 128
        modern.append(('History', [('Import', revisions)]))
        edit.extend([('reference', image), ('Icon.RAW', Path(ROOT, 'desktop/src/win/Files.raw').read_bytes())])
    start = gui55.mksdk.START
    volume, _ = rs.build_volume(tree, start, 8192 + rs.tree_blks([]) - rs.tree_blks(tree))
    assert len(volume) == len(rs.build_volume([], start, 8192)[0])
    with (folder / 'c.img').open('r+b') as disk:
        disk.seek(start * 512)
        disk.write(volume)


def verify_disk():
    # The disposable two-partition fixture has no release slots. Supply only
    # its known C offset. Extraction and the host exporter read the real disk.
    geometry = {4: (None, gui55.mksdk.START)}
    with patch.object(app_export.check_install, 'parts_ok', return_value=geometry):
        actual = app_export.export(OUT / 'c.img', 'Edit', OUT / 'host.XFILE')
        with tempfile.TemporaryDirectory() as tmp:
            app_export.extract(OUT / 'c.img', tmp)
            modern = Path(tmp, 'Modern')
            expected = dict(xfile.unpack(actual))['src/Icon.RAW']
            assert (modern / 'History/Import/1/Icon.RAW').read_bytes() == expected
            assert (modern / 'Apps/Edit/Icon.RAW').read_bytes() == expected
            assert not (modern / 'Apps/Edit/Prev.RAW').exists()
            assert (modern / 'Files/Edit/again.XFILE').read_bytes() == actual
    assert actual == source_cases((OUT / 'Edit.ELF').read_bytes())[0]


def guard_image():
    # Omit Run.TXT so the kernel starts the fixed product supervisor.
    over = OUT / 'fixed'
    modern = over / 'Modern'
    modern.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(OUT / 'Pins.ELF', modern / 'Session.ELF')
    shutil.copyfile(OUT / 'Edit.ELF', modern / 'AgentPanel.ELF')
    path = OUT / 'fixed.IMG'
    path.write_bytes(pins.mkimage.build_image([os.path.join(ROOT, 'patches'), str(over)]))
    return str(path)


def boundary(args, mode, blocks, fault=None):
    folder = OUT / ('growcut' if mode == 'growreplay' else mode)
    folder.mkdir(exist_ok=True)
    disk = folder / 'c.img'
    start = gui55.mksdk.START * 512
    length = len(gui55.redsea_mkiso.build_volume([], gui55.mksdk.START, 8192)[0])
    if mode != 'growreplay':
        gui55.OUT = str(folder)
        gui55.disk(blocks)
        if mode == 'swapshort':
            # Copy the two installed versions immediately after the install replay.
            with (OUT / 'c.img').open('rb') as src, disk.open('r+b') as dst:
                src.seek(start)
                dst.seek(start)
                dst.write(src.read(length))
        else:
            seed(folder, mode)

    def volume():
        with disk.open('rb') as f:
            f.seek(start)
            return f.read(length)

    if mode == 'swapshort':
        geometry = {4: (None, gui55.mksdk.START)}
        with patch.object(app_export.check_install, 'parts_ok', return_value=geometry), tempfile.TemporaryDirectory() as tmp:
            app_export.extract(disk, tmp)
            modern = Path(tmp, 'Modern')
            app = modern / 'Apps/Edit'
            for prefix, version in [('App', 'two'), ('Prev', 'one')]:
                members = dict(xfile.unpack((modern / f'Files/Edit/{version}.XFILE').read_bytes()))
                for ext in ('TXT', 'ELF'):
                    assert (app / f'{prefix}.{ext}').read_bytes() == members[f'App.{ext}']
                icon = 'Icon.RAW' if prefix == 'App' else 'Prev.RAW'
                assert (app / icon).read_bytes() == members['Icon.RAW']
    before = volume()
    drive = args.replace('gui34/c.img', f'gui34/{folder.name}/c.img')
    image = guard_image() if mode.startswith('guard') else pins.image(mode)
    log = run_kernel.run(timeout=180, keys=None, image=image, boot_profile=b'modern\n',
                         ready=('modern', 1), qemu_args=drive,
                         build_env={'KERNEL_NVME': 'qemu', 'KERNEL_JOURNAL_FAULT': fault},
                         finish_after=None if fault else 'proc 1: gui34 done',
                         shot=None if fault else str(folder / f'{mode}.ppm'))
    (OUT / f'{mode}.log').write_text(log, encoding='utf-8', newline='\n')
    assert f'size {blocks} Journal' in log and 'gui34 fail' not in log
    if fault:
        assert 'gui34 cutting checkpoint' in log and f'journal: fault {fault} stops the machine' in log
    else:
        assert 'proc 1: gui34 pass' in log and 'win screen hash' in log
    if mode.endswith('short') or fault == 'data':
        assert volume() == before, f'{mode}: changed home blocks'
    if mode.startswith('guard'):
        assert 'modern: session supervisor /Modern/Session.ELF' in log
    if mode == 'shared':
        geometry = {4: (None, gui55.mksdk.START)}
        with patch.object(app_export.check_install, 'parts_ok', return_value=geometry), tempfile.TemporaryDirectory() as tmp:
            app_export.extract(disk, tmp)
            modern = Path(tmp, 'Modern')
            package = (modern / 'Files/Import/source.XFILE').read_bytes()
            for name, data in xfile.unpack(package):
                leaf = name.removeprefix('src/')
                assert (modern / 'History/Import/1' / leaf).read_bytes() == data
                if leaf != 'main.rs':
                    assert (modern / 'Apps/Edit' / leaf).read_bytes() == data
    if mode in ('appgrow', 'shared'):
        assert 'checkpoint 1 of project Import' in log
    if mode == 'grow':
        assert 'checkpoint 1022 of project Import' in log
    if mode == 'growreplay':
        assert 'replayed 0 blocks' not in log
    print(f'GUI34 {mode} passed')


def interrupted(args):
    # Keep the installed volume intact on an otherwise identical short-journal disk.
    small = OUT / 'short'
    small.mkdir(exist_ok=True)
    gui55.OUT = str(small)
    gui55.disk(64)
    offset = gui55.mksdk.START * 512
    with (OUT / 'c.img').open('rb') as src, (small / 'c.img').open('r+b') as dst:
        src.seek(offset)
        dst.seek(offset)
        volume, _ = gui55.redsea_mkiso.build_volume([], gui55.mksdk.START, 8192)
        dst.write(src.read(len(volume)))
    for mode, fault in [('short', None), ('cut', 'data'), ('recover', None),
                        ('cut', 'commit'), ('published', None),
                        ('swap', 'data'), ('before', None), ('swap', 'commit'), ('after', None),
                        ('sources', None)]:
        case = ('swap-' + fault if mode == 'swap' else fault) or mode
        drive = args.replace('gui34/c.img', 'gui34/short/c.img') if mode == 'short' else args
        log = run_kernel.run(timeout=180, keys=None, image=pins.image(mode), boot_profile=b'modern\n',
                             ready=('modern', 1), qemu_args=drive,
                             build_env={'KERNEL_NVME': 'qemu', 'KERNEL_JOURNAL_FAULT': fault},
                             finish_after=None if fault else 'proc 1: gui34 done',
                             shot=None if fault else str(OUT / f'{case}.ppm'))
        (OUT / f'{case}.log').write_text(log, encoding='utf-8', newline='\n')
        if fault:
            operation = 'rollback' if mode == 'swap' else 'install'
            assert f'gui34 cutting {operation}' in log and f'journal: fault {fault} stops the machine' in log
        else:
            assert 'proc 1: gui34 pass' in log and 'win screen hash' in log
        assert 'gui34 fail' not in log
        print(f'GUI34 {case} passed')
        if case == 'published':
            boundary(args, 'swapshort', 10)
    verify_disk()


def host():
    good, wrong, missing = source_cases(b'image')
    members = dict(xfile.unpack(good))
    assert 'src/Icon.RAW' in members and 'Icon.RAW' not in members
    assert 'src/Icon.RAW' not in dict(xfile.unpack(wrong))
    assert 'Icon.RAW' not in dict(xfile.unpack(missing))
    sources = [(f's{i:02}', b'x') for i in range(29)]
    for icon, count in [(None, 29), (bytes(5120), 28)]:
        data = xfile.pack(b'm', b'i', b'r', sources[:count], icon=icon)
        assert len(xfile.unpack(data)) == 32
        body = data[:-72] + b'member src/z 0\n'
        try:
            xfile.unpack(body + f'sha256 {hashlib.sha256(body).hexdigest()}\n'.encode())
        except SystemExit as e:
            assert '32 checkpoint members' in str(e)
        else:
            raise AssertionError('accepted an oversized checkpoint')
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp, 'oversize.XFILE')
        with path.open('wb') as f:
            f.truncate((4 << 20) + 1)
        result = subprocess.run([sys.executable, '-I', app_export.__file__, 'check', str(path)],
                                capture_output=True, text=True)
        assert result.returncode and 'exceeds 4 MiB' in result.stderr
    print('GUI34 host package bounds passed')


def main():
    host()
    if sys.argv[1:] == ['--host']:
        return
    if len(sys.argv) == 3 and sys.argv[1] == '--product':
        return product(Path(sys.argv[2]))
    OUT.mkdir(parents=True, exist_ok=True)
    # Use the pins harness's two image slots, disk builder and monitor paths.
    pins.OUT = gui55.OUT = str(OUT)
    pins.BUILDS = [(elf, 'tools/fixtures/gui34/icons.rs') for elf in ('Pins.ELF', 'Edit.ELF')]
    pins.build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    args = base + ' -smp 1 -nic none' + gui55.disk().replace('serial=gui55', 'serial=gui34')
    # In this package main.rs and Source.TXT each occupy one block, so
    # the checkpoint and install payloads match. Account for three bitmap
    # blocks, directory slack and Modern growing from 128 to 129 blocks.
    package = source_cases((OUT / 'Edit.ELF').read_bytes())[0]
    payload = sum((len(data) + 511) // 512 for _, data in xfile.unpack(package))
    old = payload + 3 + 24 + 129
    # One header plus one descriptor per 64 data blocks.
    def journal(n):
        return 1 + (n + 63) // 64 + n

    boundary(args, 'sharedshort', journal(old))
    boundary(args, 'shared', journal(old + 1))
    boundary(args, 'appshort', 152)
    boundary(args, 'appgrow', 288)
    boundary(args, 'guardshort', 400)
    boundary(args, 'guard', 640)
    # The larger supervisor is also the installed ELF. Leave enough room
    # for its payload and metadata on both sides of the relocation boundary.
    boundary(args, 'growshort', 152)
    boundary(args, 'grow', 288)
    boundary(args, 'growdata', 288, 'data')
    boundary(args, 'growcut', 288, 'commit')
    boundary(args, 'growreplay', 288)
    gui55.OUT = str(OUT)
    for scale, size, display in [(1, (1280, 800), None), (2, (1920, 1080), b'1920x1080\n')]:
        for old in OUT.glob(f'*{scale}.ppm'):
            old.unlink()
        drive = gui55.disk().replace('serial=gui55', 'serial=gui34')
        seed()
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
