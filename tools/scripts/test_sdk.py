"""The AD17 SDK volume on QEMU (T5, docs/AD17-SDK.md), image files only.

Usage: py -I tools/scripts/test_sdk.py [--real]

Builds a small fixture SDK twice with mksdk.py (the two images must be byte-identical) and
checks it on the host. Then builds the kernel with KERNEL_NVME=qemu and boots it, one QEMU at
a time, each with -accel whpx unless TOS_QEMU_ARGS_BASE says otherwise, with the
mknvme_fixture disk as namespace 1 (drive C) and an SDK image as namespace 2 (drive L):
  1. the fixture SDK, attached writable so that only the kernel can refuse: SdkChk verifies
     every manifest entry, refuses drive C, a file reads back, FileWrite to drive L throws 'Drv'
     and BlkWrite 'BlkDev', a debug-only write of the SDK's block 0 straight through the
     driver (KERNEL_NVME_FAULT=sdkwrite) is refused, and the image's SHA-256 is the same after
     the boot;
  2. a copy with one byte of a file changed: SdkChk reports that file and verifies the rest;
  3. drive C failing, the controller staying online for drive L: namespace 1 with no valid
     GPT, then with no RedSea partition;
  4. namespace 1 with ten RedSea partitions: C to K mount and the tenth does not;
  5. with --real, target/sdk/sdk.img (built by tools/sdk/stage.sh and mksdk.py build),
     attached read-only as the SDK is meant to be: SdkChk verifies every entry.
Every boot is recorded in target/runs/. Exits 1 on the first failed oracle.
"""
import hashlib
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mksdk as sdkimg   # noqa: E402
import redsea_mkiso   # noqa: E402
import run_kernel   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
DIR = 'target/sdk/test'
STAGE = f'{DIR}/stage'
C = f'{DIR}/c.img'
NO_GPT = f'{DIR}/c-nogpt.img'
NO_RS = f'{DIR}/c-noredsea.img'
TEN = f'{DIR}/c-ten.img'
FIX = f'{DIR}/fixture.img'
BAD = f'{DIR}/corrupt.img'
REAL = 'target/sdk/sdk.img'
# The fixture: a file above SdkChk's 1 MiB read piece, a small one, and nested directories.
FILES = {
    'tos.rs': b'//! fixture\n',
    'sysroot/lib/big.bin': bytes(i * 7 % 251 for i in range(1536 * 1024 + 123)),
    'sysroot/lib/empty.rlib': b'',
}

CHECK = '''"sdk=%d\\n",SdkChk('L');
'''
FIXTURE = CHECK + '''"default=%d\\n",SdkChk;
"lower=%d\\n",SdkChk('l');
"drive_c=%d\\n",SdkChk('C');
U8 *s=FileRead("L:/tos.rs");
"read=%s",s;
try { FileWrite("L:/W.TXT","x",1); "filewrite ok\\n"; }
catch { "filewrite throws %X\\n",Fs->except_ch; Fs->catch_except=TRUE; }
CDrv *dv=Let2Drv('L');
U8 buf[512];
try { BlkWrite(dv,buf,dv->drv_offset,1); "blkwrite ok\\n"; }
catch { "blkwrite throws %X\\n",Fs->except_ch; Fs->catch_except=TRUE; }
'''


def mksdk(*args):
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mksdk.py'), *args], check=True)


def sha256(p):
    with open(p, 'rb') as f:
        return hashlib.sha256(f.read()).hexdigest()


def ten(out):
    """Namespace 1 with ten RedSea partitions holding P0.TXT to P9.TXT: one more than C to K."""
    parts = [(sdkimg.START * (i + 1), sdkimg.START * (i + 2) - 1) for i in range(10)]
    blocks = sdkimg.START * 12
    with open(out, 'wb') as f:
        f.truncate(blocks * sdkimg.BLK)
        for lba, data in sdkimg.gpt(blocks, parts).items():
            f.seek(lba * sdkimg.BLK)
            f.write(data)
        for i, (first, _) in enumerate(parts):
            vol, _ = redsea_mkiso.build_volume([(f'P{i}.TXT', f'P{i}\n'.encode())], first, date=sdkimg.DATE)
            assert len(vol) <= sdkimg.START * sdkimg.BLK
            f.seek(first * sdkimg.BLK)
            f.write(vol)


def boot(sdk, test, read_only=False, timeout=300, c=C, fault=None):
    os.environ.pop('KERNEL_NVME_FAULT', None)
    if fault:
        os.environ['KERNEL_NVME_FAULT'] = fault
    os.environ['KERNEL_NVME'] = 'qemu'
    extra = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    ro = ',readonly=on' if read_only else ''
    os.environ['TOS_QEMU_ARGS'] = (
        f'{extra} -drive file={c},format=raw,if=none,id=nv0 '
        f'-drive file={sdk},format=raw,if=none,id=sdk{ro} '
        '-device nvme,serial=t5sdk,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    path = os.path.join(ROOT, DIR, 'Test.HC')
    with open(path, 'w', newline='\n') as f:
        f.write(test)
    return run_kernel.run(timeout=timeout, test=path, keys=None)


def need(log, *lines):
    for line in lines:
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'missing: {line!r}')
        print(f'ok   {line}')


if __name__ == '__main__':
    os.chdir(ROOT)
    shutil.rmtree(DIR, ignore_errors=True)
    for path, data in FILES.items():
        os.makedirs(os.path.dirname(os.path.join(STAGE, path)), exist_ok=True)
        with open(os.path.join(STAGE, path), 'wb') as f:
            f.write(data)
    mksdk('build', STAGE, FIX)
    mksdk('build', STAGE, BAD)
    if sha256(FIX) != sha256(BAD):
        raise SystemExit('two builds of the same stage differ')
    print('ok   reproducible')
    mksdk('check', FIX, '--expect', FIX + '.manifest')
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'make', C], check=True)
    n = len(FILES)
    before = sha256(FIX)
    log = boot(FIX, FIXTURE, fault='sdkwrite')
    need(log, 'nvme: sdk: 1 of 1 partitions mounted read-only', f'sdk: {n} of {n} files verified',
         f'sdk={n}', f'default={n}', f'lower={n}', 'sdk: drive 0x43 is not the SDK drive', 'drive_c=-1',
         'read=//! fixture', 'filewrite throws 767244', 'blkwrite throws 7665446B6C42',
         'nvme: sdk: injected write of lba 0: Err(BlkDev)', 'nvme: 1 of 2 partitions mounted', '=== end')
    # sdkwrite arms no fault for namespace 1's next command.
    for bad in ('filewrite ok', 'blkwrite ok', 'nvme: fault '):
        if bad in log:
            raise SystemExit(f'a write to the SDK drive was not refused: {bad!r}')
    if sha256(FIX) != before:
        raise SystemExit('the SDK image changed during the boot')
    print('ok   image unchanged')
    # One byte of big.bin, which starts at a block of its own: its first byte.
    with open(BAD, 'r+b') as f:
        disk = f.read()
        at = disk.index(FILES['sysroot/lib/big.bin'][:4096])
        f.seek(at)
        f.write(bytes([disk[at] ^ 1]))
    if subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mksdk.py'), 'check', BAD]).returncode != 1:
        raise SystemExit('mksdk.py check passed a changed image')
    print('ok   host check refuses the changed image')
    log = boot(BAD, CHECK)
    need(log, 'sdk: sysroot/lib/big.bin: Digest', f'sdk: {n - 1} of {n} files verified', f'sdk={n - 1}',
         '=== end')
    # Drive C fails; the controller stays online for drive L. No valid GPT, then a GPT whose
    # RedSea partition lost its boot block.
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'make-corrupt', NO_GPT],
                   check=True)
    shutil.copyfile(C, NO_RS)
    with open(NO_RS, 'r+b') as f:
        f.seek(2048 * 512)
        f.write(bytes(512))
    for c, why in ((NO_GPT, 'nvme: no drives: Gpt('), (NO_RS, 'nvme: no drive mounted: Ok(0)')):
        log = boot(FIX, CHECK, c=c)
        need(log, why, 'nvme: sdk: 1 of 1 partitions mounted read-only', f'sdk={n}', '=== end')
        if 'nvme: offline' in log:
            raise SystemExit('the controller went offline with drive L mounted')
    # Ten RedSea partitions beside drive L: C to K mount, the tenth does not, drive C stays.
    ten(TEN)
    log = boot(FIX, CHECK + '"c=%s",FileRead("C:/P0.TXT");\n"k=%s",FileRead("K:/P8.TXT");\n', c=TEN)
    need(log, 'nvme: 9 of 10 partitions mounted', 'c=P0', 'k=P8', f'sdk={n}', '=== end')
    if '--real' in sys.argv[1:]:
        if not os.path.exists(REAL):
            raise SystemExit(f'{REAL} is missing: see docs/AD17-SDK.md')
        with open(REAL + '.manifest', 'rb') as f:
            m = sum(1 for ln in f.read().split(b'\n')[1:] if ln and not ln.startswith(b'#'))
        log = boot(REAL, CHECK, read_only=True, timeout=900)
        need(log, 'nvme: sdk: 1 of 1 partitions mounted read-only', f'sdk: {m} of {m} files verified',
             f'sdk={m}', '=== end')
    print('test_sdk: ok')
