"""The AD8 durability runs of #42 (docs/AD8-Durability.md) on QEMU's NVMe device, image files only.

Usage: py -I tools/scripts/test_durable.py

Every kernel is built with KERNEL_NVME=qemu, the cut runs also with KERNEL_JOURNAL_FAULT; every boot
uses -accel whpx (TOS_QEMU_ARGS_BASE overrides), one QEMU at a time, boots from the run's ESP and has
target/durable/disk.img as its NVMe disk. Test.HC reads C:/Dur.TXT, reports its first byte, size and
how many bytes equal the first, then replaces it with SIZE bytes of the next version letter, 4 MiB,
the file service's largest write (FILE_MAX, X1), so a cut shows a large write old or new:
  1. the installer makes the disk (blank 512 MiB); the next boot finds a clear journal and writes A;
  2. for each cut point, a fault kernel reads the last version (it survived the reboot) and writes the
     next one, and QEMU stops at that point of the commit. The host reads the journal header: clear
     after "data", committed after "commit" and "home". A normal boot then logs what it replayed and
     reads Dur.TXT: the old version after "data" (nothing replayed), the new one after "commit" and
     "home" (replayed);
  3. check_install.py reads the image independently: Dur.TXT holds the last version and the journal
     header is clear;
  4. a copy of the disk on QEMU's ich9-ahci (KERNEL_AHCI=qemu): a commit cut there leaves a committed
     header, and the next AHCI boot replays it and reads the new version.
With TOS_STORAGE_IOMMU=1 every kernel also has KERNEL_IOMMU=qemu and every boot runs on q35 with
QEMU's intel-iommu, the NVMe controller at 00:04.0 and the AHCI controller at 00:05.0, each in its own
VT-d domain (#760); every boot then also needs its controller's domain line.
Exits 1 on the first failed oracle.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install   # noqa: E402
import run_kernel   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
DIR = os.path.join(ROOT, 'target/durable')
DISK = 'target/durable/disk.img'
AHCI = 'target/durable/ahci.img'
QEMU_IMG = os.path.join(run_kernel.QEMU_DIR, 'qemu-img')
CHECK = [sys.executable, '-I', os.path.join(HERE, 'check_install.py')]
INSTALL = '"r=%d\\n",NVMeInstall();\n'
SIZE = 4 << 20
STEP = '''I64 i,same=0,size=0;
U8 *s=FileRead("C:/Dur.TXT",&size),*b=MAlloc(3000);
if (s) {
  for (i=0;i<size;i++)
    if (s[i]==s[0]) same++;
  "dur=%c size=%d same=%d\\n",s[0],size,same;
} else
  "dur=none\\n";
MemSet(b,'%s',3000);
FileWrite("C:/Dur.TXT",b,3000);
"wrote=%s\\n";
'''
CONFINED = os.environ.get('TOS_STORAGE_IOMMU') == '1'
STORAGE_IOMMU = '-M q35 -nic none -device intel-iommu,intremap=off,aw-bits=39'


def confine(base):
    """With TOS_STORAGE_IOMMU=1: KERNEL_IOMMU=qemu, the q35 intel-iommu arguments after `base` and the
    NVMe and AHCI controllers' fixed addresses (#760), as suffixes of their -device arguments."""
    if not CONFINED:
        os.environ.pop('KERNEL_IOMMU', None)
        return base, '', ''
    os.environ['KERNEL_IOMMU'] = 'qemu'
    return f'{base} {STORAGE_IOMMU}', ',addr=04.0', ',addr=05.0'


def ahci_disk():
    """The AHCI disk's -device suffix: with TOS_STORAGE_IOMMU=1 run_kernel gives the run's ESP bootindex 0 on
    q35, and OVMF then connects only controllers in the boot order."""
    return ',bootindex=1' if CONFINED else ''


def boot(test, fault=None, ahci=False):
    """One boot with the disk on QEMU's NVMe device, or with a copy of it on ich9-ahci."""
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_AHCI_FAULT', 'KERNEL_INSTALL_FAULT',
              'KERNEL_JOURNAL_FAULT', 'KERNEL_USB'):
        os.environ.pop(k, None)
    os.environ['KERNEL_AHCI' if ahci else 'KERNEL_NVME'] = 'qemu'
    if fault:
        os.environ['KERNEL_JOURNAL_FAULT'] = fault
    base, nvme_at, ahci_at = confine(os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx'))
    if ahci:
        os.environ['TOS_QEMU_ARGS'] = (f'{base} -device ich9-ahci,id=ahci{ahci_at} '
                                       f'-drive file={AHCI},format=raw,if=none,id=ahcidisk,cache=writeback '
                                       '-device ide-hd,drive=ahcidisk,bus=ahci.0,serial=ad8dur1,write-cache=on'
                                       + ahci_disk())
    else:
        os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                       f'-device nvme,serial=ad8dur0,drive=nv0{nvme_at}')
    path = os.path.join(DIR, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(test)
    log = run_kernel.run(timeout=180, test=path, keys=None)
    if CONFINED:
        need(log, f'iommu: domain=1 sid={"0028" if ahci else "0020"} ')
        if 'iommu: fault sid=' in log:
            raise SystemExit('a confined storage boot faulted')
    return log


def need(log, *lines):
    for line in lines:
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'missing: {line!r}')
        print(f'ok   {line}')


def journal_header(disk=DISK):
    """The journal partition's first block, read through the GPT on the host."""
    path = check_install.mknvme_fixture.image_path(os.path.join(ROOT, disk))
    with open(path, 'rb') as f:
        _, primary, _ = check_install.gpt(f, os.path.getsize(path) // check_install.BLK)
        js = [p for p in primary['parts'] if p[0] == check_install.JOURNAL_TYPE][0][1]
        return check_install.journal_header(f, js)


def step(new):
    return STEP.replace("'%s'", f"'{new}'").replace('wrote=%s', f'wrote={new}').replace('3000', str(SIZE))


if __name__ == '__main__':
    os.makedirs(DIR, exist_ok=True)
    full = os.path.join(ROOT, DISK)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([QEMU_IMG, 'create', '-f', 'raw', full, '512M'], check=True, stdout=subprocess.DEVNULL)

    log = boot(INSTALL)
    need(log, 'install: done', 'r=1')
    runs = os.path.join(ROOT, run_kernel.RUNS)
    src = max((os.path.join(runs, d) for d in os.listdir(runs) if os.path.exists(os.path.join(runs, d, 'run.json'))),
              key=os.path.getmtime)
    efi, img = os.path.join(src, 'esp/EFI/BOOT/BOOTX64.EFI'), os.path.join(src, 'esp/TempleOS.IMG')
    log = boot(step('A'))
    need(log, 'nvme: 1 of 6 partitions mounted', 'replayed 0 blocks', 'dur=none', 'wrote=A')

    last = 'A'
    for fault, new, kept in (('data', 'B', 'A'), ('commit', 'C', 'C'), ('home', 'D', 'D')):
        log = boot(step(new), fault)
        need(log, f'dur={last} size={SIZE} same={SIZE}', f'journal: fault {fault} stops the machine')
        if f'wrote={new}' in log:
            raise SystemExit('the cut run went on after its fault')
        header = journal_header()
        committed = header[:8] == b'TOSJRNL1'
        print(f'ok   journal header after {fault}: {"committed" if committed else "clear"}')
        if committed != (fault != 'data') or (not committed and header != bytes(512)):
            raise SystemExit(f'unexpected journal header after {fault}: {header[:40].hex()}')
        log = boot(step(kept))
        replayed = 'replayed 0 blocks' not in log
        need(log, 'nvme: 1 of 6 partitions mounted', 'journal: partition', f'dur={kept} size={SIZE} same={SIZE}')
        if replayed != (fault != 'data'):
            raise SystemExit(f'replay after {fault}: {replayed}')
        print(f'ok   after the {fault} cut the drive holds {kept}, replayed={replayed}')
        last = kept

    data = os.path.join(DIR, 'data')
    shutil.rmtree(data, ignore_errors=True)
    subprocess.run(CHECK + ['check', DISK, efi, img, data], check=True)
    with open(os.path.join(data, 'Dur.TXT'), 'rb') as f:
        got = f.read()
    if got != last.encode() * SIZE:
        raise SystemExit(f'Dur.TXT holds {got[:16]!r}... {len(got)} bytes')
    print(f'ok   the host reads Dur.TXT = {SIZE} x {last}')

    # The same disk on AHCI: a cut at the commit point, then a boot that must replay it.
    shutil.copyfile(full, os.path.join(ROOT, AHCI))
    log = boot(step('E'), 'commit', ahci=True)
    need(log, 'ahci: 1 of 6 partitions mounted', 'journal: partition', f'dur={last} size={SIZE} same={SIZE}',
         'journal: fault commit stops the machine')
    if journal_header(AHCI)[:8] != b'TOSJRNL1':
        raise SystemExit('no committed header on the AHCI disk after the commit cut')
    print('ok   journal header after the AHCI commit cut: committed')
    log = boot(step('E'), ahci=True)
    need(log, 'ahci: 1 of 6 partitions mounted', f'dur=E size={SIZE} same={SIZE}')
    if 'replayed 0 blocks' in log:
        raise SystemExit('the AHCI boot after the commit cut replayed nothing')
    print('ok   after the AHCI commit cut the drive holds E, replayed=True')
    print('durable runs ok')
