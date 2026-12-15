"""GUI31: install a desktop/developer distribution, exercise Files and inspect stopped disks."""
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import app_export
import run_kernel
import test_ad7_services as services
import test_distribution as images
from test_display import ppm
from test_gui27_tasks import key, capture
from test_install import need

OUT = images.dist.ROOT / 'target/gui31'
SOURCE = b'fn main() {}\n'
SAVED = b'//' + SOURCE


def check_disk(disk, saved):
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        app_export.extract(disk, tmp)
        root = Path(tmp) / 'Modern/Files/A'
        assert (root / 'main.rs').read_bytes() == SOURCE
        assert (root / 'src/main.rs').read_bytes() == (SAVED if saved else SOURCE)
        assert (root / 'src/temp.rs').exists() != saved
        if not saved:
            assert (root / 'src/temp.rs').read_bytes() == SOURCE
        assert not (root / 'src/src').exists()
        assert not (root / 'extra.rs').exists()
        assert not (root / 'renamed.rs').exists()
        assert not (root / 'backup').exists()
        assert not (root / 'stale.rs').exists()
        assert not (root / 'rollback').exists()
        assert (root.parent / 'B/main.rs').read_bytes() == SOURCE
        assert (root.parent / 'B/temp.rs').read_bytes() == SOURCE


def rollback():
    """Fail the first journal write of a cross-parent move, then read the stopped disk."""
    disk = OUT / 'rollback.img'
    # Only the development kernel accepts the AD7 fixture's Run.TXT.
    os.environ['TOS_RELEASE'] = '0'
    shutil.copyfile(OUT / 'files2.img', disk)
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        services.OUT = tmp
        services.SRC = 'tools/fixtures/gui31/'
        services.IMAGES = [('Controls.ELF', 'controls.rs', '')]
        services.DISK = disk.as_posix()
        services.build()
        log = services.boot('-accel whpx -cpu host -nic none', fault='io', timeout=180,
                            image=services.image(), boot_profile=b'modern\n', ready=('modern', 1))
        (OUT / 'rollback.log').write_text(log, encoding='utf-8', newline='\n')
        need(log, 'gui31 requests passed', 'journal: fault io fails a write',
             'drive read-only for this boot', 'gui31 commit refused', 'proc 1 exit 0')
        check_disk(disk, True)


def scenario(directory):
    OUT.mkdir(parents=True, exist_ok=True)
    names = sorted(p.stem for p in (directory / 'packages').glob('*.XFILE')
                   if p.stem != 'Tasks' and p.stem not in ' '.join(images.dist.OPTIONAL.values()).split())
    launch = (key('meta_l-spc') + '\x01' + key('down') * names.index('Files')
              + key('ret') + '\x05proc 1: launch Files\n\x01' + key('ret') + '\x01')
    base = 'target/install/distribution.img'
    args = os.environ['TOS_QEMU_ARGS']
    for scale, size in [(1, (1280, 800)), (2, (1920, 1080))]:
        disk = OUT / f'files{scale}.img'
        shutil.copyfile(base, disk)
        if scale == 2:
            images.scale_two(disk)
        os.environ['TOS_QEMU_ARGS'] = args.replace(base, disk.as_posix())
        table = OUT / f'browse{scale}.ppm'
        confirm = OUT / f'confirm{scale}.ppm'
        for shot in (table, confirm):
            shot.unlink(missing_ok=True)

        def boot(stage, keys):
            log = run_kernel.run(timeout=180, esp=False, ready=('proc 1: ready session', 1),
                                 keys='\x01' + keys + '\x01\x02quit\n')
            (OUT / f'{stage}{scale}.log').write_text(log, encoding='utf-8', newline='\n')
            need(log, 'select: starting slot A', f'scale {scale},', 'proc 1: launch Files',
                 'files list /A ')
            assert not any(s in log for s in ('app install:', 'panic', 'halted', ' fault ', 'draw failed'))
            return log

        # The selected new directory cannot be copied or moved inside itself.
        # Cut power with an unsubmitted rename after cancelling deletion.
        log = boot('cancel', 'mkdir A\n\x01echo old > A/main.rs\n\x01' + launch
                   + key('alt-tab') + "\x01echo 'fn main() {}' > A/main.rs\n\x01"
                   + key('alt-tab') + '\x01rstale.rs\nf'
                   + 'nsrc\ncsrc/src\nmsrc/src\n' + key('up')
                   + 'c../escape\ncsrc/main.rs\ncsrc/main.rs\ncextra.rs\nrrenamed.rs\nmsrc/temp.rs\n'
                   + key('down') + 'cbackup\nm/B\n' + key('down') + key('ret') + capture(table)
                   + 'p\x01' + key('esc') + '\x01' + key('down') + 'd' + capture(confirm)
                   + key('ret') + '\x01rinterrupted')
        need(log, 'files c A/src -> A/src/src -8', 'files m A/src -> A/src/src -8',
             'files c A/main.rs -> A/../escape -8', 'files c A/main.rs -> A/src/main.rs -11',
             'files r A/extra.rs -> A/renamed.rs 0', 'files m A/renamed.rs -> A/src/temp.rs 0',
             'files properties A/src/main.rs 13 bytes', 'files cancel A/src/temp.rs')
        assert 'files d ' not in log
        assert re.search(r'files properties A/src/main\.rs 13 bytes \d{4}-\d{2}-\d{2}', log)
        assert log.index('files error -11') < log.index('files n A/main.rs')
        need(log, 'files c A/src -> A/backup 0', 'files m A/backup -> B 0')
        for shot in (table, confirm):
            assert ppm(shot)[:2] == size
        check_disk(disk, False)
        nested = launch + key('down') + key('ret') + '\x01'
        log = boot('save', nested + key('down') + 'd\x01' + key('shift-tab') + key('ret')
                   + '\x01' + key('ret') + '\x01//' + key('ctrl-s'))
        need(log, 'files d A/src/temp.rs ->  0', 'saved /A/src/main.rs 15 bytes')
        check_disk(disk, True)
        for result in (log, boot('reopen', nested + key('ret'))):
            need(result, 'shell open Edit A/src/main.rs', 'proc 1: launch Edit A/src/main.rs',
                 'open /A/src/main.rs line 1 col 1', 'title /A/src/main.rs - Edit')
        check_disk(disk, True)
        print(f'ok {size}: Files, cancel, delete, registered open, save, reboot and retained bytes')


if __name__ == '__main__':
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=images.dist.ROOT / 'target') as tmp:
        if len(sys.argv) == 1:
            directory = Path(tmp)
            tree = Path(os.environ.get('TOS_TREE') or images.dist.ROOT / 'extracted/TempleOS')
            images.dist.produce('desktop', directory, tree)
        else:
            directory = Path(sys.argv[1]).resolve()
        images.boot(directory)
        scenario(directory)
        rollback()
