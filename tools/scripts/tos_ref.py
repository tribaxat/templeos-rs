"""Reference machine: the original TempleOS 5.03 in QEMU, BIOS mode.

Usage:
  py -I tools/scripts/tos_ref.py make-base        once: install TempleOS into vm/ref-base.img (about 4 minutes)
  py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds, default 120] [shots dir]
                                                  run a HolyC file there and print what it printed

A run copies the base disk, puts the program on a RedSea ISO (drive T), boots drive C,
whose Home/Once.HC executes T:/Harness.HC. The harness saves the terminal document to
D:/Out.TXT (drive D is RedSea, so the host can read it) and stops QEMU through the
isa-debug-exit device. The output is DolDoc text: it can contain $...$ markup.
With a shots directory, each line "shot <name>" the program writes to port 0xE9 (QEMU's debugcon)
saves the screen there as <seq>-<name>.ppm.
"""
import contextlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_extract   # noqa: E402
import redsea_mkiso     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
VM = os.path.join(ROOT, 'vm')
BASE = os.path.join(VM, 'ref-base.img')
ORIGINAL = os.path.join(ROOT, 'TempleOS_v5-03.ISO')
QEMU_DIR = os.path.dirname(shutil.which('qemu-system-x86_64') or 'C:/Program Files/qemu/qemu-system-x86_64.exe')

ONCE = b'ExeFile("T:/Harness.HC");\n'
HARNESS = rb'''U0 HarnessRun()
{
  U8 *buf;
  I64 size;
  while (!Bt(&sys_run_level,RLf_ADAM_SERVER))
    Sleep(10); //a compile error before this bit is set enters the debugger (Compiler/CExcept.HC:83)
  DocClear;
  try
    ExeFile("T:/Prog.HC");
  catch
    PutExcept;
  buf=DocSave(DocPut,&size);
  FileWrite("D:/Out.TXT",buf,size);
  OutU8(0xF4,0); //isa-debug-exit: QEMU quits
}
HarnessRun;
'''
KEYS = {' ': 'spc', '\n': 'ret', ';': 'semicolon', '"': 'shift-apostrophe', "'": 'apostrophe', '/': 'slash',
        '.': 'dot', ',': 'comma', ':': 'shift-semicolon', '(': 'shift-9', ')': 'shift-0', '_': 'shift-minus'}


class Vm:
    def __init__(self, disk, cdrom, boot, extra=()):
        args = [os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', *os.environ.get('TOS_QEMU_ARGS', '').split(),
                '-display', 'none', '-monitor', 'stdio',
                '-drive', f'file={disk},format=raw,if=ide', '-cdrom', cdrom, '-boot', boot,
                '-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04', *extra]
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)

    def cmd(self, line):
        self.p.stdin.write(line + '\n')
        self.p.stdin.flush()

    def type(self, text):
        for c in text:
            self.cmd('sendkey ' + (KEYS.get(c) or ('shift-' + c.lower() if c.isupper() else c)))
            time.sleep(0.12)

    def quit(self):
        if self.p.poll() is None:
            self.cmd('quit')
        self.p.wait(30)


def screendumps(cmd, text, shots, seen):
    """Saves the screen for each whole "shot <name>" line of text after the first `seen`; returns the count."""
    names = re.findall(r'^shot (\S+)\r?\n', text, re.M)
    for i in range(seen, len(names)):
        cmd(f'screendump {os.path.abspath(shots).replace(os.sep, "/")}/{i:03d}-{names[i]}.ppm')
    return len(names)


def make_iso(path, files):
    with tempfile.TemporaryDirectory() as tmp:
        for name, data in files.items():
            with open(os.path.join(tmp, name), 'wb') as f:
                f.write(data)
        with open(path, 'wb') as f:
            f.write(redsea_mkiso.build_iso(tmp))


def make_base():
    # shortcut: fixed sleeps instead of reading the screen; lengthen them if a slower host fails here.
    os.makedirs(VM, exist_ok=True)
    subprocess.run([os.path.join(QEMU_DIR, 'qemu-img'), 'create', '-f', 'raw', BASE, '512M'], check=True,
                   stdout=subprocess.DEVNULL)
    vm = Vm(BASE, ORIGINAL, 'd')
    time.sleep(25)
    vm.type('yy ')       # install onto hard drive; in a virtual machine; press a key (Misc/OSInstall.HC)
    time.sleep(150)      # partitions the disk as C and D (FAT32) and copies the tree to both
    vm.quit()
    setup_iso = os.path.join(VM, 'setup.iso')
    make_iso(setup_iso, {'RefOnce.HC': ONCE})
    vm = Vm(BASE, setup_iso, 'c')
    time.sleep(6)
    vm.type('1')         # boot loader menu: drive C
    time.sleep(28)
    vm.type('n')         # no tour
    time.sleep(2)
    vm.type("Fmt('D',,FALSE,FSt_REDSEA);\n")
    time.sleep(6)
    vm.type('Copy("T:/RefOnce.HC","C:/Home/Once.HC");\n')
    time.sleep(6)
    vm.quit()
    os.remove(setup_iso)


def run(prog, timeout=120, shots=None):
    if not os.path.exists(BASE):
        raise SystemExit('vm/ref-base.img is missing; run: py -I tools/scripts/tos_ref.py make-base')
    # One pair of files per process, so several reference runs can go at the same time.
    disk, iso, con = (os.path.join(VM, f'run-{os.getpid()}.{ext}') for ext in ('img', 'iso', 'con'))
    try:
        shutil.copyfile(BASE, disk)
        with open(prog, 'rb') as f:
            make_iso(iso, {'Prog.HC': f.read(), 'Harness.HC': HARNESS})
        vm = Vm(disk, iso, 'c', ['-debugcon', 'file:' + con] if shots else [])
        time.sleep(6)
        vm.type('1')         # boot loader menu: drive C
        end, seen = time.monotonic() + timeout, 0
        while vm.p.poll() is None and time.monotonic() < end:
            time.sleep(0.2)
            if shots and os.path.exists(con):
                with open(con, 'rb') as f:
                    seen = screendumps(vm.cmd, f.read().decode('latin-1'), shots, seen)
        if vm.p.poll() is None:
            shot = os.path.join(VM, 'timeout.ppm').replace(os.sep, '/')
            vm.cmd('screendump ' + shot)
            time.sleep(2)
            vm.quit()
            raise SystemExit(f'no result after {timeout} s; screen saved to {shot}')
        with tempfile.TemporaryDirectory() as out:
            with contextlib.redirect_stdout(io.StringIO()):
                redsea_extract.main(disk, out, 1)   # MBR slot 1 is drive D
            with open(os.path.join(out, 'Out.TXT'), 'rb') as f:
                # DocSave adds a cursor character (5) and a terminating NUL
                text = f.read().replace(b'\x05', b'').rstrip(b'\0').decode('latin-1')
    finally:   # also after a timeout or a failed extract, or the copies pile up in vm/
        for path in (disk, iso, con):
            if os.path.exists(path):
                os.remove(path)
    return text.removeprefix('$WW+H,1$')   # the terminal's word-wrap setting survives DocClear


if __name__ == '__main__':
    if sys.argv[1:] == ['make-base']:
        make_base()
    elif len(sys.argv) in (3, 4, 5) and sys.argv[1] == 'run':
        # The text is bytes of the TempleOS font; write them unchanged, with LF line ends.
        text = run(sys.argv[2], *map(int, sys.argv[3:4]), *sys.argv[4:5])
        sys.stdout.buffer.write(text.encode('latin-1'))
    else:
        raise SystemExit(__doc__)
