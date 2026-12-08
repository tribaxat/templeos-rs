"""Host-only fixtures for the proposed AD2 decoder; no QEMU, assets or external dependencies.

From repository root: py -I tools/scripts/test_guest_events.py
"""
import os
import sys
import tracemalloc
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # -I drops the script directory.
import guest_events as ge  # noqa: E402


READY = b'@TOS-EVENT\t1\tready\tdesktop\n'
# Literal fixtures deliberately do not use a protocol encoder.
SERIAL = (b'serial log ready\r\nprompt\r\nprompt\r\n'
          b'@TOS-EVENT\t1\tready\tdesktop\r\n'
          b'@TOS-EVENT\t1\tdiagnostic\twarning\tboot.slow\tStill waiting: 2 tasks\n'
          b'@TOS-EVENT\t1\ttest\tmem.copy\tpass\n'
          b'@TOS-EVENT\t1\ttest\tfault-case\tfail\n'
          b'@TOS-EVENT\t1\ttest\tsmp\tskip\n')
EXPECTED = [
    {'version': 1, 'kind': 'ready', 'stage': 'desktop'},
    {'version': 1, 'kind': 'diagnostic', 'level': 'warning', 'code': 'boot.slow',
     'message': 'Still waiting: 2 tasks'},
    {'version': 1, 'kind': 'test', 'name': 'mem.copy', 'outcome': 'pass'},
    {'version': 1, 'kind': 'test', 'name': 'fault-case', 'outcome': 'fail'},
    {'version': 1, 'kind': 'test', 'name': 'smp', 'outcome': 'skip'},
]


class Streaming(unittest.TestCase):
    def test_fixture_at_every_split(self):
        for split in range(len(SERIAL) + 1):
            with self.subTest(split=split):
                decoder = ge.Decoder()
                events = decoder.feed(SERIAL[:split]) + decoder.feed(SERIAL[split:])
                decoder.finish()
                self.assertEqual(events, EXPECTED)
                self.assertEqual(decoder.bytes_seen, len(SERIAL))
                self.assertEqual(decoder.lines_seen, 8)
                self.assertEqual(decoder.ignored_lines, 3)
                self.assertEqual(decoder.events_seen, 5)
                self.assertEqual(decoder.malformed_lines, 0)
                self.assertEqual(decoder.truncated_lines, 0)
                self.assertIsNone(decoder.limit)

    def test_one_byte_chunks_and_empty_feeds(self):
        decoder = ge.Decoder()
        events = []
        for byte in SERIAL:
            self.assertEqual(decoder.feed(b''), [])
            events.extend(decoder.feed(bytes([byte])))
        self.assertEqual(events, EXPECTED)

    def test_no_event_until_lf_and_finish_is_final(self):
        for length in range(1, len(READY)):
            with self.subTest(length=length):
                decoder = ge.Decoder()
                self.assertEqual(decoder.feed(READY[:length]), [])
                decoder.finish()
                decoder.finish()
                self.assertEqual(decoder.truncated_lines, 1)
                self.assertEqual(decoder.events_seen, 0)
                with self.assertRaises(ValueError):
                    decoder.feed(READY)

    def test_empty_finish(self):
        decoder = ge.Decoder()
        decoder.finish()
        self.assertEqual(decoder.truncated_lines, 0)

    def test_order_and_duplicates_are_preserved(self):
        decoder = ge.Decoder()
        self.assertEqual(decoder.feed(READY * 2), [EXPECTED[0]] * 2)

    def test_text_is_not_structured_readiness(self):
        decoder = ge.Decoder()
        text = b'prompt prompt\nserial log ready\nlog: ' + READY
        self.assertEqual(decoder.feed(text), [])
        self.assertEqual(decoder.ignored_lines, 3)

    def test_bytes_only(self):
        decoder = ge.Decoder()
        for value in ('text', None, bytearray(READY), memoryview(READY)):
            with self.assertRaises(TypeError):
                decoder.feed(value)
        self.assertEqual(decoder.bytes_seen, 0)


class Validation(unittest.TestCase):
    def test_malformed_frames_recover_at_next_line(self):
        bad = [
            b'@TOS-EVENT', b'@TOS-EVENTgarbage',
            b'@TOS-EVENT\t2\tready\tdesktop', b'@TOS-EVENT\t01\tready\tdesktop',
            b'@TOS-EVENT\t1\tcommand\treboot', b'@TOS-EVENT\t1\tready',
            b'@TOS-EVENT\t1\tready\t', b'@TOS-EVENT\t1\tready\tdesktop\textra',
            b'@TOS-EVENT\t1\tready\twith space', b'@TOS-EVENT\t1\tready\t\xff',
            b'@TOS-EVENT\t1\tready\tx\r\r', b'@TOS-EVENT\t1\tready\t../path',
            b'@TOS-EVENT\t1\ttest\tcase\tPASS', b'@TOS-EVENT\t1\ttest\tcase',
            b'@TOS-EVENT\t1\ttest\tcase\tpass\textra',
            b'@TOS-EVENT\t1\tdiagnostic\tfatal\tcode\tmessage',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\t',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\ta\tb',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\t\x1b[31m',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\tbad\x00value',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\tbad\x7f',
            b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\t\xc3\xa9',
        ]
        for line in bad:
            with self.subTest(line=line):
                decoder = ge.Decoder()
                self.assertEqual(decoder.feed(line + b'\n' + READY), [EXPECTED[0]])
                self.assertEqual(decoder.malformed_lines, 1)
                self.assertIsNone(decoder.limit)

    def test_token_boundaries_for_every_token_field(self):
        for template in (b'@TOS-EVENT\t1\tready\t%s\n',
                         b'@TOS-EVENT\t1\ttest\t%s\tpass\n',
                         b'@TOS-EVENT\t1\tdiagnostic\tinfo\t%s\ttext\n'):
            for length, count in ((ge.MAX_FIELD_BYTES, 1), (ge.MAX_FIELD_BYTES + 1, 0)):
                with self.subTest(template=template, length=length):
                    decoder = ge.Decoder()
                    self.assertEqual(len(decoder.feed(template % (b'a' * length))), count)
                    self.assertEqual(decoder.malformed_lines, 1 - count)

    def test_message_boundaries_and_all_levels(self):
        for level in (b'info', b'warning', b'error'):
            for length, count in ((1, 1), (ge.MAX_MESSAGE_BYTES, 1),
                                  (ge.MAX_MESSAGE_BYTES + 1, 0)):
                decoder = ge.Decoder()
                data = b'@TOS-EVENT\t1\tdiagnostic\t' + level + b'\tcode\t' + b'~' * length + b'\n'
                self.assertEqual(len(decoder.feed(data)), count)
                self.assertEqual(decoder.malformed_lines, 1 - count)

    def test_all_nonprintable_message_bytes_rejected(self):
        for byte in (*range(10), *range(11, 32), *range(127, 256)):
            decoder = ge.Decoder()
            data = b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\ta' + bytes([byte]) + b'b\n'
            self.assertEqual(decoder.feed(data), [], byte)
            self.assertEqual(decoder.malformed_lines, 1, byte)

    def test_lf_is_always_a_record_boundary(self):
        decoder = ge.Decoder()
        events = decoder.feed(b'@TOS-EVENT\t1\tdiagnostic\tinfo\tcode\ta\nb\n')
        self.assertEqual(events[0]['message'], 'a')
        self.assertEqual(decoder.ignored_lines, 1)

    def test_line_boundary_includes_cr(self):
        for end in (b'\n', b'\r\n'):
            decoder = ge.Decoder()
            self.assertEqual(decoder.feed(b'x' * ge.MAX_LINE_BYTES + end), [])
            self.assertEqual(decoder.oversized_lines, int(end == b'\r\n'))
            self.assertEqual(decoder.ignored_lines, int(end == b'\n'))

    def test_overlong_line_cannot_smuggle_embedded_event(self):
        decoder = ge.Decoder()
        self.assertEqual(decoder.feed(b'x' * (ge.MAX_LINE_BYTES + 1) + READY), [])
        self.assertEqual(decoder.oversized_lines, 1)
        self.assertEqual(decoder.feed(READY), [EXPECTED[0]])

    def test_overlong_truncated_line(self):
        decoder = ge.Decoder()
        self.assertEqual(decoder.feed(b'x' * (ge.MAX_LINE_BYTES + 100)), [])
        decoder.finish()
        self.assertEqual(decoder.oversized_lines, 1)
        self.assertEqual(decoder.truncated_lines, 1)

    def test_adversarial_stream_is_chunk_independent(self):
        data = (bytes(range(256)) + b'\n' + b'@TOS-EVENT\t2\tready\tx\n'
                + b'x' * (ge.MAX_LINE_BYTES + 1) + READY + SERIAL + READY[:-1])
        whole = ge.Decoder()
        expected = whole.feed(data)
        whole.finish()
        for size in (1, 2, 3, 7, 64, 1024, 4096):
            with self.subTest(size=size):
                decoder = ge.Decoder()
                events = []
                for offset in range(0, len(data), size):
                    events.extend(decoder.feed(data[offset:offset + size]))
                    self.assertLessEqual(len(decoder._line), ge.MAX_LINE_BYTES)
                decoder.finish()
                self.assertEqual(events, expected)
                for counter in ('bytes_seen', 'lines_seen', 'events_seen', 'ignored_lines',
                                'malformed_lines', 'oversized_lines', 'truncated_lines', 'limit'):
                    self.assertEqual(getattr(decoder, counter), getattr(whole, counter), counter)

    def test_event_text_remains_data(self):
        decoder = ge.Decoder()
        data = b'@TOS-EVENT\t1\tdiagnostic\tinfo\ttext\t$(reboot); <script> & C:/file\n'
        self.assertEqual(decoder.feed(data)[0]['message'], '$(reboot); <script> & C:/file')


class Budgets(unittest.TestCase):
    def assert_stopped(self, decoder, reason):
        before = (decoder.bytes_seen, decoder.lines_seen, decoder.events_seen)
        self.assertEqual(decoder.limit, reason)
        self.assertEqual(decoder.feed(READY), [])
        self.assertEqual((decoder.bytes_seen, decoder.lines_seen, decoder.events_seen), before)
        self.assertEqual(len(decoder._line), 0)
        decoder.finish()

    def test_line_budget_including_noise(self):
        decoder = ge.Decoder()
        self.assertEqual(decoder.feed(b'\n' * (ge.MAX_LINES + 1) + READY), [])
        self.assertEqual(decoder.lines_seen, ge.MAX_LINES)
        self.assert_stopped(decoder, 'lines')

    def test_event_budget_across_calls(self):
        decoder = ge.Decoder()
        first = decoder.feed(READY * (ge.MAX_EVENTS - 1))
        self.assertEqual(len(first), ge.MAX_EVENTS - 1)
        self.assertIsNone(decoder.limit)
        self.assertEqual(decoder.feed(READY * 3), [EXPECTED[0]])
        self.assertEqual(decoder.events_seen, ge.MAX_EVENTS)
        self.assert_stopped(decoder, 'events')

    def test_byte_budget_across_calls_and_chunk_memory(self):
        decoder = ge.Decoder()
        # Allocate the caller's input before tracing, so a whole-chunk copy in feed is caught.
        huge = b'x' * (8 * ge.MAX_SERIAL_BYTES) + b'\n' + READY
        decoder.feed(b'x')
        tracemalloc.start()
        try:
            self.assertEqual(decoder.feed(huge), [])
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertLess(peak, 256 * 1024)
        self.assertEqual(decoder.bytes_seen, ge.MAX_SERIAL_BYTES)
        self.assertEqual(decoder.oversized_lines, 1)
        self.assert_stopped(decoder, 'bytes')

    def test_malformed_flood_also_stops(self):
        decoder = ge.Decoder()
        self.assertEqual(decoder.feed(b'@TOS-EVENT\n' * (ge.MAX_LINES + 1)), [])
        self.assertEqual(decoder.malformed_lines, ge.MAX_LINES)
        self.assert_stopped(decoder, 'lines')

    def test_output_list_is_bounded_for_single_large_chunk(self):
        decoder = ge.Decoder()
        events = decoder.feed(READY * (ge.MAX_EVENTS + 100))
        self.assertEqual(len(events), ge.MAX_EVENTS)
        self.assertEqual(decoder.bytes_seen, len(READY) * ge.MAX_EVENTS)
        self.assert_stopped(decoder, 'events')

    def test_noise_does_not_accumulate_between_chunks(self):
        decoder = ge.Decoder()
        for _ in range(100):
            self.assertEqual(decoder.feed(b'noise\n' * 10), [])
            self.assertEqual(len(decoder._line), 0)
        self.assertEqual(decoder.ignored_lines, 1000)
        self.assertEqual(decoder.feed(READY), [EXPECTED[0]])


class GuestFrames(unittest.TestCase):
    def test_emitted_lifecycle_fixture(self):
        data = (b'\r\n@TOS-EVENT\t1\tready\tprompt\r\n'
                b'\r\n@TOS-EVENT\t1\tdiagnostic\tinfo\ttest.start\tTest\r\n'
                b'\r\n@TOS-EVENT\t1\ttest\tTest\tfail\r\n'
                b'\r\n@TOS-EVENT\t1\tdiagnostic\tinfo\ttermination.halt\thalt requested\r\n')
        decoder = ge.Decoder()
        events = decoder.feed(data)
        self.assertEqual([e['kind'] for e in events], ['ready', 'diagnostic', 'test', 'diagnostic'])
        self.assertEqual(events[0]['stage'], 'prompt')
        self.assertEqual(events[2]['outcome'], 'fail')
        self.assertEqual(decoder.malformed_lines, 0)

    def test_legacy_view_preserves_exact_program_output(self):
        for newline in ('\n', '\r\n'):
            for output in ('answer', 'answer' + newline, ''):
                frame = newline + '@TOS-EVENT\t1\ttest\tTest\tpass' + newline
                raw = newline + '=== Test' + newline + output + frame + newline + '=== end' + newline
                self.assertEqual(ge.legacy_text(raw), raw.replace(frame, ''))
                self.assertIn('@TOS-EVENT', raw)  # The raw capture is never rewritten.

    def test_invalid_and_incomplete_frames_are_not_hidden(self):
        for line in ('@TOS-EVENT\t2\tready\tprompt\n', '@TOS-EVENT\t1\tready\tprompt',
                     '@TOS-EVENT\t1\tready\t' + 'x' * 1025 + '\n'):
            text = 'output\n' + line
            self.assertEqual(ge.legacy_text(text), text)


if __name__ == '__main__':
    unittest.main()
