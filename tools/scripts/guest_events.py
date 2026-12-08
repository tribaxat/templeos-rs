"""Bounded host decoder for the AD2 development guest serial protocol.

See docs/AD2-Guest-Events.md. Feed raw serial bytes incrementally and call finish() at EOF.
This module does no I/O and never interprets an event as a command or a successful run.
"""
import re

PREFIX = '@TOS-EVENT'
VERSION = '1'
MAX_LINE_BYTES = 1024  # Before LF, including an optional terminal CR.
MAX_FIELD_BYTES = 64
MAX_MESSAGE_BYTES = 512
MAX_SERIAL_BYTES = 1 << 20
MAX_LINES = 16384
MAX_EVENTS = 4096

TOKEN = re.compile(r'[A-Za-z0-9_.:-]{1,64}', re.ASCII)


def legacy_text(text):
    """Remove validated event frames and their isolating LF for exact legacy-output comparisons."""
    def strip(match):
        decoder = Decoder()
        return '' if decoder.feed(match[1].encode('latin-1')) else match[0]
    return re.sub(r'\r?\n(@TOS-EVENT[^\n]*\n)', strip, text)


def _event(line):
    """A validated event dict, or None for a malformed framed line (all sizes bounded)."""
    try:
        fields = line.decode('ascii').split('\t')
    except UnicodeDecodeError:
        return None
    if len(fields) < 3 or fields[:2] != [PREFIX, VERSION]:
        return None
    kind, values = fields[2], fields[3:]
    if kind == 'ready' and len(values) == 1 and TOKEN.fullmatch(values[0]):
        return {'version': 1, 'kind': kind, 'stage': values[0]}
    if kind == 'diagnostic' and len(values) == 3:
        level, code, message = values
        if (level in ('info', 'warning', 'error') and TOKEN.fullmatch(code)
                and 1 <= len(message) <= MAX_MESSAGE_BYTES
                and all(' ' <= c <= '~' for c in message)):
            return {'version': 1, 'kind': kind, 'level': level, 'code': code, 'message': message}
    if kind == 'test' and len(values) == 2:
        name, outcome = values
        if TOKEN.fullmatch(name) and outcome in ('pass', 'fail', 'skip'):
            return {'version': 1, 'kind': kind, 'name': name, 'outcome': outcome}
    return None


class Decoder:
    """One serial stream. Returned lists together contain at most MAX_EVENTS events.

    Limits include ordinary serial noise. Reaching any budget sets limit and stops consumption;
    callers must treat that as incomplete evidence. Counters retain no guest-controlled text.
    finish() discards an unterminated line, closes the stream and is idempotent.
    """
    def __init__(self):
        self.bytes_seen = 0
        self.lines_seen = 0
        self.events_seen = 0
        self.ignored_lines = 0
        self.malformed_lines = 0
        self.oversized_lines = 0
        self.truncated_lines = 0
        self.limit = None
        self.closed = False
        self._line = bytearray()
        self._dropping = False

    def _stop(self, reason):
        self.limit = reason
        self._line.clear()
        self._dropping = False

    def feed(self, chunk):
        """Consume bytes without copying the chunk; return only complete, validated events.

        After a limit, later feeds return []. After finish(), feed raises ValueError.
        The caller owns the input chunk and should read the serial file in bounded blocks.
        """
        if self.closed:
            raise ValueError('serial stream is closed')
        if not isinstance(chunk, bytes):
            raise TypeError('serial chunks must be bytes')
        events = []
        if self.limit:
            return events
        for byte in chunk:
            self.bytes_seen += 1
            if byte == 10:
                self.lines_seen += 1
                if not self._dropping:
                    line = self._line
                    if line.endswith(b'\r'):
                        del line[-1:]
                    if line.startswith(PREFIX.encode('ascii')):
                        event = _event(line)
                        if event is None:
                            self.malformed_lines += 1
                        else:
                            events.append(event)
                            self.events_seen += 1
                    else:
                        self.ignored_lines += 1
                self._line.clear()
                self._dropping = False
            elif not self._dropping:
                if len(self._line) == MAX_LINE_BYTES:
                    self.oversized_lines += 1
                    self._line.clear()
                    self._dropping = True
                else:
                    self._line.append(byte)
            if self.events_seen == MAX_EVENTS:
                self._stop('events')
            elif self.lines_seen == MAX_LINES:
                self._stop('lines')
            elif self.bytes_seen == MAX_SERIAL_BYTES:
                self._stop('bytes')
            if self.limit:
                break
        return events

    def finish(self):
        """Close at EOF; an incomplete final line can never supply an event."""
        if not self.closed:
            if self._line or self._dropping:
                self.truncated_lines += 1
            self._line.clear()
            self._dropping = False
            self.closed = True
