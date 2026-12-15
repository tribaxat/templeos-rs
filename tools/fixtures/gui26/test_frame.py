"""GUI26 screen capture controls without a VM."""
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
import test_gui26_procs as gui26  # noqa: E402


class Frame(unittest.TestCase):
    def test_redraw(self):
        header = b'P6\n2 1\n255\n'
        pixels, redraw = b'abcdef', b'abcdeg'
        frame = f'win screen hash {gui26.fnv(pixels):016x}\r\n'
        later = f'win screen hash {gui26.fnv(redraw):016x}\r\n'
        ready = later + 'proc 1: test gui26.view pass\r\n'

        def boot(*, shot, finish_after=None, **kwargs):
            # At the deadline the panel has already changed. Only the first frame was hashed.
            self.assertFalse(shot.exists())
            self.assertFalse(gui26.run_kernel.final_frame(ready, finish_after))
            complete = gui26.run_kernel.final_frame(ready + frame, finish_after)
            shot.write_bytes(header + (pixels if complete else redraw))
            return ready + frame

        with tempfile.TemporaryDirectory() as tmp, patch.object(gui26.run_kernel, 'run', boot):
            shot = Path(tmp, 'view.ppm')
            shot.write_bytes(header + redraw)
            log = gui26.capture('image', None, shot)
            self.assertEqual(gui26.check_frame(log, shot, (2, 1)), [])
            self.assertTrue(gui26.check_frame(log, shot, (1, 2)))
            self.assertTrue(gui26.check_frame(ready + frame.rstrip(), shot, (2, 1)))
            shot.write_bytes(header + redraw)
            self.assertTrue(gui26.check_frame(log, shot, (2, 1)))
            self.assertTrue(gui26.check_frame(log + later, shot, (2, 1)))


if __name__ == '__main__':
    unittest.main()
