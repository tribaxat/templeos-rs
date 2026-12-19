"""Check test_ad12_editor.py's final screen oracle without a VM (#749)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_ad12_editor as editor  # noqa: E402

SIZE = (1920, 1080)
STABLE, LATE, OTHER = '9c242fbf71b3c7ca', '6419aab11d0fe790', '0123456789abcdef'


def old_mismatch(size, dumped_size, digest, logged):
    """The final check of test_ad12_editor.py before #749: the last logged hash only."""
    return dumped_size != size or digest != logged[-1]


class FinalScreen(unittest.TestCase):
    def test_frame_logged_after_dump_passes(self):
        logged = [STABLE] * 23 + [LATE]
        self.assertIsNone(editor.screen_mismatch(SIZE, SIZE, STABLE, logged))
        # Control: the comparison before #749 fails here.
        self.assertTrue(old_mismatch(SIZE, SIZE, STABLE, logged))

    def test_window_is_four_frames(self):
        logged = [OTHER] + [LATE] * 3
        self.assertIsNone(editor.screen_mismatch(SIZE, SIZE, OTHER, logged))
        self.assertIsNotNone(editor.screen_mismatch(SIZE, SIZE, OTHER, [OTHER] + [LATE] * 4))

    def test_screen_unlike_every_logged_hash_fails(self):
        bad = editor.screen_mismatch(SIZE, SIZE, OTHER, [STABLE] * 23 + [LATE])
        self.assertIn(OTHER, bad)
        self.assertIn(STABLE, bad)
        self.assertIn(LATE, bad)

    def test_hash_older_than_window_fails(self):
        logged = [OTHER] + [STABLE] * editor.RECENT
        self.assertIsNotNone(editor.screen_mismatch(SIZE, SIZE, OTHER, logged))

    def test_wrong_size_fails(self):
        self.assertIsNotNone(editor.screen_mismatch(SIZE, (1280, 800), STABLE, [STABLE]))

    def test_no_hash_logged_fails(self):
        self.assertEqual(editor.screen_mismatch(SIZE, SIZE, STABLE, []), 'no screen hash logged')


if __name__ == '__main__':
    unittest.main()
