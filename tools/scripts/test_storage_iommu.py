"""AD22.2a (#760, docs/AD22-Driver-Agent.md#storage-domains-760): QEMU's NVMe and AHCI controllers in
their own VT-d domains, image files only.

Usage: py -I tools/scripts/test_storage_iommu.py [CASE...]

Every kernel is a debug build with KERNEL_IOMMU=qemu and KERNEL_NVME=qemu or KERNEL_AHCI=qemu. Every
boot but noiommu runs on q35 with QEMU's intel-iommu, no NIC, the NVMe controller at 00:04.0 or an
ich9-ahci controller at 00:05.0 holding the test_nvme fixture image. Cases (all by default):
  nvme      compatibility profile: the fixture's write, persist and past-end runs of test_nvme pass
            confined, then a KERNEL_NVME_FAULT=forge kernel's first read names the Identify page,
            which no command maps any more: the VT-d unit records a fault of requester 0020, the
            read throws BlkDev, the page keeps its poison and the second read succeeds
  ahci      the same with test_ahci's normal runs (300 KiB file, so the whole bounce buffer was
            mapped once) and KERNEL_AHCI_FAULT=forge naming the second bounce page (requester 0028)
  tcg       the nvme forge case under TCG
  teardown  KERNEL_NVME_FAULT=timeout and KERNEL_AHCI_FAULT=timeout: the command never completes, the
            controller goes offline, the release after it reports no error and nothing faults, and the
            next read throws BlkDev. A clean release logs nothing, so the order (offline, then release)
            rests on the code (`Nvme::cmd`, `Ahci::execute_once`), not on this case
  noiommu   without intel-iommu: the compatibility profile logs that storage is unconfined and
            reads; the modern profile refuses the controller, so its NVMe driver process gets no
            grant and the boot stops (#767 edge case 5)
  driver    #767, modern profile: the NVMe driver process takes the grant and serves drive C; then
            KERNEL_NVME_FAULT=crash, hang and forge kernels run `proc::storage::fixture`: a second
            instance crashes after ringing a write's doorbell, hangs until the request's deadline, or
            forges a read onto the grant's sentinel page (one write fault of 0020, the page keeps
            its poison). The request fails with BlkDev, the controller is stopped before the pages
            are freed, and a third instance with a fresh grant token reads block 0 as the first did
  drivertcg the crash fixture under TCG
  durable   #767 acceptance 3: an installed disk whose file writes go through the driver process; its
            driver crashes during a commit's first write (crash-data) or home writes (crash-home),
            the write fails, and the next boot's driver recovers the journal and reads the file
Each case also requires the domain line of its requester and that no other requester faults.
The unconfined control is test_nvme.py and test_ahci.py. Exits 1 on the first failed oracle.
"""
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage   # noqa: E402
import run_kernel   # noqa: E402
import test_ahci   # noqa: E402
import test_durable   # noqa: E402
import test_nvme   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
IMG = 'target/storage-iommu/disk.img'
IOMMU = '-M q35 -nic none -device intel-iommu,intremap=off,aw-bits=39'
BLKDEV = test_nvme.BLKDEV
need = test_nvme.need


def args(accel, ahci, iommu=True, modern=False):
    disk = IMG
    if ahci:
        dev = ('-device ich9-ahci,id=ahci,addr=05.0 '
               f'-drive file={disk},format=raw,if=none,id=ahcidisk,cache=writeback '
               # In the boot order after the run's ESP, so OVMF connects the controller as on pc.
               '-device ide-hd,drive=ahcidisk,bus=ahci.0,serial=p7ahci0,write-cache=on,bootindex=1')
    else:
        dev = f'-drive file={disk},format=raw,if=none,id=nv0 -device nvme,serial=p7nvme0,drive=nv0,addr=04.0'
    base = IOMMU if iommu else '-M q35 -nic none'
    # The modern profile needs SMEP and SMAP, which WHPX passes through only with -cpu host.
    # TCG's default CPU lacks them; `max` has both.
    cpu = (' -cpu host' if accel == 'whpx' else ' -cpu max') if modern else ''
    return f'-accel {accel}{cpu} {base} {dev}'


def boot(test, ahci=False, fault=None, accel='whpx', iommu=True, profile=None, timeout=180, sup='nvme_sup.rs'):
    kind = 'AHCI' if ahci else 'NVME'
    env = {k: None for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_AHCI_FAULT', 'KERNEL_USB',
                             'KERNEL_HDA', 'KERNEL_NET', 'KERNEL_JOURNAL_FAULT')}
    env.update({f'KERNEL_{kind}': 'qemu', 'KERNEL_IOMMU': 'qemu', f'KERNEL_{kind}_FAULT': fault})
    path = None
    if test:
        path = os.path.join(ROOT, 'target/storage-iommu/Test.HC')
        with open(path, 'w', newline='\n') as f:
            f.write(test)
    return run_kernel.run(timeout=timeout, test=path, keys=None if test else run_kernel.REBOOT,
                          qemu_args=args(accel, ahci, iommu, profile == b'modern'), build_env=env,
                          boot_profile=profile, image=modern_image(sup) if profile == b'modern' else None)


def modern_image(sup='nvme_sup.rs'):
    """The boot image of the modern boots: Modern/Run.TXT lists tools/fixtures/ad22/`sup`, by default
    nvme_sup.rs, a supervisor that ends at once, so the boot ends once the NVMe driver process ended
    (#767)."""
    out = os.path.join(ROOT, 'target/storage-iommu')
    over = os.path.join(out, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    rustc = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))
    subprocess.run([rustc, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
                    '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
                    '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
                    '-o', os.path.join(over, 'Modern', 'Sup.ELF'),
                    os.path.join(ROOT, 'tools/fixtures/ad22', sup)], check=True)
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write('/Modern/Sup.ELF\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    path = os.path.join(out, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def confined(log, sid):
    """The domain line of `sid` and no fault of any other requester."""
    if not re.search(rf'^iommu: domain=\d+ sid={sid} ', log, re.M):
        sys.stdout.write(log[-3000:])
        raise SystemExit(f'missing: domain of {sid}')
    print(f'ok   domain of requester {sid}')
    others = [m for m in re.findall(r'^iommu: fault sid=(\w+) ', log, re.M) if m != sid]
    if others:
        raise SystemExit(f'faults of other requesters: {others}')


def forged(log, sid, name):
    """The forged read faulted once with `sid` on the page it named, which kept its poison."""
    m = re.search(rf'^{name}: forged page unchanged bytes=4096 page=(0x[0-9a-f]+)\r?$', log, re.M)
    if not m:
        sys.stdout.write(log[-3000:])
        raise SystemExit(f'missing: {name}: forged page unchanged')
    page = m.group(1)
    faults = re.findall(rf'^iommu: fault sid={sid} reason=\d+ write page={page} ', log, re.M)
    if len(faults) != 1:
        sys.stdout.write(log[-3000:])
        raise SystemExit(f'want one write fault of {sid} on {page}, got {len(faults)}')
    print(f'ok   one write fault of {sid} on the forged page {page}, which is unchanged')
    need(log, 'first throws ' + BLKDEV, 'second ok', '=== end')
    if f'{name}: offline' in log:
        raise SystemExit('the forged read took the controller offline')


def fresh():
    os.makedirs(os.path.join(ROOT, 'target/storage-iommu'), exist_ok=True)
    subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'make', IMG], check=True)


def nvme(accel='whpx'):
    fresh()
    if accel == 'whpx':
        log = boot(test_nvme.WRITE)
        need(log, 'nvme: 1 of 2 partitions mounted', 'fixture=P7 NVMe fixture: read from partition 2', 'written',
             'past end throws 767244', '=== end')
        confined(log, '0020')
        subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mknvme_fixture.py'), 'check', IMG,
                        test_nvme.TEXT], check=True)
        log = boot(test_nvme.READ)
        need(log, f'persist={test_nvme.TEXT}', '=== end')
        confined(log, '0020')
    log = boot(test_nvme.TWICE, fault='forge', accel=accel)
    need(log, 'nvme: injecting fault forge')
    confined(log, '0020')
    forged(log, '0020', 'nvme')


def ahci():
    fresh()
    write = test_nvme.WRITE.replace(test_nvme.TEXT, test_ahci.TEXT).replace(
        f',{len(test_nvme.TEXT)});', f',{len(test_ahci.TEXT)});')
    log = boot(write + test_ahci.LARGE, ahci=True)
    need(log, 'ahci: 1 of 2 partitions mounted', 'written', 'past end throws 767244', 'large=1',
         'ahci: FLUSH CACHE EXT completed', '=== end')
    confined(log, '0028')
    log = boot(test_nvme.READ.replace(test_nvme.TEXT, test_ahci.TEXT) + test_ahci.VERIFY_LARGE, ahci=True)
    need(log, f'persist={test_ahci.TEXT}', 'large reboot=1', '=== end')
    confined(log, '0028')
    log = boot(test_nvme.TWICE, ahci=True, fault='forge')
    need(log, 'ahci: injecting fault forge')
    m = re.search(r'^ahci: forging page=0x[0-9a-f]+ widest=(\d+)\r?$', log, re.M)
    if not m or int(m.group(1)) < 2:
        raise SystemExit('the forged page was never mapped by an earlier command')
    confined(log, '0028')
    forged(log, '0028', 'ahci')


def teardown():
    """Edge case 2: a command that never completes takes the controller offline; the release reports no
    error and nothing faults. The offline-before-release order is the code's, not observed here."""
    fresh()
    for ahci, name, sid in ((False, 'nvme', '0020'), (True, 'ahci', '0028')):
        log = boot(test_nvme.TWICE, ahci=ahci, fault='timeout')
        need(log, f'{name}: injecting fault timeout', 'first throws ' + BLKDEV, f'{name}: offline',
             *(['ahci: offline reason=timeout'] if ahci else []),
             'second throws ' + BLKDEV, '=== end')
        confined(log, sid)
        if f'{name}: IOMMU release' in log or 'iommu: fault sid=' in log:
            raise SystemExit(f'{name}: the release after the timeout failed or faulted')
        print(f'ok   {name}: offline, release clean')


def noiommu():
    fresh()
    log = boot(test_nvme.TWICE, iommu=False)
    need(log, 'nvme: storage unconfined: absent DMAR', 'first ok', 'second ok', '=== end')
    # #767: the modern profile's driver process gets no grant, so the boot stops (edge case 5).
    log = boot(None, iommu=False, profile=b'modern', timeout=90)
    need(log, 'nvme grant: refused absent DMAR',
         'modern profile refused: the NVMe driver process did not start')
    if 'nvme: 1 of 2 partitions mounted' in log:
        raise SystemExit('the modern profile mounted unconfined storage')


# The driver process's pids count down from the top of the pid range (`proc::storage::spawn`).
DRIVER_PID = (1 << 26) - 1


def stopped_before_freed(log, pid):
    """Edge case 1: the grant of `pid` closed with bus mastering off and the controller reset before
    its pages were freed."""
    i = log.find(f'proc {pid} device grant released')
    j = log.rfind('nvme grant: stopped bme=0 en=0 rdy=0', 0, i)
    k = log.rfind('nvme grant: closed stop=Ok(()) leaves=Ok(())', 0, i)
    if i < 0 or j < 0 or k < j:
        sys.stdout.write(log[-3000:])
        raise SystemExit(f'proc {pid}: no stop and close before its pages were freed')
    print(f'ok   proc {pid}: stopped, leaves cleared, then its pages freed')


def ended(log):
    """The supervisor ended, the kernel told the driver to end, every process ended, and the counts at
    the start (before the driver) and the end (after it) agree but for the heap."""
    need(log, 'nvme driver: proc ', ' told to end', 'modern: every process has ended')
    counts = {m.group(1): m.group(2) for m in re.finditer(r'^modern counts (\w+): (.*?)\r?$', log, re.M)}
    start, end = (re.sub(r' heap \d+', '', counts.get(k, '')) for k in ('start', 'end'))
    if not start or start != end or not end.endswith('handles 0 channels 0 queued 0'):
        raise SystemExit(f'counts differ: {counts}')
    print('ok   counts equal at the start and the end')


def driver(accel='whpx', faults=('crash', 'hang', 'forge')):
    """#767 in the modern profile: the NVMe driver process serves drive C, and each fixture's armed
    second instance fails one request, is ended with the controller stopped, and a third instance with a
    fresh grant token reads block 0 as the first did."""
    fresh()
    log = boot(None, profile=b'modern', accel=accel, timeout=120)
    need(log, f'proc {DRIVER_PID} device grant 00:04.0', f'nvme driver: proc {DRIVER_PID} serves blocks=',
         'nvme: served by the driver process', 'nvme: 1 of 2 partitions mounted')
    confined(log, '0020')
    ended(log)
    for f in faults:
        log = boot(None, fault=f, profile=b'modern', accel=accel, timeout=180)
        armed, third = DRIVER_PID - 1, DRIVER_PID - 2
        need(log, 'nvme: 1 of 2 partitions mounted', f'nvme driver: fixture {f}: first read Ok(())',
             f'nvme driver: fixture {f}: request Err(BlkDev)',
             f'nvme driver: fixture {f}: restarted Ok(()) read Ok(()) same true')
        tokens = re.findall(r'^proc \d+ device grant 00:04\.0 token (\d+) ', log, re.M)
        if len(tokens) != 3 or len(set(tokens)) != 3:
            raise SystemExit(f'{f}: want three grants with fresh tokens, got {tokens}')
        print(f'ok   {f}: three instances, tokens {tokens}')
        if f == 'crash':
            need(log, f'proc {armed} fault 6 ')
        elif f == 'hang':
            need(log, 'nvme driver: fixture: hanging', f'nvme driver: ending proc {armed}: request timed out')
        else:
            m = re.search(r'^nvme grant: ready .* sentinel=(0x[0-9a-f]+)\r?$', log, re.M)
            page = m and m.group(1)
            need(log, f'proc {armed} device fault reason ', f'iommu: faulted page unchanged bytes=4096 page={page}')
            if len(re.findall(rf'^iommu: fault sid=0020 reason=\d+ write page={page} ', log, re.M)) != 1:
                raise SystemExit('forge: want one write fault of 0020 on the sentinel')
        stopped_before_freed(log, armed)
        confined(log, '0020')
        ended(log)
        # The third instance keeps its grant until the kernel tells it to end.
        if log.find(f'proc {third} device grant released') < log.find(f'nvme driver: proc {third} told to end') \
                or 'halted' in log.splitlines():
            raise SystemExit(f'{f}: the third instance lost its grant early or the kernel halted')


DUR_SIZE = 256 << 10   # tools/fixtures/ad22/nvme_dur.rs SIZE


def durable(accel='whpx'):
    """#767 acceptance 3 on an installed (journaled) disk, every file write through the modern profile's
    NVMe driver process: a normal boot writes Dur.TXT; a `crash-data` boot's driver crashes on the commit's
    first write (header stays clear; after a yield the scheduler's restarted driver serves a read of the
    old version, and the next boot replays nothing and reads it too); a
    `crash-home` boot's driver crashes on the first home write after the committed header (the next boot
    replays it and reads the new version). Each crashed write fails with an I/O error, the controller is
    stopped before the pages are freed, and a restarted driver serves the next boot's reads."""
    full = os.path.join(ROOT, IMG)
    os.makedirs(os.path.dirname(full), exist_ok=True)
    if os.path.exists(full):
        os.remove(full)
    subprocess.run([test_durable.QEMU_IMG, 'create', '-f', 'raw', full, '512M'], check=True,
                   stdout=subprocess.DEVNULL)
    log = boot(test_durable.INSTALL, accel=accel)
    need(log, 'install: done', 'r=1')

    def dur(fault=None):
        return boot(None, fault=fault, profile=b'modern', accel=accel, sup='nvme_dur.rs')

    log = dur()
    need(log, f'nvme driver: proc {DRIVER_PID} serves blocks=', 'nvme: 1 of 6 partitions mounted',
         'replayed 0 blocks', 'dur=none', 'dur new=A close=0')
    confined(log, '0020')
    last = 'A'
    for fault, committed in (('crash-data', False), ('crash-home', True)):
        new = chr(ord(last) + 1)
        log = dur(fault)
        armed = DRIVER_PID - 1
        need(log, f'nvme driver: fixture {fault}: armed instance Ok(())', f'dur={last} size={DUR_SIZE} same={DUR_SIZE}',
             f'proc {armed} fault 6 ', f'dur new={new} close=-', f'nvme driver: restarted as proc {DRIVER_PID - 2}')
        stopped_before_freed(log, armed)
        if not committed:
            # The scheduler's restarted instance serves the same boot's next read: the old version.
            again = f'dur again={last} size={DUR_SIZE} same={DUR_SIZE}'
            need(log, again)
            if log.find(f'nvme driver: restarted as proc {DRIVER_PID - 2}') > log.find(again):
                raise SystemExit('the read after the crash came before the restart')
        confined(log, '0020')
        header = test_durable.journal_header(IMG)
        if (header[:8] == b'TOSJRNL1') != committed or (not committed and header != bytes(512)):
            raise SystemExit(f'unexpected journal header after {fault}: {header[:40].hex()}')
        print(f'ok   journal header after {fault}: {"committed" if committed else "clear"}')
        kept = new if committed else last
        log = dur()
        need(log, 'nvme: 1 of 6 partitions mounted', 'journal: partition',
             f'dur={kept} size={DUR_SIZE} same={DUR_SIZE}', f'dur new={chr(ord(kept) + 1)} close=0')
        if ('replayed 0 blocks' not in log) != committed:
            raise SystemExit(f'replay after {fault}: want {committed}')
        print(f'ok   after {fault} the drive holds {kept}, replayed={committed}')
        last = chr(ord(kept) + 1)


CASES = {'nvme': nvme, 'ahci': ahci, 'tcg': lambda: nvme('tcg'), 'teardown': teardown, 'noiommu': noiommu,
         'driver': driver, 'drivertcg': lambda: driver('tcg', ('crash',)), 'durable': durable}

if __name__ == '__main__':
    os.environ.setdefault('CARGO_BUILD_JOBS', '4')
    chosen = sys.argv[1:] or list(CASES)
    for c in chosen:
        if c not in CASES:
            raise SystemExit(__doc__)
    for c in chosen:
        print(f'== {c}')
        CASES[c]()
    print('storage iommu runs ok')
