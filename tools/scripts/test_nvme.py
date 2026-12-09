"""The NVMe acceptance runs of #24 on QEMU's emulated NVMe device, image files only.

Usage: py -I tools/scripts/test_nvme.py

Builds the kernel with KERNEL_NVME=qemu (the development admission route) and boots it
four times, one QEMU at a time, each with -accel whpx unless TOS_QEMU_ARGS says otherwise:
  1. fixture image: HolyC reads C:/Fixture.TXT, writes C:/Persist.TXT (BlkWrite = write
     + flush), and a read past the partition throws 'Drv';
  2. host check of the image (mknvme_fixture.py check): the text is in partition 2 and
     every byte outside it is unchanged;
  3. a new QEMU process on the same image reads C:/Persist.TXT back: persistence;
  4. a blank image: no GPT, so no drive, and the desktop still boots.
Then a default build (no KERNEL_NVME) with the fixture attached is refused at admission.
Every boot is recorded in target/runs/. Exits 1 on the first failed oracle.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
IMG = 'target/nvme/disk.img'
BLANK = 'target/nvme/blank.img'
TEXT = 'P7-NVMe-persist-ok'
QEMU_IMG = os.path.join(run_kernel.QEMU_DIR, 'qemu-img')

WRITE = f'''U8 *s=FileRead("C:/Fixture.TXT");
"fixture=%s",s;
FileWrite("C:/Persist.TXT","{TEXT}",{len(TEXT)});
"written\\n";
CDrv *dv=Let2Drv('C');
U8 buf[512];
try {{
  BlkRead(dv,buf,dv->drv_offset+dv->size,1);
  "past end read\\n";
}} catch {{
  "past end throws %X\\n",Fs->except_ch;
  Fs->catch_except=TRUE;
}}
'''
READ = '''U8 *s=FileRead("C:/Persist.TXT");
"persist=%s\\n",s;
'''


def boot(img, test=None, nvme='qemu', timeout=180):
    os.environ.pop('KERNEL_NVME', None)
    if nvme:
        os.environ['KERNEL_NVME'] = nvme
    extra = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    os.environ['TOS_QEMU_ARGS'] = (f'{extra} -drive file={img},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=p7nvme0,drive=nv0')
    if test:
        path = os.path.join(ROOT, 'target/nvme/Test.HC')
        with open(path, 'w', newline='\n') as f:
            f.write(test)
        return run_kernel.run(timeout=timeout, test=path, keys=None)
    return run_kernel.run(timeout=timeout)


def need(log, *lines):
    for line in lines:
        if line not in log:
            sys.stdout.write(log[-3000:])
            raise SystemExit(f'missing: {line!r}')
        print(f'ok   {line}')


if __name__ == '__main__':
    os.makedirs(os.path.join(ROOT, 'target/nvme'), exist_ok=True)
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'make', IMG], check=True)
    log = boot(IMG, WRITE)
    need(log, 'nvme: admitted by the QEMU development route', 'sn=p7nvme0',
         'nvme: 1 of 2 partitions mounted', 'fixture=P7 NVMe fixture: read from partition 2',
         'written', 'past end throws 767244', '=== end')
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'check', IMG, TEXT],
                   check=True)
    log = boot(IMG, READ)
    need(log, f'persist={TEXT}', '=== end')
    if os.path.exists(BLANK):
        os.remove(BLANK)
    subprocess.run([QEMU_IMG, 'create', '-f', 'raw', BLANK, '16M'], check=True, stdout=subprocess.DEVNULL)
    log = boot(BLANK)
    need(log, 'nvme: no drives', 'prompt')
    log = boot(IMG, nvme=None)
    need(log, 'nvme: refused, firmware quiescence unproven', 'prompt')
    print('nvme runs ok')
