"""Exercise GUI26 through the real runner with a monitor and a changing framebuffer."""
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
import test_gui26_procs as gui26  # noqa: E402
import test_run_kernel  # noqa: E402

runner = gui26.run_kernel
HEADER = b'P6\n2 1\n255\n'


class Frame(test_run_kernel.Fixture):
    def test_redraw(self):
        root = Path(self.root)
        shots = [root / 'a.ppm', root / 'b.ppm']
        for shot in shots:
            shot.write_bytes(b'stale')
        firmware = root / 'fw'
        firmware.write_bytes(b'fixture')
        for name in ('Sans.TTF', 'Mono.TTF'):
            test_run_kernel.put(root / 'tools/fonts' / name)
        pixels, redraw = b'abcdef', b'abcdeg'
        self.paused = False
        self.frame = pixels
        self.dumps = 0

        def launch(args, cwd, **kwargs):
            log = Path(cwd, next(a[5:] for a in args if a.endswith('serial.log')))

            def emit(line):
                with log.open('ab') as f:
                    f.write((line + '\r\n').encode())

            def screen():
                emit(f'win screen hash {gui26.fnv(self.frame):016x}')

            emit('modern')
            emit('proc 1: force')
            emit('win not responding 1')
            screen()  # stale
            emit('proc 1: test gui26.view pass')
            screen()
            emit('proc 1: gui26 dump a')

            def command(raw):
                cmd = raw.rstrip()
                if cmd == 'stop':
                    if not self.dumps:
                        # The guest redraws after the complete hash, before QEMU stops.
                        self.frame = redraw
                    self.paused = True
                elif cmd.startswith('screendump '):
                    self.assertTrue(self.paused)
                    path = Path(cmd.removeprefix('screendump '))
                    self.assertFalse(path.exists())
                    path.write_bytes(HEADER + self.frame)
                    self.dumps += 1
                elif cmd == 'cont':
                    self.paused = False
                elif cmd in ('sendkey a', 'sendkey b'):
                    self.assertFalse(self.paused)
                    self.assertEqual(self.dumps, 1 if cmd.endswith('a') else 2)
                    emit('proc 1: gui26 ack ' + cmd[-1])
                    screen()
                    if cmd.endswith('a'):
                        emit('proc 1: gui26 dump b')

            process = Mock(returncode=0)
            process.poll.return_value = None
            process.stdin.write.side_effect = command
            return process

        with patch.dict(os.environ, KERNEL_NVME=''), \
                patch.multiple(runner, CODE=str(firmware), VARS_TEMPLATE=str(firmware),
                               source=Mock(return_value={}), build_kernel=Mock()), \
                patch.object(runner.subprocess, 'Popen', launch), patch.object(runner.time, 'sleep'), \
                patch.object(runner.time, 'monotonic', side_effect=range(200)):
            log = gui26.capture(str(firmware), None, shots)

        check = gui26.check_frame
        self.assertEqual(self.dumps, 2)
        self.assertEqual(check(log, shots, (2, 1)), [])
        self.assertTrue(check(log, shots, (1, 2)))
        self.assertTrue(check(log.rstrip(), shots, (2, 1)))
        self.assertTrue(check(log.replace(gui26.VIEW, gui26.VIEW + ' later'), shots, (2, 1)))
        self.assertTrue(check(log.replace('gui26 ack a', 'gui26 ack b'), shots, (2, 1)))
        old = f'{gui26.fnv(pixels):016x}'
        new = f'{gui26.fnv(redraw):016x}'
        self.assertEqual(check(log.replace(old, new), shots, (2, 1)), [])
        self.assertTrue(check(log.replace(new, old, 1), shots, (2, 1)))
        changing = old.join(log.rsplit(new, 1))
        self.assertIn('screen changed across both dumps', check(changing, shots, (2, 1)))
        shots[1].write_bytes(HEADER + pixels)
        self.assertTrue(check(log, shots, (2, 1)))


if __name__ == '__main__':
    unittest.main()
