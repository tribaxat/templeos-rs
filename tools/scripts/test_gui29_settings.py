"""GUI29 (#380). Exercise installed Settings on disposable QEMU NVMe disks.

--display runs only the installed-selector boots, refusal cases and journal replay, --updates only
the boots of the Updates page: a fresh installation, an update on trial, its rollback and the refusals.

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
import shutil
import struct
import subprocess
import sys
import tempfile
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distribution as dist
import check_install
import mkimage
import run_kernel
import test_ad6_memory as mem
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

/// The keys of the Updates page on a system started from a slot, here B on trial.
fn check_slots() {
    let mut buf = [0; 96];
    for (key, start) in [(&b"slot.a"[..], &b"slot.a=confirmed installed\n"[..]),
                         (&b"slot.b"[..], &b"slot.b=trial host\n"[..])] {
        let n = settings_get(key, &mut buf);
        assert_eq!(n, start.len() as i64);
        assert_eq!(&buf[..n as usize], start);
        assert_eq!(settings_get(key, &mut buf[..n as usize - 1]), E_LIMIT);
        assert_eq!(settings_get(key, &mut []), E_LIMIT);
        assert_eq!(sc(56, u64::MAX, 96, key.as_ptr() as u64, 6), E_FAULT);
        assert_eq!(sc(56, check_slots as usize as u64, 96, key.as_ptr() as u64, 6), E_FAULT);
    }
    assert_eq!(sc(56, buf.as_mut_ptr() as u64, 96, u64::MAX, 6), E_FAULT);
    for bad in [&b"slot"[..], b"slot.", b"slot.c", b"slot.A", b"slot.ab", b"slot.a\n"] {
        assert_eq!(settings_get(bad, &mut buf), E_INVAL);
    }
    assert_eq!(settings_get(&[b's'; SETTINGS_MAX + 1], &mut buf), E_LIMIT);
    // Reading is all the right gives: no slot line can be written, and AD19's calls stay refused.
    assert_eq!(settings_write(b"slot.b=running"), E_INVAL);
    assert_eq!(boot_slot(SLOT_STATUS, 0, &mut [0; STATUS_LEN]), E_RIGHTS);
    assert_eq!(boot_slot(SLOT_CONFIRM, 1, &mut buf), E_RIGHTS);
}

fn slots() -> u32 {
    // Process 1 is the supervisor. A copy without the right is refused, a granted one is not.
    let mut h = [0; 4];
    assert_eq!(spawn(1, 0, &mut h), 0);
    assert_eq!(send(h[1], b"plain"), 0);
    assert_eq!(wait(h[0]), 0);
    let h = granted(1);
    assert_eq!(send(h[1], b"granted"), 0);
    assert_eq!(wait(h[0]), 0);
    debug(b"slot reads checked");
    0
}

fn slot_reader() -> u32 {
    let mut buf = [0; CHUNK];
    let n = stdin(&mut buf);
    if n > 0 && &buf[..n as usize] == b"granted" {
        check_slots();
    } else {
        for key in [&b"slot.a"[..], b"slot.b"] {
            assert_eq!(settings_get(key, &mut buf), E_RIGHTS);
        }
    }
    0
}

fn check_appearance() {
    for (key, expected) in [(&b"theme"[..], &b"theme=light\n"[..]),
                            (&b"accent"[..], &b"accent=green\n"[..])] {
        let mut buf = [0; SETTINGS_MAX];
        assert_eq!(settings_get(key, &mut buf), expected.len() as i64);
        assert_eq!(&buf[..expected.len()], expected);
    }
}

fn main() -> u32 {
    match args().next() {
        Some(b"slots") => return slots(),
        Some(b"reader") => return slot_reader(),
        _ => {}
    }
    let mut buf = [0; CHUNK];
    if args().next() == Some(b"writer") {
        let n = stdin(&mut buf);
        // The supervisor grants right 4 before it sends the line. This boot has no selector
        // hand-over, so there are no slots to name.
        assert_eq!(settings_get(b"slot.a", &mut [0; 96]), E_NOENT);
        // The supervisor starts this writer after seeing the light green frame.
        if n > 0 && &buf[..n as usize] == b"utc_offset_minutes=330" {
            for bad in [&b"theme=sepia"[..], &b"accent=pink"[..]] {
                check_appearance();
                assert_eq!(settings_write(bad), E_INVAL);
                check_appearance();
            }
            debug(b"invalid appearance rejected");
        }
        assert_eq!(settings_write(b"display=bad"), E_INVAL);
        assert_eq!(settings_write(b"display=1280x800@1\n\r\n"), E_INVAL);
        assert_eq!(settings_write(b"display=1920x1080@3"), E_INVAL);
        assert_eq!(settings_write(b"display=4000x3000@1"), E_INVAL);
        assert_eq!(settings_write(b"display=1280x800@1"), E_IO); // no selector
        assert_eq!(settings_get(b"display_active", &mut [0; 1]), E_LIMIT);
        assert_eq!(settings_get(b"display", &mut [0; SETTINGS_MAX]), E_NOENT);
        assert_eq!(sc(57, u64::MAX, 12, 0, 0), E_FAULT);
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
            (0, b"0 2 dark blue UTC+05:30 Some(0)") => {
                write(b"theme=light");
                write(b"accent=green");
            }
            // Match the draft exactly, then move away. Wait for a redraw
            // between the writes so the two settings events cannot coalesce.
            (1, b"0 2 light green UTC+05:30 Some(0)") => write(b"utc_offset_minutes=330"),
            (2, b"0 2 light green UTC+05:30 Some(330)") => write(b"utc_offset_minutes=-180"),
            (3, b"0 2 light green UTC+05:30 Some(-180)") => {
                debug(b"screen");
                debug(b"live frame");
            }
            (4, b"0 1 light green UTC+05:30 Some(330)") => write(b"utc_offset_minutes=0"),
            (5, b"0 1 light green UTC+00:00 Some(0)") => { debug(b"clean refreshed"); }
            (6, b"1 0 light green UTC+00:00 Some(0)") => {
                debug(b"screen");
                debug(b"network frame");
            }
            (7, b"2 0 light green UTC+00:00 Some(0)") => {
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
        (probe / 'Run.TXT').write_text('/Modern/Writer.ELF slots\n/Modern/Writer.ELF reader\n', newline='\n')
        (OUT / 'slots.img').write_bytes(mkimage.build_image([str(probe.parent)]))
    return str(image)


def key(name):
    return '\x02sendkey ' + name + '\n'


def launch(name):
    # The drawer puts the whole name typed first (GUI19). Provisioning
    # finishes before the session reports ready.
    return '\x05proc 1: ready session\n\x01' + key('meta_l-spc') + '\x01' + name + key('ret')


def capture(shot):
    return f'\x02stop\n\x02screendump {shot.as_posix()}\n\x02cont\n'


def offset(text):
    # Tab from the page list selects the whole field, so typing replaces it.
    return key('tab') + '\x01' + text + '\n'


def wait(pid, text):
    # Session 1, Term 2 and its shell 3 start first; Settings is 4, a later copy 5.
    return f'\x05proc {pid}: settings {text}\n'


# SHA-256 prefixes of stable logical client rows from the light GUI29 captures
# (e245a621). Exclude the pointer, clock and changing system totals.
TITLES = {'date': '113044698ab3d8c3', 'network': '55d45e7080b66c0e', 'about': '916bb273f953bbe7'}
BODIES = {
    'date': 'd194edf3efa07ab9',     # Saved. It stays after a restart.
    'denied': '6447cb01c79fecdb',   # Not allowed. Open Settings from the launcher.
    'network': 'fd73a2ec961befc1',  # No network device is running.
    'about': 'fba13356573a3547',    # Eve, the modern profile ...
}
# (window, scale) -> saved label and complete input, including focus and caret.
# Hash every physical pixel in these rectangles from the b886a41a captures.
DATE_VALUES = {
    (1, 1): ('d1cf53088a3cb2e6', '92fef8c1edb3ac5e'),  # UTC-03:00, UTC+05:30 pending
    (2, 1): ('ba7343017b4bc4bf', '9fd86aa3400ed0e8'),  # UTC+05:30, UTC+05:30
    (3, 1): ('ba7343017b4bc4bf', 'ac2569e985e91255'),  # UTC+05:30, -3 denied
    (2, 2): ('374449db81b226d2', '66ee721078fe5b4d'),  # UTC-03:30, UTC-03:30
}


# Display heading plus active and saved rows, both inputs, then status.
# The same physical resolution can run at different logical scales.
DISPLAY_FRAMES = {
    'save': ('8a12982f607bd16d', '8a5b3f86e984989e', 'add5c832338e6f7d'),
    'reboot': ('60edb7a120288e3f', 'e26f7b772049aa06', 'e235cce184222135'),
    'scale': ('c8fe16eac0259cbe', '89c0ef808470de16', '1c60493ad5467486'),
    'direct': ('41846462c81a3613', '8a5b3f86e984989e', '6adb7217fffef147'),
}


# The Updates page: heading, both slots and the note. The fresh, trial, failed and refused views.
UPDATE_FRAMES = {
    'updates-fresh': ('efd1fbd85a75e102', '4a6049c8cd93fdce', 'c0026dae86076da5'),
    'updates-denied': ('efd1fbd85a75e102', 'c5ee25ac08f4d08b', 'c0026dae86076da5'),
    'updates-trial': ('a9073b961d948263', 'ac035ce61bd7951c', 'ea32539a4b59ea7a'),
    'updates-failed': ('a9073b961d948263', '3f27700d2c3bc9d3', 'ea32539a4b59ea7a'),
}


def check_client(log, win, page, w, h, px, *, apply=False, scale=None):
    assert len(px) == w * h * 3, (page, 'wrong RGB byte count', len(px), w * h * 3)
    if scale is None:
        scale = {(1280, 800): 1, (1920, 1080): 2}[w, h]
    assert f'win {win} title Settings' in log
    [(x, y)] = re.findall(rf'^win {win} at (\d+),(\d+) size 600x300', log, re.M)
    left, top = int(x) + 3, int(y) + 24  # win::BORDER and TITLE
    assert (left + 600) * scale <= w and (top + 300) * scale <= h

    def pixel(i, j):
        at = 3 * scale * ((top + j) * w + left + i)
        return px[at:at + 3]

    def digest(y, end, right, start=212):
        rows = b''.join(pixel(i, j) for j in range(y, end) for i in range(start, right))
        return hashlib.sha256(rows).hexdigest()[:16]

    def region(x, y, width, height):
        start = 3 * scale * ((top + y) * w + left + x)
        rows = (start + j * w * 3 for j in range(height * scale))
        data = b''.join(px[at:at + width * scale * 3] for at in rows)
        return hashlib.sha256(data).hexdigest()[:16]

    if page in DISPLAY_FRAMES:
        actual = region(212, 12, 360, 84), region(348, 110, 128, 64), region(212, 182, 330, 26)
        assert actual == DISPLAY_FRAMES[page], (page, actual)
        return
    if page.startswith('updates'):
        # The heading, the value column and the note, clear of the pointer.
        actual = region(212, 12, 130, 24), region(348, 50, 224, 104), region(212, 170, 360, 48)
        assert actual == UPDATE_FRAMES.get(page), (page, actual)
        return
    if page in ('appearance', 'refused'):
        denied = page == 'refused'
        assert pixel(570, 260) == (b'\xf2\xf3\xf5' if denied else b'\0\0\0'), page
        assert pixel(368, 90) == (b'\x17\x80\x3f' if denied else b'\xff\xb0\0'), page
        # Heading, both controls clear of the pointer, and status before the
        # notification area. The reboot has the saved rows and an empty status.
        actual = digest(12, 36, 359), digest(52, 118, 542, 350), digest(200, 224, 438)
        expected = (('d6d212d981c8973a', '52aa20b01f12b74b', '66f32bc58a7c0145') if denied else
                    ('2761efdac0078422', 'd0bfa7b729c078ff',
                     '219e6485a9dc6c15' if scale == 2 else '7996a87256099d65'))
        assert actual == expected, (page, actual)
        return
    if page == 'input':
        # These four value columns exclude focus, the pointer and status text.
        values = tuple(hashlib.sha256(b''.join(pixel(i, j) for j in range(y, y + 26)
                                              for i in range(400, 501))).digest()
                       for y in range(52, 204, 38))
        assert len(set(values)) == 4
        return values
    title = 'date' if page == 'denied' else page
    assert digest(12, 36, 359) == TITLES[title], (page, 'wrong title')
    if title == 'date':
        saved, field = DATE_VALUES[win, scale]
        assert region(348, 102, 112, 22) == saved, (page, 'wrong saved offset')
        assert region(324, 140, 128, 28) == field, (page, 'wrong offset input')
    if not apply:  # The live draft precedes the first status message.
        body = digest(182, 206, 590) if title == 'date' else digest(54, 76, 590)
        assert body == BODIES[page], (page, 'wrong body', body)
    assert pixel(570, 260) == b'\xf2\xf3\xf5', (page, 'light canvas')
    # Apply, the offset field, or the page list owns the green focus outline.
    fx, fy = (484, 140) if apply else (350, 140) if title == 'date' else (40, 12)
    assert pixel(fx, fy) == b'\x17\x80\x3f', (page, 'green focus')


def live_change():
    shots = {page: OUT / f'live-{page}.ppm' for page in TITLES}
    for shot in shots.values():
        shot.unlink(missing_ok=True)
    keys = ('\x05proc 1: 0 0 dark blue UTC+00:00 Some(0)\n' + key('tab') + 'UTC+05:30' + key('tab')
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
    assert 'proc 2: appearance recovery retained' in log
    assert 'invalid appearance rejected' in log
    print('ok live palette, pending Apply and focused clean refresh')


def scenario(boot):
    # Print Screen captures the composed surface. Wait for the guest to commit
    # the PPM before changing page or closing the window.
    shot = key('print') + '\x05screenshot saved Shot\n'
    # -8 for +15:00 is the application's own refusal before any call;
    # test_gui28_settings.py covers the kernel's validation of call 57.
    if boot == 1:
        return (launch('Settings') + wait(4, 'stored Some(0)') + offset('+15:00')
                + wait(4, 'write -8 stored Some(0)')
                + key('ctrl-a') + '+5:30\n' + wait(4, 'write 0 stored Some(330)')
                + wait(4, 'page 0 focus 1') + shot + key('esc') + '\x01'
                + 'Settings\n' + wait(5, 'stored Some(330)') + offset('-3')
                + wait(5, 'write -4 stored Some(330)') + wait(5, 'page 0 focus 1') + shot
                + key('shift-tab') + key('down') * 3 + wait(5, 'page 3 focus 0')
                + key('tab') + key('right') + wait(5, 'appearance theme=high-contrast result -4')
                + key('tab') + key('right') + wait(5, 'appearance accent=orange result -4')
                + wait(5, 'page 3 focus 2') + shot + key('tab') + key('down') + wait(5, 'page 4 focus 0')
                + key('tab') + key('right') + wait(5, 'input keyboard_layout=uk result -4')
                + key('esc') + '\x01\x02quit\n')
    if boot == 2:
        return (launch('Settings') + wait(4, 'stored Some(330)') + offset('-3:30')
                + wait(4, 'write 0 stored Some(-210)') + wait(4, 'page 0 focus 1') + shot
                + key('shift-tab') + '\x01' + key('down') + wait(4, 'page 1 focus 0')
                + shot + key('down') + wait(4, 'page 2 focus 0')
                + shot + key('down') * 2 + wait(4, 'page 4 focus 0')
                + key('tab') + key('right') + wait(4, 'input keyboard_layout=uk result 0')
                + key('tab') + key('right') + wait(4, 'input key_repeat_delay_ms=750 result 0')
                + key('tab') + key('right') + wait(4, 'input key_repeat_rate=12 result 0')
                + key('tab') + key('right') + wait(4, 'input pointer_speed_percent=105 result 0')
                + wait(4, 'page 4 focus 4') + shot + key('tab') + key('up') + wait(4, 'page 3 focus 0')
                + key('tab') + key('right') + wait(4, 'appearance theme=high-contrast result 0')
                + key('tab') + key('right') + wait(4, 'appearance accent=orange result 0')
                + wait(4, 'page 3 focus 2') + shot + key('esc') + '\x01\x02quit\n')
    return (launch('Settings') + wait(4, 'stored Some(-210)') + key('down') * 3
            + key('shift-tab') + wait(4, 'page 3 focus 2') + shot
            + key('left') + wait(4, 'appearance accent=green result 0')
            + key('shift-tab') + key('left') + wait(4, 'appearance theme=light result 0')
            + key('shift-tab') + key('down')
            + wait(4, 'page 4 focus 0') + shot + key('esc') + '\x01\x02quit\n')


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
    palettes = [('light', 'green'), ('high-contrast', 'green'), ('high-contrast', 'orange')]
    changes = [pair for i, pair in enumerate(themes) if not i or themes[i - 1] != pair]
    assert changes == {1: palettes[:1], 2: palettes, 3: palettes[::-1]}[boot], changes
    appearance = re.findall(r'^proc (\d+): settings appearance (\S+) result (-?\d+)', log, re.M)
    assert appearance == {
        1: [('5', 'theme=high-contrast', '-4'), ('5', 'accent=orange', '-4')],
        2: [('4', 'theme=high-contrast', '0'), ('4', 'accent=orange', '0')],
        3: [('4', 'accent=green', '0'), ('4', 'theme=light', '0')],
    }[boot], appearance
    if boot == 2:
        assert 'settings page 2 focus 0' in log
    results = re.findall(r'^proc \d+: settings input (\S+) result (-?\d+)', log, re.M)
    assert results == {1: [('keyboard_layout=uk', '-4')],
                       2: [(line, '0') for line in ('keyboard_layout=uk', 'key_repeat_delay_ms=750',
                                                    'key_repeat_rate=12', 'pointer_speed_percent=105')],
                       3: []}[boot], results
    if boot == 3:
        assert 'desk input keyboard_layout=uk ' in log and 'pointer_speed_percent=105' in log
    input_values = None
    for name, path in shots.items():
        w, h, pixels = ppm(path)
        assert (w, h) == size, path
        win = 3 if name in ('denied', 'refused') else 2
        values = check_client(log, win, name, w, h, pixels)
        if name == 'input':
            input_values = values
    return input_values


def display_scenario(base, esp, image):
    """Use the installed selector, slot and writable C on a disposable image."""
    disk = OUT / 'display.img'
    shutil.copyfile(ROOT / DISK, disk)
    args = (f'{base} -machine q35 -smp 1 -drive file=target/gui29/display.img,format=raw,if=none,id=nv0 '
            '-device nvme,serial=gui29disp,drive=nv0,bootindex=0')
    quit_vm = key('esc') + '\x01\x02quit\n'
    shot = key('print') + '\x05screenshot saved Shot\n'

    def boot(name, keys, active, override=None):
        # The debug selector can boot the installed slot with a temporary
        # runner ESP. No change to the installation or its own ESP.
        runner = override is not None
        log = run_kernel.run(timeout=120, esp=runner, selector=runner,
                             boot_display=override, boot_profile=b'modern\n' if runner else None,
                             qemu_args=args.replace(',bootindex=0', '') if runner else args,
                             keys=keys, ready=('proc 1: ready session', 1))
        (OUT / f'display-{name}.log').write_text(log, encoding='utf-8', newline='\n')
        mode, scale = active.split('@')
        assert 'select: starting slot A' in log and 'panic' not in log
        assert re.search(rf'^modern display: {mode} stride \d+ \w+ scale {scale},', log, re.M), log[:1800]
        print('display', name, active, 'ok')
        return log

    def page(pid):
        return key('down') * 5 + wait(pid, 'page 5 focus 0')

    def save(pid, value, result, active, saved):
        resolution, scale = value.split('@')
        return (key('tab') + resolution + key('tab') + scale + key('ret')
                + wait(pid, f'display {value} result {result} active {active} saved {saved}')
                + wait(pid, 'page 5 focus 2'))

    def storage(saved, file=None, name=None):
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            subprocess.run(install.CHECK + ['check', str(disk), str(esp / 'EFI/BOOT/BOOTX64.EFI'),
                                            image, tmp], check=True, stdout=subprocess.DEVNULL)
            modern = Path(tmp) / 'Modern'
            assert (modern / 'Display.TXT').read_bytes() == (saved + '\n').encode()
            if file is None:
                return
            path = OUT / f'display-{name}.ppm'
            shutil.copyfile(modern / 'Files' / file, path)
            return path

    def verify(log, name, active, saved):
        [file] = re.findall(r'^screenshot saved (Shot\d{4}\.PPM)', log, re.M)
        w, h, px = ppm(storage(saved, file, name))
        mode, scale = active.split('@')
        assert f'{w}x{h}' == mode
        check_client(log, 2, name, w, h, px, scale=int(scale))

    low, high, small = '1280x800@1', '1920x1080@2', '1920x1080@1'
    start = launch('Settings') + page(4)
    again = key('shift-tab') * 2
    log = boot('save', start + save(4, high, 0, low, high) + shot
               + again + save(4, '1920x1080@3', -8, low, high)
               + again + save(4, '4000x3000@1', -8, low, high)
               + key('esc') + '\x01Settings\n' + wait(5, 'stored Some(0)') + page(5)
               + save(5, low, -4, low, high) + quit_vm, low)
    verify(log, 'save', low, high)
    log = boot('reboot', start + save(4, small, 0, high, small) + shot + quit_vm, high)
    verify(log, 'reboot', high, small)
    log = boot('scale', start + shot + quit_vm, small)
    verify(log, 'scale', small, small)

    # A mounted, writable installation alone is insufficient. Boot its
    # desktop directly without the selector. Refuse both an unchanged
    # request and a change under the same lock, preserving the Saved row.
    direct = run_kernel.run(timeout=120, image=image, boot_profile=b'modern\n',
                            qemu_args=args.replace(',bootindex=0', '').replace('-machine q35 ', ''),
                            keys=start + save(4, small, -10, low, small)
                            + again + save(4, high, -10, low, small) + shot + quit_vm,
                            ready=('proc 1: ready session', 1))
    (OUT / 'display-direct.log').write_text(direct, encoding='utf-8', newline='\n')
    assert 'select: starting' not in direct and 'launch Settings grant 0' in direct
    assert 'settings set display=' not in direct
    verify(direct, 'direct', low, small)

    # Override the active mode without losing admission. The saved change
    # must take effect when the temporary ESP goes away.
    override = '1024x768@1'
    with patch.dict(os.environ, TOS_RELEASE='0'):
        boot('override', start + save(4, high, 0, override, high) + quit_vm,
             override, b'1024x768\n')
    storage(high)
    boot('restored', start + save(4, small, 0, high, small) + quit_vm, high)
    storage(small)

    # Use AD8's debug power cut on a normal guest FileWrite. The old home
    # value, new transaction and default are three distinct supported modes.
    test = ('U8 *mode="1920x1080@2\\n";\n'
            'FileWrite("C:/Modern/Display.TXT",mode,StrLen(mode));\n')
    with patch.dict(os.environ, TOS_RELEASE='0', KERNEL_JOURNAL_FAULT='commit'):
        cut = install.source_boot('target/gui29/display.img', test=test, image=image)
    (OUT / 'display-cut.log').write_text(cut, encoding='utf-8', newline='\n')
    assert 'journal: fault commit stops the machine' in cut
    with disk.open('rb') as f:
        journal = check_install.parts_ok(f, disk.stat().st_size // 512)[-1]
        assert check_install.journal_header(f, journal[1]).startswith(b'TOSJRNL1')
    # Replay defers the mode but an admitted disk still permits a checked
    # no-op save of the recovered preference after mount.
    log = boot('pending', start + save(4, high, 0, low, high) + quit_vm, low)
    assert 'needs replay' in log and re.search(r'journal: .*replayed [1-9]\d* blocks', log)
    storage(high)
    boot('recovered', '\x02quit\n', high)


def updates_scenario(base, image, kernel):
    """The Updates page on a disposable copy: installed, then an update on trial that nobody confirms, then
    its rollback. The host writes slot B and the record as calls 37 and 38 would (test_ad19_stage.py)."""
    name = 'target/gui29/updates.img'
    disk = ROOT / name
    shutil.copyfile(ROOT / DISK, disk)
    args = (f'{base} -machine q35 -smp 1 -drive file={name},format=raw,if=none,id=nv0 '
            '-device nvme,serial=gui29upd,drive=nv0,bootindex=0')
    shot = key('print') + '\x05screenshot saved Shot\n'
    page = key('down') * 7

    def host(*command):
        subprocess.run(install.CHECK + [command[0], name, *command[1:]], check=True)

    def candidate(copy, kernel, image):
        host('write-slot', 'b', str(kernel), str(image))
        host('write-record', str(copy), 'trial=1', 'tries=1', 'confirmed=1', 'stamp_b=slot')

    def boot(label, keys, slot, size, shots, ready='proc 1: ready session'):
        log = run_kernel.run(timeout=120, esp=False, qemu_args=args, keys=keys, ready=(ready, 1))
        (OUT / f'updates-{label}.log').write_text(log, encoding='utf-8', newline='\n')
        assert f'select: starting slot {slot}' in log and 'panic' not in log, log[-3000:]
        files = re.findall(r'^screenshot saved (Shot\d{4}\.PPM)', log, re.M)
        assert len(files) == len(shots), files
        with tempfile.TemporaryDirectory(dir=OUT) as tmp, disk.open('rb') as f:
            # check_install.py check wants an empty slot B, so read drive C's files here.
            f.seek(check_install.DATA_START * 512 + 24)
            root, = struct.unpack('<q', f.read(8))
            f.seek(root * 512 + 48)
            length, = struct.unpack('<q', f.read(8))
            check_install.redsea_extract.walk(f, root, length, tmp, {'files': 0, 'bytes': 0, 'failed': []})
            for file, (page, win) in zip(files, shots, strict=True):
                path = OUT / f'{page}.ppm'
                path.write_bytes((Path(tmp) / 'Modern/Files' / file).read_bytes())
                w, h, px = ppm(path)
                assert (w, h) == size, path
                check_client(log, win, page, w, h, px)
        print('updates', label, 'ok')

    def reads(pid, a, b):
        return wait(pid, f'slot.a {a}') + wait(pid, f'slot.b {b}') + wait(pid, 'page 7 focus 0')

    quit_vm = key('esc') + '\x01\x02quit\n'
    small, large = (1280, 800), (1920, 1080)
    boot('fresh', launch('Settings') + page + reads(4, 'Running now: installed', 'Empty: ') + shot
         + key('up') * 2 + wait(4, 'page 5 focus 0') + key('tab') + '1920x1080' + key('tab') + '2' + key('ret')
         + wait(4, 'display 1920x1080@2 result 0') + key('esc') + '\x01'
         # The copy started from Term has no right 4.
         + 'Settings\n' + wait(5, 'stored Some(0)') + page + wait(5, 'slot.a result -4')
         + wait(5, 'page 7 focus 0') + shot + quit_vm,
         'A', small, [('updates-fresh', 2), ('updates-denied', 3)])
    candidate(1, kernel, image)
    boot('trial', launch('Settings') + page
         + reads(4, 'Kept, worked before: installed', 'Running on trial: host') + shot + quit_vm,
         'B', large, [('updates-trial', 2)])
    boot('failed', launch('Settings') + page
         + reads(4, 'Running now: installed', 'Update failed, not used: host') + shot + quit_vm,
         'A', large, [('updates-failed', 2)])
    # A development kernel with the probe in slot B: bad arguments, no right, and right 4 on real slots.
    with patch.dict(os.environ, TOS_RELEASE='0'):
        mem.build_kernel()
    candidate(0, mem.KERNEL, OUT / 'slots.img')
    boot('refusals', '\x02quit\n', 'B', None, [], 'proc 1: slot reads checked')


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
    # Only this process's installation run can supply the reference EFI.
    esp = max((ROOT / run_kernel.RUNS).glob(f'*-{os.getpid()}-*')) / 'esp'
    if sys.argv[1:] != ['--updates']:
        display_scenario(base, esp, image)
    if sys.argv[1:] == ['--display']:
        return
    updates_scenario(base, image, esp / 'EFI/BOOT/BOOTX64.EFI')
    if sys.argv[1:] == ['--updates']:
        return
    os.environ['TOS_QEMU_ARGS'] = (f'{base} -drive file={DISK},format=raw,if=none,id=nv0 '
                                   '-device nvme,serial=gui29,drive=nv0')
    os.environ.pop('TOS_RELEASE')
    live_change()
    os.environ['TOS_RELEASE'] = '1'
    names = {1: ('date', 'denied', 'refused'), 2: ('date', 'network', 'about', 'input', 'appearance'),
             3: ('appearance', 'input')}
    for boot, scale, display, size in [(1, 1, None, (1280, 800)), (2, 2, b'1920x1080\n', (1920, 1080)),
                                       (3, 1, None, (1280, 800))]:
        shots = {n: OUT / f'{n}{scale}.ppm' for n in names[boot]}
        for path in shots.values():
            path.unlink(missing_ok=True)
        log = run_kernel.run(timeout=120, keys=scenario(boot), ready=('session', 1),
                             image=image, boot_profile=b'modern\n', boot_display=display)
        (OUT / f'boot{boot}.log').write_text(log, encoding='utf-8', newline='\n')
        if 'refused: CPU lacks' in log:
            raise SystemExit(2)
        saved = re.findall(r'^screenshot saved (\S+)', log, re.M)
        assert len(saved) == len(shots) and 'screenshot failed' not in log, saved
        if shots:
            with tempfile.TemporaryDirectory(dir=OUT) as tmp:
                subprocess.run(install.CHECK + ['check', DISK, str(esp / 'EFI/BOOT/BOOTX64.EFI'),
                                               image, tmp], check=True, stdout=subprocess.DEVNULL)
                for path, file in zip(shots.values(), saved, strict=True):
                    assert re.fullmatch(r'Shot\d{4}\.PPM', file), file
                    path.write_bytes((Path(tmp) / 'Modern/Files' / file).read_bytes())
        values = check(log, boot, shots, size)
        if boot == 2:
            saved_values = values
        if boot == 3:
            assert values == saved_values, 'input controls changed across reboot'
        print(f'ok boot {boot} scale {scale}')


if __name__ == '__main__':
    main()
