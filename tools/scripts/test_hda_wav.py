"""Synthetic offline capture tests; no QEMU, guest, host audio or external assets.

From repository root: py -I tools/scripts/test_hda_wav.py
"""
from array import array
import json
import math
import os
from pathlib import Path
import random
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I drops the script directory.
import hda_wav as hw  # noqa: E402


def chunk(tag, payload):
    return tag + struct.pack('<I', len(payload)) + payload + (b'\0' if len(payload) & 1 else b'')


def riff(*chunks):
    body = b'WAVE' + b''.join(chunks)
    return b'RIFF' + struct.pack('<I', len(body)) + body


FMT = struct.pack('<HHIIHH', 1, 2, 48000, 192000, 4, 16)


def wav(pcm, fmt=FMT):
    return riff(chunk(b'fmt ', fmt), chunk(b'data', pcm))


def pcm(total_ms=750, tone_ms=250, hz=440, amplitude=8192, sine=False,
        phase=0, leading_ms=0, quiet=0, difference=0):
    out = array('h')
    for i in range(total_ms * 48):
        t = i - leading_ms * 48
        if 0 <= t < tone_ms * 48:
            angle = math.tau * hz * t / 48000 + phase
            value = int(amplitude * math.sin(angle)) if sine else (amplitude if math.sin(angle) >= 0 else -amplitude)
        else:
            value = quiet
        out.extend((value, value + difference))
    if sys.byteorder != 'little':
        out.byteswap()
    return out.tobytes()


class Captures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.square_pcm = pcm()
        cls.square = wav(cls.square_pcm)
        cls.sine = wav(pcm(sine=True, phase=1.234))

    def rejected(self, code, blob, case='tone', parse=False):
        with self.assertRaises(hw.CaptureError) as caught:
            hw.parse_pcm(blob) if parse else hw.analyze(blob, case)
        self.assertEqual(caught.exception.code, code)
        self.assertIn(code + ':', str(caught.exception))

    def test_square_and_arbitrary_phase_sine(self):
        for capture in (self.square, self.sine):
            with self.subTest(sine=capture is self.sine):
                result = hw.analyze(capture, 'tone')
                self.assertEqual(result['scope'], 'offline_pcm_only')
                self.assertEqual(result['frames'], 36000)
                self.assertEqual(result['duration_ms'], 750)
                self.assertEqual(result['active_window_span_ms'], 250)
                self.assertTrue(all(abs(f - 440) < 0.1 for f in result['frequency_hz']))
                self.assertEqual(result['trailing_rms'], [0, 0])

    def test_riff_chunks_padding_order_and_pcm_extension(self):
        blob = riff(chunk(b'JUNK', b'x'), chunk(b'data', self.square_pcm),
                    chunk(b'fmt ', FMT + b'\0\0'), chunk(b'LIST', b'not recursively parsed'))
        self.assertEqual(hw.analyze(blob, 'tone')['frames'], 36000)
        tiny = wav(struct.pack('<hhhh', -32768, -1, 1, 32767))
        self.assertEqual(list(hw.parse_pcm(tiny)), [-32768, -1, 1, 32767])
        many = riff(chunk(b'JUNK', b'') * 4096, chunk(b'fmt ', FMT), chunk(b'data', b'\0' * 4))
        self.assertEqual(list(hw.parse_pcm(many)), [0, 0])

    def test_header_chunk_and_length_failures(self):
        tiny = wav(b'\0' * 4)
        for end in range(len(tiny)):
            with self.subTest(prefix=end), self.assertRaises(hw.CaptureError):
                hw.parse_pcm(tiny[:end])
        for marker in (b'RIFX', b'RF64', b'nope'):
            self.rejected('wav.header', marker + tiny[4:], parse=True)
        self.rejected('wav.header', tiny[:8] + b'NOPE' + tiny[12:], parse=True)
        self.rejected('wav.riff_length', tiny + b'x', parse=True)
        self.rejected('wav.riff_length', tiny[:4] + struct.pack('<I', 0xffffffff) + tiny[8:], parse=True)
        self.rejected('wav.chunk_header', riff(b'abc'), parse=True)
        self.rejected('wav.chunk_extent', riff(b'JUNK' + struct.pack('<I', 0xffffffff)), parse=True)
        self.rejected('wav.padding', riff(b'JUNK' + struct.pack('<I', 1) + b'x'), parse=True)
        for blob in (riff(), riff(chunk(b'fmt ', FMT)), riff(chunk(b'data', b'\0' * 4))):
            self.rejected('wav.missing_chunk', blob, parse=True)

    def test_duplicate_and_wrong_format_rejected(self):
        self.rejected('wav.duplicate_fmt', riff(chunk(b'fmt ', FMT) * 2, chunk(b'data', b'\0' * 4)), parse=True)
        self.rejected('wav.duplicate_data', riff(chunk(b'fmt ', FMT), chunk(b'data', b'\0' * 4) * 2), parse=True)
        for i, bad in enumerate((3, 1, 44100, 100, 2, 24)):
            values = [1, 2, 48000, 192000, 4, 16]
            values[i] = bad
            self.rejected('wav.format', wav(b'\0' * 4, struct.pack('<HHIIHH', *values)), parse=True)
        for size in (0, 15, 17, 19, 40):
            self.rejected('wav.fmt_length', wav(b'\0' * 4, bytes(size)), parse=True)
        self.rejected('wav.fmt_extension', wav(b'\0' * 4, FMT + b'\1\0'), parse=True)

    def test_size_frame_and_audio_duration_bounds(self):
        self.rejected('wav.size', bytes(hw.MAX_FILE_BYTES + 1), parse=True)
        tiny = wav(b'\0' * 4)
        maximum = riff(chunk(b'fmt ', FMT), chunk(b'data', b'\0' * 4),
                       chunk(b'JUNK', bytes(hw.MAX_FILE_BYTES - len(tiny) - 8)))
        self.assertEqual(len(maximum), hw.MAX_FILE_BYTES)
        self.assertEqual(list(hw.parse_pcm(maximum)), [0, 0])
        for size in (0, 1, 2, 3, 5):
            self.rejected('wav.frames', wav(bytes(size)), parse=True)
        self.assertEqual(len(hw.parse_pcm(wav(bytes(96000 * 4)))), 96000 * 2)
        self.rejected('wav.audio_length', wav(bytes(96001 * 4)), parse=True)

    def test_total_duration_boundaries(self):
        for duration in (700, 850):
            self.assertEqual(hw.analyze(wav(pcm(total_ms=duration)), 'tone')['duration_ms'], duration)
        for duration in (699, 851):
            self.rejected('pcm.duration', wav(pcm(total_ms=duration)))
        self.rejected('pcm.duration', wav(self.square_pcm[:33600 * 4 - 4]))
        self.rejected('pcm.duration', wav(pcm(total_ms=850) + b'\0' * 4))

    def test_active_window_duration_and_quantization(self):
        for duration in (240, 260):
            result = hw.analyze(wav(pcm(tone_ms=duration)), 'tone')
            self.assertEqual(result['active_window_span_ms'], duration)
        for duration in (230, 270):
            self.rejected('tone.duration', wav(pcm(tone_ms=duration)))
        # Edges are measured in fixed windows, not asserted to be exact sample boundaries.
        result = hw.analyze(wav(pcm(tone_ms=245, leading_ms=5)), 'tone')
        self.assertEqual(result['active_window_start_ms'], 0)
        self.assertEqual(result['active_window_span_ms'], 250)

    def test_amplitude_boundaries(self):
        for amplitude in (4000, 9000):
            hw.analyze(wav(pcm(amplitude=amplitude)), 'tone')
        for amplitude in (3999, 9001):
            self.rejected('tone.rms', wav(pcm(amplitude=amplitude)))
        hw.analyze(wav(pcm(amplitude=10000, sine=True)), 'tone')
        self.rejected('tone.peak', wav(pcm(amplitude=10001, sine=True)))
        self.rejected('tone.peak', wav(pcm(amplitude=1999)))
        self.rejected('tone.peak', wav(pcm(amplitude=32767)))

    def test_silence_and_partial_final_window(self):
        for level in (0, 2):
            result = hw.analyze(wav(pcm(tone_ms=0, quiet=level)), 'silence')
            self.assertEqual(result['maximum_window_rms'], level)
        self.rejected('silence.rms', wav(pcm(tone_ms=0, quiet=3)), 'silence')
        self.rejected('silence.rms', self.square, 'silence')
        self.rejected('tone.missing', wav(pcm(tone_ms=0)))
        partial = pcm(total_ms=700, tone_ms=0) + struct.pack('<hh', 3, 3)
        self.rejected('silence.rms', wav(partial), 'silence')

    def test_channel_difference_and_inversion(self):
        result = hw.analyze(wav(pcm(difference=1)), 'tone')
        self.assertEqual(result['channel_difference_rms'], 1)
        self.rejected('pcm.channels', wav(pcm(difference=2)))
        inverted = bytearray(self.square_pcm)
        for i in range(0, len(inverted), 4):
            value = struct.unpack_from('<h', inverted, i)[0]
            struct.pack_into('<h', inverted, i + 2, -value)
        self.rejected('pcm.channels', wav(inverted))

    def test_tail_duration_noise_and_repeated_tone(self):
        hw.analyze(wav(pcm(quiet=2)), 'tone')
        hw.analyze(wav(pcm(leading_ms=80)), 'tone')  # Exactly 400 ms after transition discard.
        self.rejected('tone.tail_rms', wav(pcm(quiet=3)))
        self.rejected('tone.tail_duration', wav(pcm(leading_ms=90)))
        self.rejected('tone.tail_duration', wav(pcm(leading_ms=100)))
        repeated = self.square_pcm[:-4800 * 4] + self.square_pcm[:4800 * 4]
        self.rejected('tone.spans', wav(repeated))
        broken = bytearray(self.square_pcm)
        broken[120 * 192:140 * 192] = bytes(20 * 192)
        self.rejected('tone.spans', wav(broken))

    def test_frequency_and_neighbor_dominance(self):
        for hz in (438.1, 441.9):
            hw.analyze(wav(pcm(hz=hz, sine=True)), 'tone')
        for hz in (430, 437, 443, 450, 880):
            self.rejected('tone.frequency', wav(pcm(hz=hz, sine=True)))
        mixed = bytearray(self.square_pcm)
        for i in range(12000):
            value = int(6000 * math.sin(math.tau * 440 * i / 48000)
                        + 4000 * math.sin(math.tau * 430 * i / 48000))
            struct.pack_into('<hh', mixed, i * 4, value, value)
        self.rejected('tone.correlation', wav(mixed))

    def test_declared_field_mutations_do_not_raise_uncontrolled_errors(self):
        rng = random.Random(27)
        seed = wav(b'\0' * 16)
        for _ in range(500):
            blob = bytearray(seed)
            for _ in range(3):
                blob[rng.randrange(len(blob))] = rng.randrange(256)
            try:
                hw.parse_pcm(blob)
            except hw.CaptureError:
                pass

    def test_file_read_bound_and_cli_diagnostics(self):
        script = Path(__file__).with_name('hda_wav.py')
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'capture.wav'
            path.write_bytes(self.square)
            self.assertEqual(hw.analyze_file(path, 'tone')['frames'], 36000)
            completed = subprocess.run([sys.executable, '-I', str(script), 'tone', str(path)],
                                       capture_output=True, text=True, timeout=5)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertTrue(json.loads(completed.stdout)['ok'])
            path.write_bytes(b'bad capture')
            completed = subprocess.run([sys.executable, '-I', str(script), 'tone', str(path)],
                                       capture_output=True, text=True, timeout=5)
            self.assertEqual(completed.returncode, 1)
            result = json.loads(completed.stdout)
            self.assertEqual(result['code'], 'wav.header')
            self.assertFalse(result['ok'])
            self.assertEqual(result['scope'], 'offline_pcm_only')
            missing = subprocess.run([sys.executable, '-I', str(script), 'silence', str(path) + '.missing'],
                                     capture_output=True, text=True, timeout=5)
            self.assertEqual(missing.returncode, 1)
            self.assertEqual(json.loads(missing.stdout)['code'], 'io')
            path.write_bytes(bytes(hw.MAX_FILE_BYTES + 512))
            with self.assertRaisesRegex(hw.CaptureError, 'wav.size'):
                hw.analyze_file(path, 'tone')
            # File growth after the metadata check still meets the max+1 read cap.
            with patch.object(hw.os, 'fstat', return_value=SimpleNamespace(st_mode=0o100600, st_size=0)):
                with self.assertRaisesRegex(hw.CaptureError, 'wav.size'):
                    hw.analyze_file(path, 'tone')

    def test_special_files_refused_before_open(self):
        with patch.object(hw.os, 'stat', return_value=SimpleNamespace(st_mode=0o010600)):
            with patch('builtins.open') as opened:
                with self.assertRaisesRegex(hw.CaptureError, 'wav.file_type'):
                    hw.analyze_file('not-a-capture', 'tone')
                opened.assert_not_called()


if __name__ == '__main__':
    unittest.main()
