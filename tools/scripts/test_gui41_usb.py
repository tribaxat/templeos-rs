"""GUI41 USB keyboard and mouse in the modern profile, issue #392 (docs/AD11-Windows.md, "USB input"):
the AD11 windows scenario of test_ad11_windows.py on a machine without an i8042, so every key and mouse
event reaches the desk from QEMU's usb-kbd and usb-mouse on qemu-xhci, in a KERNEL_USB=qemu debug build
(I45, D16).

Usage: py -I tools/scripts/test_gui41_usb.py

Boots the modern profile twice, at 1280x800 (scale 1) and 1920x1080 (scale 2, font fallback), with
`-machine q35,usb=off,i8042=off`, TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host". The runner types
and moves the mouse through the QEMU monitor as test_ad11_windows.py does; with no PS/2 device QEMU
routes `sendkey` and `mouse_move` to the USB devices. Remove the keyboard with the minimised spinner
highlighted, then restore it with the replacement. The oracle is test_ad11_windows.py's, except its
two PS/2 checks: the kernel collects USB reports between slices, not during a call, so c's keys are
typed after the supervisor's six-second `busy` call ends instead of during it, and first the keyboard is
removed while Alt+Shift+Tab previews the spinner. The preview must disappear with c still focused,
and c's report must show no stuck Shift after replacement. The mouse is then removed while holding c's title bar after it dragged c
8 right and back, which shows the press registered (#527): c's keys are typed
after the removal, and a new mouse on the same port is added before c ends and moved; c's window must not
follow it, which shows that the removal released the button. GUI8's resizes and pointer shapes (W5), which
run as in test_ad11_windows.py, show that pointer input resumed. Instead it requires that the
PS/2 input is absent, both HID pipes, and no `usb: offline` or `usb: hid failed` line. The screen is
saved as target/gui41usb/<size>.ppm.
Exit 2 when the CPU check refuses, 1 on failure.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402
import test_ad11_windows as ad11  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui41usb')
DEVICES = ('-device qemu-xhci,id=xhci,p2=4,p3=4,msi=off,msix=off,streams=off '
           '-device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off '
           '-device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off')
# test_ad11_windows.py's PS/2 checks, which this machine cannot meet.
PS2_ONLY = ('no PS/2 input with the wheel', 'the busy call took')
USB = ['modern input: PS/2 keyboard and mouse absent', 'usb: admitted 1b36:000d:01 ', 'usb: hid Keyboard port=',
       'usb: hid Mouse port=']


# c's window: 160x100, its frame's top left where a's was (test_display.placed).
C_WIN = 9


def unplug(size, key, shot, old, new):
    """Remove the keyboard with Spinner highlighted, before releasing Alt."""
    return ''.join([
        ad11.mon(f'sendkey {key} 2000'), '\x05win preview 8\n',
        ad11.dump(ad11.shot_path(size, shot)), ad11.mon(f'device_del {old}'),
        '\x05usb: removed port=5\n', '\x05win preview 0\n', '\x01\x01',
        ad11.mon(f'device_add usb-kbd,id={new},bus=xhci.0,port=1,usb_version=2,msos-desc=off'),
        '\x05usb: hid Keyboard port=5\n',
    ])


def replug(size, scale):
    """The keyboard replaced, then the mouse removed while its left button holds c's title bar (#506,
    #517), so the desk runs and c's keys are typed without a mouse. c has the focus, so the press keeps
    it. QEMU's monitor (11.1) keeps one button state for whichever mouse is attached, and a new usb-mouse
    starts with none held: `mouse_button 0` with no mouse reaches no device and only clears that state, so the
    desk sees no release but the one `Pipe::detach` gives, and GUI8's later presses are not ignored. While
    held, the pointer moves 8 right and back, so c's window logs two geometries before the removal: the
    press registered (#527)."""
    cx, cy = ad11.placed(size, scale, 160, 100, C_WIN)
    return ''.join([
        '\x05busy: \n', unplug(size, 'alt-shift-tab', 'detach', 'usbkbd2', 'usbkbd3'),
        ad11.move(-4000, -4000), ad11.move(cx + 40, cy + 12), ad11.mon('mouse_button 1'), '\x01',
        ad11.move(8, 0), '\x01', ad11.move(-8, 0), '\x01',
        ad11.move(-cx - 40, 0), f'\x05win {C_WIN} at -40,{cy} size 160x100\n',
        '\x01', ad11.dump(ad11.shot_path(size, 'usb-held')),
        ad11.mon('device_del usbmouse'), '\x05usb: removed port=6\n', ad11.mon('mouse_button 0'),
        '\x01', ad11.dump(ad11.shot_path(size, 'usb-cancelled')),
    ])


# After c's keys, before c ends: a new mouse on the same port, which GUI8's moves and resizes then use. Its
# first report moves the pointer with no button held. Had the desk kept the removed mouse's press, c's window
# would follow it and log a second geometry.
MOUSE = ''.join([
    ad11.mon('device_add usb-mouse,id=usbmouse2,bus=xhci.0,port=2,usb_version=2,msos-desc=off'),
    '\x05usb: hid Mouse port=6\n', ad11.move(30, 20), '\x01',
])


def inputs(size, scale):
    """AD11's input, with the keyboard replaced, the mouse removed with a button held while c's keys are
    typed after the busy call, and replaced before c ends."""
    keys = ad11.inputs(size, scale, usb=True)
    # Unplug during the spinner switch only. The modal also gets Alt+Tab later.
    switch = ad11.mon('sendkey alt-tab') + '\x05win focus 8\n'
    assert keys.count(switch) == 1
    keys = keys.replace(switch, unplug(size, 'alt-tab', 'hidden', 'usbkbd', 'usbkbd2') + switch)
    c = 'abcdefghijklq'
    assert keys.count('\x05proc 1: busy\n') == 1 and keys.count(c) == 1
    return keys.replace('\x05proc 1: busy\n', replug(size, scale)).replace(c, c[:-1] + MOUSE + c[-1])


def judge(log, shot, size, scale, fonts):
    fails, not_run = ad11.judge(log, shot, size, scale, fonts, usb=True)
    fails = [f for f in fails if not f.startswith(PS2_ONLY)]
    fails += [f'missing {line!r}' for line in USB if line not in log]
    for start in ('win minimised 8', 'busy: '):
        detach = log.partition(start)[2].partition('usb: hid Keyboard port=5')[0]
        before, removed, after = detach.partition('usb: removed port=5')
        preview = detach.partition('win preview 8')[2]
        if (not removed or re.findall(r'win preview (\d+)', before)[-1:] != ['8']
                or 'win preview 0' not in after or 'win focus ' in preview or 'win minimised' in preview):
            fails.append(f'keyboard removal after {start} did not cancel without focus or restore')
    if 'usb: removed port=6' not in log or log.count('usb: hid Mouse port=6') < 2:
        fails.append('the mouse was not removed and replaced')
    # The drag before the removal, after the new keyboard: c moved and came back (#527). Without it the
    # check below would pass if the press never reached the desk.
    start, end = log.rfind('usb: hid Keyboard port=5'), log.find('usb: removed port=6')
    moves = re.findall(rf'^win {C_WIN} at [^\r\n]*', log[start:end], re.M) if 0 <= start < end else []
    home = 'win {} at {},{} size 160x100'.format(C_WIN, *ad11.placed(size, scale, 160, 100, C_WIN))
    if home not in moves[1:] or not moves[-1].startswith(f'win {C_WIN} at -40,'):
        fails.append(f'the press did not register: window {C_WIN} logged {moves} before the removal, '
                     f'not a move and {home!r}')
    for name, held in [('usb-held', True), ('usb-cancelled', False)]:
        fails += ad11.check_outline(size, scale, name, held)
    if f'win {C_WIN} at ' in log[end:]:
        fails.append(f"window {C_WIN} moved: the removed mouse's held button was not released")
    fails += [f'the log has {bad!r}' for bad in ('usb: offline', 'usb: hid failed') if bad in log]
    return fails, not_run


def main():
    ad11.build()
    img = ad11.image()
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    for k in ('KERNEL_NVME', 'KERNEL_AHCI', 'KERNEL_USB_FAULT', 'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_USB'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'-machine q35,usb=off,i8042=off {base} -smp 1 -nic none {DEVICES}'
    failed = False
    for name, display, size, scale, fonts in ad11.CASES:
        shot = os.path.join(OUT, f'{size[0]}x{size[1]}.ppm')
        # The GUI8 dumps the AD11 oracle reads; a stale one must not pass.
        for path in [shot] + [ad11.shot_path(size, what) for what in (
                'corner', 'text', 'detach', 'hidden', 'modal', 'menu', 'usb-held', 'usb-cancelled')]:
            if os.path.exists(path):
                os.remove(path)
        log = run_kernel.run(timeout=140, shot=shot, keys=inputs(size, scale),
                             ready=('windows', 1), image=img, boot_profile=b'modern\n', boot_display=display,
                             boot_fonts=fonts, finish_after=f'proc 1: test {ad11.TESTS[-1]} pass')
        fails, not_run = judge(log, shot, size, scale, fonts)
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        if fails:
            failed = True
            sys.stdout.write(log[-4000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
