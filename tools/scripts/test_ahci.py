"""AHCI acceptance, disposable images under target/ only, WHPX only.

py -I tools/scripts/test_ahci.py [normal|faults|refusal|compat]
Uses the independently generated GPT/RedSea fixture of test_nvme. Each boot
records source/build/device arguments in target/runs; no physical disks.
"""
import hashlib
import os
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import mknvme_fixture as fixture
import run_kernel
import test_nvme

ROOT = HERE.parent.parent
OUT = ROOT / 'target/ahci'
TEXT = 'P7-AHCI-persist-ok'
# A request larger than the bounce region, including a non-page-sized remainder.
LARGE = '''I64 n=300*1024+512,i;
U8 *b=MAlloc(n),*r;
for(i=0;i<n;i++) b[i]=(i*17+3)&255;
FileWrite("C:/Large.BIN",b,n);
r=FileRead("C:/Large.BIN");
"large=%d\\n",MemCmp(b,r,n)==0;
Free(r);Free(b);
'''
VERIFY_LARGE = '''I64 n=300*1024+512,i; Bool ok=TRUE;
U8 *b=FileRead("C:/Large.BIN");
for(i=0;i<n;i++) if(b[i]!=((i*17+3)&255)) ok=FALSE;
"large reboot=%d\\n",ok;
Free(b);
'''


# The first flush of a write meets the `flush` fault; reads afterwards fail too.
FLUSH = '''try { FileWrite("C:/Flush.TXT","x",1); "write ok\\n"; }
catch { "write throws %X\\n",Fs->except_ch; Fs->catch_except=TRUE; }
'''


def boot(img, test=None, admitted=True, fault=None, model=None):
    # model: an ide-hd model other than QEMU's default "QEMU HARDDISK" (no spaces: args split).
    for key in ('KERNEL_NVME', 'KERNEL_NVME_FAULT', 'KERNEL_AHCI', 'KERNEL_AHCI_FAULT'):
        os.environ.pop(key, None)
    if admitted:
        os.environ['KERNEL_AHCI'] = 'qemu'
    if fault:
        os.environ['KERNEL_AHCI_FAULT'] = fault
    image = Path(fixture.image_path(str(img))).relative_to(ROOT).as_posix()
    os.environ['TOS_QEMU_ARGS'] = (
        '-accel whpx -device ich9-ahci,id=ahci '
        f'-drive file={image},format=raw,if=none,id=ahcidisk,cache=writeback '
        '-device ide-hd,drive=ahcidisk,bus=ahci.0,serial=p7ahci0,write-cache=on'
        + (f',model={model}' if model else ''))
    path = None
    if test:
        path = OUT / 'Test.HC'
        path.write_text(test, newline='\n')
    return run_kernel.run(timeout=180, test=str(path) if path else None, keys=None if test else run_kernel.REBOOT)


def main():
    os.environ['CARGO_BUILD_JOBS'] = '4'
    os.environ.setdefault('TOS_RUNS_KEEP', '1000')
    which = sys.argv[1] if len(sys.argv) > 1 else 'all'
    if which == 'compat':
        os.environ.pop('KERNEL_AHCI', None)
        os.environ.pop('KERNEL_AHCI_FAULT', None)
        import test_usb
        test_usb.compat()
        return
    if which not in ('all', 'normal', 'faults', 'refusal'):
        raise SystemExit(__doc__)
    OUT.mkdir(exist_ok=True, parents=True)
    # Unique images retain prior runs, including failures.
    import time
    image = OUT / f'disk-{time.time_ns()}.img'
    fixture.make(fixture.image_path(str(image)))
    need = test_nvme.need
    if which in ('all', 'normal'):
        write = test_nvme.WRITE.replace(test_nvme.TEXT, TEXT).replace(f',{len(test_nvme.TEXT)});', f',{len(TEXT)});')
        log = boot(image, write + LARGE)
        need(log, 'ahci: admitted QEMU', 'ahci: 1 of 2 partitions mounted',
             'fixture=P7 NVMe fixture: read from partition 2', 'written',
             'past end throws 767244', 'large=1', 'ahci: FLUSH CACHE EXT completed', '=== end')
        if not fixture.check(str(image), TEXT):
            raise AssertionError('host fixture verification')
        log = boot(image, test_nvme.READ.replace(test_nvme.TEXT, TEXT) + VERIFY_LARGE)
        need(log, f'persist={TEXT}', 'large reboot=1', '=== end')
    if which in ('all', 'refusal'):
        before = hashlib.sha256(image.read_bytes()).hexdigest()
        need(boot(image, admitted=False), 'ahci: refused, firmware quiescence unproven', 'prompt')
        assert hashlib.sha256(image.read_bytes()).hexdigest() == before
        corrupt = OUT / f'corrupt-{time.time_ns()}.img'
        fixture.make(fixture.image_path(str(corrupt)), corrupt=True)
        before = hashlib.sha256(corrupt.read_bytes()).hexdigest()
        need(boot(corrupt), 'ahci: no drives Gpt(Corrupt)', 'ahci: offline', 'prompt')
        assert hashlib.sha256(corrupt.read_bytes()).hexdigest() == before
        blank = OUT / f'blank-{time.time_ns()}.img'
        with blank.open('wb') as f:
            f.truncate(16 * 1024 * 1024)
        need(boot(blank), 'ahci: no drives', 'prompt')
        # A disk that is not QEMU's is refused after IDENTIFY, before mounting or writing.
        before = hashlib.sha256(image.read_bytes()).hexdigest()
        need(boot(image, model='OTHERDISK'),
             'ahci: offline reason=IDENTIFY model is not QEMU HARDDISK', 'prompt')
        assert hashlib.sha256(image.read_bytes()).hexdigest() == before
    if which in ('all', 'faults'):
        for fault, reason in [('timeout', 'timeout'), ('frozen', 'frozen clock'),
                              ('status', 'device/transport error'), ('short', 'short transfer'),
                              ('offline', 'injected offline')]:
            log = boot(image, test_nvme.TWICE, fault=fault)
            need(log, f'ahci: fault {fault} armed', f'ahci: injecting fault {fault}',
                 'first throws ' + test_nvme.BLKDEV, 'second throws ' + test_nvme.BLKDEV,
                 'ahci: offline reason=' + reason, 'DMA pages retained/quarantined', '=== end')
        log = boot(image, FLUSH + test_nvme.TWICE, fault='flush')
        need(log, 'ahci: fault flush armed', 'ahci: injecting fault flush',
             'write throws ' + test_nvme.BLKDEV, 'ahci: offline reason=device/transport error',
             'first throws ' + test_nvme.BLKDEV, 'second throws ' + test_nvme.BLKDEV, '=== end')
    print('ahci runs ok', flush=True)


if __name__ == '__main__':
    main()
