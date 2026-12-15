"""GUI29 (#380). Change the time zone in installed Settings on a QEMU NVMe disk.

A development boot tests a second authorized writer and composed client frames.
Release boot 1 (scale 1) launches Settings from the launcher, refuses +15:00 in the
application (E_INVAL, no call made), saves +5:30,
then starts the same package from Term, whose copy lacks the right and is refused.
Boot 2 (scale 2) reboots the disk, reads +5:30 back, saves -3:30 and shows the
other pages. Boot 3 (scale 1) reads -3:30 back. Exit 2 means not run.
"""
import hashlib
import os
from pathlib import Path
import re
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distribution as dist
import mkimage
import run_kernel
import test_install as install
from test_display import fnv, ppm

ROOT = dist.ROOT
OUT = ROOT / 'target/gui29'
DISK = 'target/gui29/disk.img'

# Built only into the separate development boot. The supervisor grants Settings
# and a one-shot writer independently. Neither uses the installed launcher.
PROBE = r'''
#![no_std]
#![no_main]
extern crate alloc;
#[path = "kit/sdk/tos.rs"]
mod tos;
use tos::*;

fn granted(index: u64) -> [u64; 4] {
    let mut h = [0; 4];
    assert_eq!(spawn(index, 0, &mut h), 0);
    assert_eq!(process_grant(h[0], GRANT_SETTINGS), 0);
    h
}

fn write(line: &[u8]) {
    let h = granted(1);
    assert_eq!(send(h[1], line), 0);
    assert_eq!(wait(h[0]), 0);
    for handle in &h[..3] { close(*handle); }
}

fn main() -> u32 {
    let mut buf = [0; CHUNK];
    if args().next() == Some(b"writer") {
        let n = stdin(&mut buf);
        return u32::from(n <= 0 || settings_write(&buf[..n as usize]) != 0);
    }
    let app = granted(2);
    let mut step = 0;
    loop {
        let n = recv(app[2], &mut buf);
        if n <= 0 { return 1; }
        let frame = &buf[..n as usize];
        debug(frame);
        match (step, frame) {
            (0, b"0 2 dark blue +5:30") => {
                write(b"theme=light");
                write(b"accent=green");
            }
            (1, b"0 2 light green +5:30") => {
                debug(b"screen");
                debug(b"live frame");
            }
            (2, b"0 1 light green UTC+05:30") => write(b"utc_offset_minutes=0"),
            (3, b"0 1 light green UTC+00:00") => { debug(b"clean refreshed"); }
            (4, b"1 0 light green UTC+00:00") => {
                debug(b"screen");
                debug(b"network frame");
            }
            (5, b"2 0 light green UTC+00:00") => {
                debug(b"screen");
                debug(b"about frame");
            }
            _ => continue,
        }
        step += 1;
    }
}
'''


def build():
    tree = os.environ.get('TOS_TREE') or ROOT / 'extracted/TempleOS'
    image = OUT / 'TempleOS.IMG'
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        over = dist.overlay(kit, dist.DESKTOP, stage)
        assert (over / 'Modern/Settings.ELF').is_file()
        image.write_bytes(mkimage.build_image([str(tree), str(ROOT / 'patches'), str(over)]))
        probe = stage / 'probe/Modern'
        probe.mkdir(parents=True)
        source = stage / 'writer.rs'
        source.write_text(PROBE, newline='\n')
        dist.guest_sdk.build(kit, source, probe / 'Writer.ELF')
        dist.guest_sdk.build(kit, kit / 'apps/settings.rs', probe / 'Settings.ELF', cfg='gui29_probe')
        (probe / 'Run.TXT').write_text('/Modern/Writer.ELF\n/Modern/Writer.ELF writer\n'
                                       '/Modern/Settings.ELF\n', newline='\n')
        (OUT / 'probe.img').write_bytes(mkimage.build_image([str(tree), str(ROOT / 'patches'),
                                                            str(probe.parent)]))
    return str(image)


def key(name):
    return '\x02sendkey ' + name + '\n'


def launch(name):
    # The AD12 launcher lists installed names in byte order. Provisioning
    # finishes before the session reports ready.
    apps = sorted(app for names in dist.DESKTOP.values() for app in names.split())
    return ('\x05proc 1: ready session\n\x01' + key('meta_l-spc') + '\x01'
            + key('down') * apps.index(name) + key('ret'))


def capture(shot):
    return f'\x02stop\n\x02screendump {shot.as_posix()}\n\x02cont\n'


def offset(text):
    # Tab from the page list selects the whole field, so typing replaces it.
    return key('tab') + '\x01' + text + '\n'


def wait(pid, text):
    # Session 1, Term 2 and its shell 3 start first; Settings is 4, a later copy 5.
    return f'\x05proc {pid}: settings {text}\n'


# SHA-256 prefixes of the title glyphs in the reviewed light GUI29 captures
# (b346d8b8). Compare logical client pixels, excluding the pointer and clock.
TITLES = {'date': '113044698ab3d8c3', 'network': '55d45e7080b66c0e', 'about': '916bb273f953bbe7'}


def check_client(log, win, page, w, h, px, *, apply=False):
    scale = {(1280, 800): 1, (1920, 1080): 2}[w, h]
    assert f'win {win} title Settings' in log
    [(x, y)] = re.findall(rf'^win {win} at (\d+),(\d+) size 600x300', log, re.M)
    left, top = int(x) + 3, int(y) + 24  # win::BORDER and TITLE
    assert (left + 600) * scale <= w and (top + 300) * scale <= h

    def pixel(i, j):
        at = 3 * scale * ((top + j) * w + left + i)
        return px[at:at + 3]

    title = b''.join(pixel(i, j) for j in range(12, 36) for i in range(212, 359))
    assert hashlib.sha256(title).hexdigest()[:16] == TITLES[page], (page, 'wrong title')
    assert pixel(570, 260) == b'\xf2\xf3\xf5', (page, 'light canvas')
    # Apply, the offset field, or the page list owns the green focus outline.
    fx, fy = (484, 140) if apply else (350, 140) if page == 'date' else (40, 12)
    assert pixel(fx, fy) == b'\x17\x80\x3f', (page, 'green focus')


def live_change():
    shots = {page: OUT / f'live-{page}.ppm' for page in TITLES}
    for shot in shots.values():
        shot.unlink(missing_ok=True)
    keys = ('\x05proc 1: 0 0 dark blue UTC+00:00\n' + key('tab') + '+5:30' + key('tab')
            + '\x05proc 1: live frame\n' + capture(shots['date']) + key('ret')
            + wait(2, 'write 0 stored Some(330)') + key('tab') + key('tab')
            + '\x05proc 1: clean refreshed\n' + key('shift-tab') + key('down')
            + '\x05proc 1: network frame\n' + capture(shots['network']) + key('down')
            + '\x05proc 1: about frame\n' + capture(shots['about']) + '\x02quit\n')
    log = run_kernel.run(timeout=120, keys=keys, ready=('modern', 1),
                         image=str(OUT / 'probe.img'), boot_profile=b'modern\n')
    (OUT / 'live.log').write_text(log, encoding='utf-8', newline='\n')
    hashes = re.findall(r'^win screen hash ([0-9a-f]{16})', log, re.M)
    for (page, shot), expected in zip(shots.items(), hashes, strict=True):
        w, h, px = ppm(shot)
        assert expected == f'{fnv(px):016x}', (page, 'not the composed frame')
        check_client(log, 1, page, w, h, px, apply=page == 'date')
    assert 'proc 1: clean refreshed' in log
    print('ok live palette, pending Apply and focused clean refresh')


def scenario(boot, shots):
    # -8 for +15:00 is the application's own refusal before any call;
    # test_gui28_settings.py covers the kernel's validation of call 57.
    if boot == 1:
        return (launch('Settings') + wait(4, 'stored Some(0)') + offset('+15:00')
                + wait(4, 'write -8 stored Some(0)')
                + key('ctrl-a') + '+5:30\n' + wait(4, 'write 0 stored Some(330)')
                + wait(4, 'page 0 focus 1') + capture(shots['date']) + key('esc') + '\x01'
                + 'Settings\n' + wait(5, 'stored Some(330)') + offset('-3')
                + wait(5, 'write -4 stored Some(330)') + wait(5, 'page 0 focus 1') + capture(shots['denied'])
                + key('esc') + '\x01\x02quit\n')
    if boot == 2:
        return (launch('Settings') + wait(4, 'stored Some(330)') + offset('-3:30')
                + wait(4, 'write 0 stored Some(-210)') + wait(4, 'page 0 focus 1') + capture(shots['date'])
                + key('shift-tab') + '\x01' + key('down') + wait(4, 'page 1 focus 0')
                + capture(shots['network']) + key('down') + wait(4, 'page 2 focus 0')
                + capture(shots['about']) + key('esc') + '\x01\x02quit\n')
    return launch('Settings') + wait(4, 'stored Some(-210)') + key('esc') + '\x01\x02quit\n'


def check(log, boot, shots, size):
    assert not any(s in log for s in ('panic', 'halted', 'proc.deadlock')), log[-3000:]
    assert log.count('app install: Settings version 1') == int(boot == 1)
    grants = re.findall(r'^proc 1: launch Settings grant (-?\d+)\r?$', log, re.M)
    assert grants == ['0'], grants
    writes = re.findall(r'^proc \d+: settings write (-?\d+) stored (Some\(-?\d+\)|None)\r?$', log, re.M)
    expected = {1: [('-8', 'Some(0)'), ('0', 'Some(330)'), ('-4', 'Some(330)')],
                2: [('0', 'Some(-210)')], 3: []}[boot]
    assert writes == expected, writes
    themes = re.findall(r'^desk theme=(\S+) accent=(\S+)', log, re.M)
    assert themes and set(themes) == {('light', 'green')}, themes
    if boot == 2:
        assert 'settings page 2 focus 0' in log
    for name, path in shots.items():
        w, h, pixels = ppm(path)
        assert (w, h) == size, path
        if name == 'denied':
            check_client(log, 3, 'date', w, h, pixels)
        else:
            check_client(log, 2, name, w, h, pixels)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    image = build()
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none'
    install.env()
    install.DIR = str(OUT)
    os.environ['TOS_RELEASE'] = '1'
    os.environ['TOS_QEMU_ARGS_BASE'] = base
    install.blank(DISK, '512M')
    install.need(install.source_boot(DISK, image=image, install_profile=b'modern\n'),
                 'install: done', 'r=1')
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=gui29,drive=nv0')
    os.environ.pop('TOS_RELEASE')
    live_change()
    os.environ['TOS_RELEASE'] = '1'
    names = {1: ('date', 'denied'), 2: ('date', 'network', 'about'), 3: ()}
    for boot, scale, display, size in [(1, 1, None, (1280, 800)), (2, 2, b'1920x1080\n', (1920, 1080)),
                                       (3, 1, None, (1280, 800))]:
        shots = {n: OUT / f'{n}{scale}.ppm' for n in names[boot]}
        for path in shots.values():
            path.unlink(missing_ok=True)
        log = run_kernel.run(timeout=120, keys=scenario(boot, shots), ready=('session', 1),
                             image=image, boot_profile=b'modern\n', boot_display=display)
        (OUT / f'boot{boot}.log').write_text(log, encoding='utf-8', newline='\n')
        if 'refused: CPU lacks' in log:
            raise SystemExit(2)
        check(log, boot, shots, size)
        print(f'ok boot {boot} scale {scale}')


if __name__ == '__main__':
    main()
