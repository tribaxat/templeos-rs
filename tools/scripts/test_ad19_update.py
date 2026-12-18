"""AD19 good, bad and cut updates (U6, #311; docs/AD19-Update.md "test_ad19_update.py (U6)"), image files only.

Usage: py -I tools/scripts/test_ad19_update.py

Every kernel and the selector are KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https builds; every boot
uses -accel whpx -cpu host (TOS_QEMU_ARGS_BASE overrides the accelerator part) with QEMU's user network, where
update_server.py on the host's loopback is 10.0.2.2. The candidate's bytes travel over that plain TCP
connection; the supervisor fixture tools/fixtures/ad19/sup.rs asks the server for each fixture's plan.
Set-up, in target/ad19update/:
  * update_sign.py makes a throwaway key (and a second one for the wrong signature); the supervisor is
    built with the first's public key. The candidate is the run's kernel and a RAM disk image holding only
    /Modern (the fixture, argument `candidate`), signed as u6-candidate (Upd). The fault kernels
    (KERNEL_UPDATE_FAULT) are built once each and kept as K-<point>.efi; the candidates Halt, Conf and
    ConfF are the candidate image with the halt, confirm and confirm-flushed kernels.
  * base.img: a compatibility boot installs onto a blank 512 MiB disk (slot A's image: the tree and /Modern
    with the supervisor, argument `update <port>`, and `probe`); a compatibility boot through the selector
    writes the project file C:/Modern/Files/u/Keep.TXT. Both run a kernel without KERNEL_NET and no NIC (the
    install boot of a KERNEL_NET kernel stalls); then check_install.py writes K.efi, the network kernel,
    into slot A with a manifest of version installed, and the record's stamp of A.
Each fixture starts from a copy of base.img (or of activated.img, the good fixture's disk after its
activation) as disk.img and boots it through the selector in the modern profile. After every fixture
Keep.TXT keeps its SHA-256, read on the host from the RedSea data partition, and check_install.py's
reader gives the record and the slots the fixture expects. No boot halts but at the fault point the
fixture builds in. Host-made states use check_install.py's writers: the fault kernels slot, state and
state-flushed are written into slot A (and the record's stamp of A) so the running kernel cuts its own
writes; halt, confirm and confirm-flushed candidates are written into B as a trial with two tries.
  good       stage B, activate, reboot (B trial with one try left, confirms), reboot (B active, A and B
             confirmed); a staging during the trial is E_EXIST
  badman     an unconfined non-supervisor probe gets E_RIGHTS for calls 37 and 38; BEGIN with an unknown
             line, a reordered line, an image over 112 MiB, a short digest, abi 2: E_INVAL or E_LIMIT;
             slot B's partition and the boot-state partition keep their SHA-256
  wrongsig   a manifest signed by another key is refused before BEGIN; a correct one with one image byte
             changed ends in E_INVAL at END, B has no header, ACTIVATE is E_INVAL; the next boot runs A
  halt       a candidate that halts at boot: boots 2 and 3 run B and halt, boot 4 runs A, B failed reason 2
  slot       KERNEL_UPDATE_FAULT=slot halts END before the header: the next boot runs A, B does not verify,
             a second stage succeeds; one image byte of the staged B flipped: ACTIVATE is E_INVAL (R06)
  flip       one image byte of the activated B flipped: the selector drops the trial (reason 1), runs A
  state      =state: A, no trial; =state-flushed: B as a trial, which confirms
  torn       the newer record copy of the activated disk torn halfway: the older copy wins, A runs
  confirm    =confirm: B's second trial (its kernel replaced on the host) confirms; =confirm-flushed: B
             active and confirmed
The confined probe's E_RIGHTS for both calls is test_ad16_policy.py's.
Exits 1 on the first failed oracle, 2 when the CPU lacks what the modern profile needs.
"""
import hashlib
import os
import shutil
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install as ci   # noqa: E402
import mkimage   # noqa: E402
import redsea_extract   # noqa: E402
import run_kernel   # noqa: E402
import test_ad13_https as https   # noqa: E402
import test_ad6_memory as mem   # noqa: E402
import test_install   # noqa: E402
import update_server   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OUT = os.path.join(ROOT, 'target', 'ad19update')
BASE, ACTIVATED, DISK = (f'target/ad19update/{n}.img' for n in ('base', 'activated', 'disk'))
SIGN = [sys.executable, '-I', os.path.join(HERE, 'update_sign.py')]
CHECK = test_install.CHECK
FAULTS = ('halt', 'confirm', 'confirm-flushed', 'slot', 'state', 'state-flushed')
KEEP_TEXT = 'AD19 U6: this project file outlives every update.\n'
KEEP = ('DirMk("C:/Modern");\nDirMk("C:/Modern/Files");\nDirMk("C:/Modern/Files/u");\n'
        f'"keep=%d\\n",FileWrite("C:/Modern/Files/u/Keep.TXT","{KEEP_TEXT[:-1]}\\n",{len(KEEP_TEXT)})>0;\n')
MODERN = b'modern\n'
REQUESTS = 46   # the plans and files the fixtures ask update_server.py for


def path(name):
    return os.path.join(OUT, name)


def overlay(name, lines):
    """A directory with /Modern/Ad19Sup.ELF and Run.TXT, one line per argument string in `lines`."""
    over = path(name)
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    shutil.copyfile(path('Ad19Sup.ELF'), os.path.join(over, 'Modern', 'Ad19Sup.ELF'))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(''.join(f'/Modern/Ad19Sup.ELF {a}\n' for a in lines))
    return over


def write(name, data):
    with open(path(name), 'wb') as f:
        f.write(data)
    return path(name)


def sign(kernel, image, out, key='key'):
    subprocess.run(SIGN + ['sign', kernel, image, 'u6-candidate', path(out), '--dir', path(key)], check=True,
                   stdout=subprocess.DEVNULL)


def build(port):
    """Keys, the supervisor, the kernels and the candidates; returns slot A's image path."""
    for k in ('key', 'other'):
        shutil.rmtree(path(k), ignore_errors=True)
        subprocess.run(SIGN + ['init', '--dir', path(k)], check=True, stdout=subprocess.DEVNULL)
    os.environ['AD19_UPDATE_KEY'] = subprocess.run(SIGN + ['key', '--dir', path('key')], check=True,
                                                   capture_output=True, text=True).stdout.strip()
    mem.OUT = OUT
    https.build_app(os.path.join('tools', 'fixtures', 'ad19', 'sup.rs'), 'Ad19Sup.ELF')
    for f in FAULTS:
        os.environ['KERNEL_UPDATE_FAULT'] = f
        mem.build_kernel()
        shutil.copyfile(mem.KERNEL, path(f'K-{f}.efi'))
    del os.environ['KERNEL_UPDATE_FAULT']
    mem.build_kernel()   # the run's kernel, installed into slot A and the good candidate's
    shutil.copyfile(mem.KERNEL, path('K.efi'))
    cand = write('Cand.IMG', mkimage.build_image([overlay('cand', [f'candidate {port}'])], free_mb=1))
    flipped = bytearray(open(cand, 'rb').read())
    flipped[len(flipped) // 2] ^= 1
    write('Flip.IMG', bytes(flipped))
    sign(path('K.efi'), cand, 'Upd')
    sign(path('K.efi'), cand, 'Other', 'other')
    for out, f in (('Halt', 'halt'), ('Conf', 'confirm'), ('ConfF', 'confirm-flushed')):
        sign(path(f'K-{f}.efi'), cand, out)
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = overlay('slota', [f'update {port}', 'probe'])
    return write('SlotA.IMG', mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))


def panel_updates(log, *states):
    """The panel's update indicator (GUI18) takes these states in this order, from the first line."""
    seen = [line.split('update=')[1].split()[0] for line in log.splitlines() if line.startswith('desk status ')]
    if [s for i, s in enumerate(seen) if i == 0 or s != seen[i - 1]] != list(states):
        raise SystemExit(f'panel update states {seen}, expected {list(states)}')
    print(f'ok   panel update {" ".join(states)}')


def boot(srv, plan='check', profile=MODERN, test='"no Test.HC\\n";\n', halt=None):
    """One boot of disk.img through the selector with the server's plan; the kernel must not halt, but at
    the fault point `halt`, which it must reach."""
    srv.plan = plan
    os.environ['TOS_QEMU_ARGS'] = (f'{os.environ["TOS_QEMU_ARGS_BASE"]} -drive file={DISK},format=raw,if=none,'
                                   'id=nv0 -device nvme,serial=ad19u0,drive=nv0')
    with open(path('Test.HC'), 'w', newline='\n') as f:
        f.write(test)
    log = run_kernel.run(timeout=300, test=path('Test.HC'), keys=None, selector=True, boot_profile=profile)
    boot.n += 1
    with open(path(f'boot{boot.n:02}.log'), 'w', newline='\n') as f:
        f.write(log)
    print(f'boot {boot.n}: plan {plan}' + (f', fault {halt}' if halt else ''))
    if 'refused: CPU lacks' in log:
        print('not run: the CPU lacks what the modern profile needs')
        sys.exit(2)
    lines = log.splitlines()
    if halt:
        test_install.need(log, f'update: fault point {halt}, halting')
    elif profile and any(x == 'halted' or x.startswith('fault 0x') for x in lines):
        sys.stdout.write(log[-3000:])
        raise SystemExit('the kernel halted or dumped a fault')
    for x in lines:
        if x.startswith(('select: starting', 'ad19 status', 'test ad19.', 'update: ')):
            print('    ', x)
    return log


boot.n = 0


def copy(src, dst):
    """Copies an image and syncs it, so the guest's first NVMe flush does not wait for the host's cache
    (the kernel's command limit is 1 s)."""
    shutil.copyfile(src, dst)
    with open(dst, 'r+b') as f:
        os.fsync(f.fileno())


def fresh(name, src=BASE):
    print(f'== {name}')
    copy(os.path.join(ROOT, src), os.path.join(ROOT, DISK))


def state():
    """(the winning record, the next copy to write, [slot A verifies, slot B verifies]) of disk.img."""
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        copies = [ci.read_blocks(f, ci.STATE_START + c, 1) for c in ci.COPY_AT]
        ok = [ci.verify_slot(f, s)[0] is not None for s in (ci.SLOT_A, ci.SLOT_B)]
    _, r, nxt, _ = ci.winner(copies)
    return r, nxt, ok


def expect(slots, **want):
    r, _, ok = state()
    got = {k: r[k] for k in want} if r else None
    print(f'     record {r}, slots verify {ok}')
    if got != want or ok != slots:
        raise SystemExit(f'record or slots: want {want} {slots}, got {got} {ok}')


def keep(want):
    """Keep.TXT's SHA-256 on the data partition of disk.img must be `want`."""
    out = path('data')
    shutil.rmtree(out, ignore_errors=True)
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        f.seek(ci.DATA_START * ci.BLK)
        root = struct.unpack_from('<q', f.read(ci.BLK), 24)[0]
        f.seek(root * ci.BLK)
        size = struct.unpack_from('<q', f.read(64), 48)[0]
        redsea_extract.walk(f, root, size, out, {'files': 0, 'bytes': 0, 'failed': []})
    with open(os.path.join(out, 'Modern', 'Files', 'u', 'Keep.TXT'), 'rb') as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != want:
        raise SystemExit(f'Keep.TXT changed: {got}, want {want}')
    print(f'     Keep.TXT sha256 {got}')


def tool(*args):
    out = subprocess.run(CHECK + list(args), check=True, capture_output=True, text=True).stdout
    print('    ', out.strip())


def write_slot(letter, *files):
    """Writes slot `letter` and the next record copy, which vouches for the slot's new stamp."""
    tool('write-slot', DISK, letter, *files)
    _, nxt, _ = state()
    tool('write-record', DISK, str(nxt), f'stamp_{letter}=slot')


def trial(cand):
    """The candidate `cand` written into B as a trial with two tries, as an activation leaves it."""
    tool('write-slot', DISK, 'b', path(f'K-{FAULT_OF[cand]}.efi'), path('Cand.IMG'), path(f'{cand}.MAN'),
         path(f'{cand}.SIG'))
    _, nxt, _ = state()
    tool('write-record', DISK, str(nxt), 'trial=1', 'tries=2', 'stamp_b=slot')


FAULT_OF = {'Halt': 'halt', 'Conf': 'confirm', 'ConfF': 'confirm-flushed'}


def region_sha(start, blocks):
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        return hashlib.sha256(ci.read_blocks(f, start, blocks)).hexdigest()


def main():
    os.makedirs(OUT, exist_ok=True)
    os.makedirs(test_install.DIR, exist_ok=True)   # source_boot writes its Test.HC there
    test_install.env()
    net = {'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
    os.environ.update(net)
    os.environ.pop('KERNEL_UPDATE_FAULT', None)
    accel = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
    srv = update_server.Server({})
    slot_a = build(srv.port)
    # The compatibility boots of the set-up run without the NIC: a KERNEL_NET kernel's install boot stalls.
    for k in net:
        del os.environ[k]
    os.environ['TOS_QEMU_ARGS_BASE'] = accel + ' -cpu host'
    srv.files = {'Upd.MAN': path('Upd.MAN'), 'Upd.SIG': path('Upd.SIG'), 'Upd.KER': path('K.efi'),
                 'Upd.IMG': path('Cand.IMG'), 'Flip.IMG': path('Flip.IMG'), 'Other.MAN': path('Other.MAN'),
                 'Other.SIG': path('Other.SIG')}

    print('== base')
    test_install.blank(BASE, '512M')
    log = test_install.source_boot(BASE, image=slot_a)
    test_install.need(log, 'install: done', 'r=1')
    copy(os.path.join(ROOT, BASE), os.path.join(ROOT, DISK))
    test_install.need(boot(srv, profile=None, test=KEEP), 'select: starting slot A', 'keep=1')
    # Slot A gets the network kernel K.efi, with the installer's kind of manifest (version installed).
    with open(path('SlotA.IMG'), 'rb') as f, open(path('K.efi'), 'rb') as k:
        write('Inst.MAN', ci.manifest(k.read(), f.read()))
    write('Inst.SIG', b'')
    write_slot('a', path('K.efi'), path('SlotA.IMG'), path('Inst.MAN'), path('Inst.SIG'))
    os.environ.update(net)
    os.environ['TOS_QEMU_ARGS_BASE'] = https.QEMU.format(legacy='on').replace('-accel whpx', accel)
    copy(os.path.join(ROOT, DISK), os.path.join(ROOT, BASE))
    want = hashlib.sha256(KEEP_TEXT.encode()).hexdigest()
    keep(want)
    expect([True, False], active=0, trial=0xFF, confirmed=1)

    fresh('good')
    log = boot(srv, 'good')
    test_install.need(log, 'select: starting slot A', 'boot profile: modern', 'test ad19.stage pass',
                      'test ad19.activate pass', 'update: slot B staged', 'update: slot B is the trial',
                      'ad19 done ok')
    panel_updates(log, 'U+', 'U~')   # GUI18: none waiting, then the activated candidate
    expect([True, True], active=0, trial=1, tries=2, confirmed=1)
    copy(os.path.join(ROOT, DISK), os.path.join(ROOT, ACTIVATED))
    # One try left on the first trial boot (the selector spent one).
    log = boot(srv)
    test_install.need(log, 'select: starting slot B as a trial', 'ad19 candidate running',
                      'ad19 status booted 1 trial_boot true active 0 trial 1 tries 1 ',
                      'test ad19.confirm pass', 'update: slot B confirmed', 'ad19 done ok')
    panel_updates(log, 'U!', 'U+')   # GUI18: the unconfirmed trial, then confirmed
    test_install.need(boot(srv), 'select: starting slot B', 'ad19 candidate running', 'test ad19.kept pass',
                      'ad19 done ok')
    expect([True, True], active=1, trial=0xFF, tries=0, confirmed=3)
    keep(want)

    fresh('badman')
    before = region_sha(ci.SLOT_B, ci.SLOT_BLKS), region_sha(ci.STATE_START, ci.STATE_BLKS)
    test_install.need(boot(srv, 'badman'), 'test ad19.nonsup pass', 'test ad19.probe pass', 'test ad19.badman pass',
                      'ad19 done ok')
    if (region_sha(ci.SLOT_B, ci.SLOT_BLKS), region_sha(ci.STATE_START, ci.STATE_BLKS)) != before:
        raise SystemExit('badman: slot B or the boot-state partition changed')
    print('     slot B and the boot-state partition unchanged')
    keep(want)

    fresh('wrongsig')
    test_install.need(boot(srv, 'wrongsig'), 'test ad19.wrongsig pass', 'ad19 done ok')
    test_install.need(boot(srv), 'select: starting slot A', 'ad19 status booted 0 trial_boot false active 0 '
                      'trial 255 tries 0 confirmed 1 failed 255 reason 0 A true installed B false')
    expect([True, False], active=0, trial=0xFF, confirmed=1)
    keep(want)

    fresh('halt')
    trial('Halt')
    for _ in range(2):
        test_install.need(boot(srv, halt='halt'), 'select: starting slot B as a trial')
    test_install.need(boot(srv), 'select: starting slot A', 'ad19 status booted 0 trial_boot false active 0 '
                      'trial 255 tries 0 confirmed 1 failed 1 reason 2')
    expect([True, True], active=0, trial=0xFF, confirmed=1, failed=1, reason=2)
    keep(want)

    fresh('slot')
    write_slot('a', path('K-slot.efi'), path('SlotA.IMG'))
    test_install.need(boot(srv, 'stage', halt='slot'), 'select: starting slot A', 'update: staging slot B')
    expect([True, False], active=0, trial=0xFF, confirmed=1)
    write_slot('a', path('K.efi'), path('SlotA.IMG'))
    test_install.need(boot(srv, 'stage'), 'select: starting slot A', 'test ad19.stage pass',
                      'update: slot B staged', 'ad19 done ok')
    expect([True, True], active=0, trial=0xFF, confirmed=1)
    tool('flip', DISK, 'b', str(ci.IMAGE_AT * ci.BLK + 4096))
    before = region_sha(ci.STATE_START, ci.STATE_BLKS)
    test_install.need(boot(srv, 'activate-refused'), 'update: slot B does not verify', 'test ad19.reverify pass',
                      'ad19 done ok')
    if region_sha(ci.STATE_START, ci.STATE_BLKS) != before:
        raise SystemExit('slot: the refused ACTIVATE wrote the boot-state partition')
    print('     boot-state partition unchanged')
    expect([True, False], active=0, trial=0xFF, confirmed=1)
    keep(want)

    fresh('flip', ACTIVATED)
    tool('flip', DISK, 'b', str(ci.IMAGE_AT * ci.BLK + 4096))
    test_install.need(boot(srv), 'select: starting slot A', 'ad19 status booted 0 trial_boot false active 0 '
                      'trial 255 tries 0 confirmed 1 failed 1 reason 1')
    expect([True, False], active=0, trial=0xFF, confirmed=1, failed=1, reason=1)
    keep(want)

    fresh('state')
    write_slot('a', path('K-state.efi'), path('SlotA.IMG'))
    test_install.need(boot(srv, 'good', halt='state'), 'test ad19.stage pass')
    expect([True, True], active=0, trial=0xFF, confirmed=1)
    test_install.need(boot(srv), 'select: starting slot A', 'ad19 status booted 0 trial_boot false active 0 '
                      'trial 255')
    keep(want)
    fresh('state-flushed')
    write_slot('a', path('K-state-flushed.efi'), path('SlotA.IMG'))
    test_install.need(boot(srv, 'good', halt='state-flushed'), 'test ad19.stage pass')
    expect([True, True], active=0, trial=1, tries=2, confirmed=1)
    test_install.need(boot(srv), 'select: starting slot B as a trial', 'test ad19.confirm pass',
                      'update: slot B confirmed')
    expect([True, True], active=1, trial=0xFF, confirmed=3)
    keep(want)

    fresh('torn', ACTIVATED)
    with open(os.path.join(ROOT, DISK), 'rb') as f:
        win = ci.winner([ci.read_blocks(f, ci.STATE_START + c, 1) for c in ci.COPY_AT])[0]
    tool('write-record', DISK, str(win), 'torn=256')
    expect([True, True], active=0, trial=0xFF, confirmed=1)
    test_install.need(boot(srv), 'select: starting slot A', 'ad19 status booted 0 trial_boot false active 0 '
                      'trial 255')
    keep(want)

    fresh('confirm')
    trial('Conf')
    test_install.need(boot(srv, halt='confirm'), 'select: starting slot B as a trial')
    expect([True, True], active=0, trial=1, tries=1, confirmed=1)
    tool('write-slot', DISK, 'b', path('K.efi'), path('Cand.IMG'), path('Upd.MAN'), path('Upd.SIG'))
    _, nxt, _ = state()
    tool('write-record', DISK, str(nxt), 'stamp_b=slot')
    test_install.need(boot(srv), 'select: starting slot B as a trial', 'test ad19.confirm pass',
                      'update: slot B confirmed')
    expect([True, True], active=1, trial=0xFF, confirmed=3)
    keep(want)
    fresh('confirm-flushed')
    trial('ConfF')
    test_install.need(boot(srv, halt='confirm-flushed'), 'select: starting slot B as a trial')
    expect([True, True], active=1, trial=0xFF, confirmed=3)
    test_install.need(boot(srv), 'select: starting slot B', 'test ad19.kept pass')
    keep(want)
    print(f'server: {len(srv.log)} requests, {sorted(set(x.split()[0] for x in srv.log))}')
    if len(srv.log) != REQUESTS or any(x.startswith('error') for x in srv.log):
        raise SystemExit(f'server: want {REQUESTS} requests without an error, got {srv.log}')
    print('test_ad19_update: ok')
    return 0


if __name__ == '__main__':
    sys.exit(main())
