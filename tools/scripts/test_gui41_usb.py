"""GUI41 USB keyboard and mouse in the modern profile, issue #392 (docs/AD11-Windows.md, "USB input"):
the AD11 windows scenario of test_ad11_windows.py on a machine without an i8042, so every key and mouse
event reaches the desk from QEMU's usb-kbd and usb-mouse on qemu-xhci, in a KERNEL_USB=qemu debug build
(I45, D16).

Usage: py -I tools/scripts/test_gui41_usb.py

Boots the modern profile twice, at 1280x800 (scale 1) and 1920x1080 (scale 2, font fallback), with
`-machine q35,usb=off,i8042=off`, TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host". The runner types
and moves the mouse through the QEMU monitor as test_ad11_windows.py does; with no PS/2 device QEMU
routes `sendkey` and `mouse_move` to the USB devices. The oracle is test_ad11_windows.py's, except its
two PS/2 checks: the kernel collects USB reports between slices, not during a call, so c's keys are
typed after the supervisor's six-second `busy` call ends instead of during it, and first the keyboard is
removed while shift is held and replaced on the same port, so c's report also shows that no shift stayed
held. Then the mouse is removed (#506): c's keys are typed and reported without one, and a new mouse on the
same port is added before c ends, so GUI8's resizes and pointer shapes (W5), which run as in
test_ad11_windows.py, show that pointer input resumed. Instead it requires that the
PS/2 input is absent, both HID pipes, and no `usb: offline` or `usb: hid failed` line. The screen is
saved as target/gui41usb/<size>.ppm.
Exit 2 when the CPU check refuses, 1 on failure.
"""
import os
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
USB = ['modern input: PS/2 keyboard and mouse absent', 'usb: admitted qemu-xhci', 'usb: hid Keyboard port=',
       'usb: hid Mouse port=']


# After the busy call: shift held for five seconds while the keyboard is removed, then a new keyboard on the
# same port. A shift left held would make c's keys upper case, and c's report would fail.
REPLUG = ''.join([
    '\x05busy: \n', ad11.mon('sendkey shift 5000'), '\x01', ad11.mon('device_del usbkbd'),
    '\x05usb: removed port=5\n', '\x01\x01',
    ad11.mon('device_add usb-kbd,id=usbkbd2,bus=xhci.0,port=1,usb_version=2,msos-desc=off'),
    '\x05usb: hid Keyboard port=5\n',
    # #506: the mouse is removed before c's keys, so the desk runs and takes keys without one.
    ad11.mon('device_del usbmouse'), '\x05usb: removed port=6\n',
])
# After c's keys, before c ends: a new mouse on the same port, which GUI8's moves and resizes then use.
MOUSE = ''.join([
    ad11.mon('device_add usb-mouse,id=usbmouse2,bus=xhci.0,port=2,usb_version=2,msos-desc=off'),
    '\x05usb: hid Mouse port=6\n',
])


def inputs(size, scale):
    """AD11's input, with the keyboard replaced, the mouse removed while c's keys are typed after the busy
    call, and replaced before c ends."""
    keys = ad11.inputs(size, scale)
    c = 'abcdefghijklq'
    assert keys.count('\x05proc 1: busy\n') == 1 and keys.count(c) == 1
    return keys.replace('\x05proc 1: busy\n', REPLUG).replace(c, c[:-1] + MOUSE + c[-1])


def judge(log, shot, size, scale, fonts):
    fails, not_run = ad11.judge(log, shot, size, scale, fonts)
    fails = [f for f in fails if not f.startswith(PS2_ONLY)]
    fails += [f'missing {line!r}' for line in USB if line not in log]
    if 'usb: removed port=6' not in log or log.count('usb: hid Mouse port=6') < 2:
        fails.append('the mouse was not removed and replaced')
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
        for path in [shot] + [ad11.shot_path(size, what) for what in ('corner', 'text')]:
            if os.path.exists(path):
                os.remove(path)
        log = run_kernel.run(timeout=140, shot=shot, keys=inputs(size, scale),
                             ready=('windows', 1), image=img, boot_profile=b'modern\n', boot_display=display,
                             boot_fonts=fonts)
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
