"""Offline PCM checks for docs/P7-Audio-Integration.md; never plays audio.

py -I tools/scripts/hda_wav.py tone capture.wav
py -I tools/scripts/hda_wav.py silence capture.wav
Success describes only the supplied PCM, not guest playback, routing or DMA stop.
"""
import argparse
from array import array
import json
import math
import os
import stat
import struct
import sys

MAX_FILE_BYTES = 4 * 1024 * 1024
RATE = 48_000
MAX_FRAMES = RATE * 2
WINDOW = RATE // 100  # 10 ms, anchored at frame zero, including a partial last window.
FORMAT = (1, 2, RATE, RATE * 4, 4, 16)


class CaptureError(ValueError):
    """A malformed capture or a failed offline measurement, with a stable code."""

    def __init__(self, code, detail):
        self.code = code
        super().__init__(f'{code}: {detail}')


def require(condition, code, detail):
    if not condition:
        raise CaptureError(code, detail)


def parse_pcm(blob):
    """Validate the entire bounded RIFF before decoding any signed LE samples.

    Unknown chunks are skipped by their padded extent, not recursively decoded.
    Chunk count is bounded by the file limit and each iteration advances >=8 bytes.
    """
    require(len(blob) <= MAX_FILE_BYTES, 'wav.size', 'capture exceeds 4 MiB')
    require(len(blob) >= 12 and blob[:4] == b'RIFF' and blob[8:12] == b'WAVE',
            'wav.header', 'expected RIFF/WAVE header')
    end = struct.unpack_from('<I', blob, 4)[0] + 8
    require(end == len(blob), 'wav.riff_length', 'RIFF extent must equal file length')
    offset, fmt, data = 12, None, None
    while offset < end:
        require(end - offset >= 8, 'wav.chunk_header', 'truncated chunk header')
        tag, size = struct.unpack_from('<4sI', blob, offset)
        start = offset + 8
        require(size <= end - start, 'wav.chunk_extent', 'chunk extends beyond RIFF')
        offset = start + size + (size & 1)
        require(offset <= end, 'wav.padding', 'missing odd-chunk padding byte')
        if tag == b'fmt ':
            require(fmt is None, 'wav.duplicate_fmt', 'multiple fmt chunks')
            require(size in (16, 18), 'wav.fmt_length', 'expected PCM fmt of 16 or 18 bytes')
            fmt = struct.unpack_from('<HHIIHH', blob, start)
            require(size == 16 or blob[start + 16:start + 18] == b'\0\0',
                    'wav.fmt_extension', 'PCM extension must be empty')
            require(fmt == FORMAT, 'wav.format',
                    'expected PCM code 1, stereo, 48000 Hz, 192000 B/s, align 4, 16 bits')
        elif tag == b'data':
            require(data is None, 'wav.duplicate_data', 'multiple data chunks')
            require(size > 0 and size % 4 == 0, 'wav.frames',
                    'data must contain nonempty whole stereo frames')
            require(size // 4 <= MAX_FRAMES, 'wav.audio_length', 'audio exceeds 2 seconds')
            data = (start, start + size)
    require(fmt is not None and data is not None, 'wav.missing_chunk', 'fmt and data required')
    samples = array('h')
    samples.frombytes(blob[data[0]:data[1]])
    if sys.byteorder != 'little':
        samples.byteswap()
    return samples


def rms(values):
    return math.sqrt(sum(v * v for v in values) / len(values))


def window_levels(channel):
    return [rms(channel[start:start + WINDOW]) for start in range(0, len(channel), WINDOW)]


def correlation(channel, frequency):
    step = math.tau * frequency / RATE
    real = sum(v * math.cos(i * step) for i, v in enumerate(channel))
    imag = sum(v * math.sin(i * step) for i, v in enumerate(channel))
    return math.hypot(real, imag) / len(channel)


def crossing_frequency(channel):
    armed, crossings = False, []
    for i, value in enumerate(channel):
        if value <= -1000:
            armed = True
        elif armed and value >= 1000:
            crossings.append(i)
            armed = False
    require(len(crossings) >= 2, 'tone.crossings', 'insufficient hysteresis crossings')
    return (len(crossings) - 1) * RATE / (crossings[-1] - crossings[0])


def analyze(blob, case):
    """Return fixed-profile metrics or raise CaptureError; no runtime acceptance."""
    require(case in ('tone', 'silence'), 'case', 'expected tone or silence')
    samples = parse_pcm(blob)
    left, right = samples[0::2], samples[1::2]
    frames = len(left)
    require(RATE * 700 // 1000 <= frames <= RATE * 850 // 1000,
            'pcm.duration', 'total data duration must be 700..850 ms')
    difference = math.sqrt(sum((a - b) ** 2 for a, b in zip(left, right)) / frames)
    require(difference <= 1, 'pcm.channels', 'full-capture channel difference RMS exceeds 1')
    levels = [window_levels(left), window_levels(right)]
    result = {'scope': 'offline_pcm_only', 'case': case, 'frames': frames,
              'duration_ms': frames * 1000 / RATE, 'channel_difference_rms': difference}
    if case == 'silence':
        maximum = max(max(channel) for channel in levels)
        require(maximum <= 2, 'silence.rms', 'a 10-ms or partial window RMS exceeds 2')
        return dict(result, maximum_window_rms=maximum)

    active = [i for i, pair in enumerate(zip(*levels)) if max(pair) > 500]
    require(bool(active), 'tone.missing', 'no window RMS exceeds 500')
    require(len(active) == active[-1] - active[0] + 1,
            'tone.spans', 'more than one active window span')
    start, end = active[0] * WINDOW, min((active[-1] + 1) * WINDOW, frames)
    span = end - start
    require(RATE * 240 // 1000 <= span <= RATE * 260 // 1000,
            'tone.duration', 'active window span must be 240..260 ms')
    peak = max(abs(v) for v in samples)
    require(2000 <= peak <= 10_000, 'tone.peak', 'capture peak must be 2000..10000')
    tail = end + RATE * 20 // 1000
    require(frames - tail >= RATE * 400 // 1000,
            'tone.tail_duration', 'less than 400 ms remains after the 20-ms transition discard')
    tail_rms = [rms(channel[tail:]) for channel in (left, right)]
    require(max(tail_rms) <= 2, 'tone.tail_rms', 'trailing channel RMS exceeds 2')

    central_start = start + (span - RATE // 5) // 2
    central = [channel[central_start:central_start + RATE // 5] for channel in (left, right)]
    tone_rms = [rms(channel) for channel in central]
    require(all(4000 <= value <= 9000 for value in tone_rms),
            'tone.rms', 'central 200-ms channel RMS must be 4000..9000')
    frequencies = [crossing_frequency(channel) for channel in central]
    require(all(438 <= value <= 442 for value in frequencies),
            'tone.frequency', 'hysteresis frequency must be 440 +/- 2 Hz')
    magnitudes = [[correlation(channel, frequency) for frequency in (430, 440, 450)]
                  for channel in central]
    require(all(target >= 2 * max(low, high) for low, target, high in magnitudes),
            'tone.correlation', '440-Hz magnitude must be at least twice 430/450-Hz magnitudes')
    return dict(result, active_window_start_ms=start * 1000 / RATE,
                active_window_span_ms=span * 1000 / RATE, peak=peak,
                central_rms=tone_rms, frequency_hz=frequencies,
                correlations_430_440_450=magnitudes, trailing_rms=tail_rms)


def analyze_file(path, case):
    # Refuse known special files before open; fstat rechecks the opened file.
    require(stat.S_ISREG(os.stat(path).st_mode), 'wav.file_type', 'capture must be a regular file')
    with open(path, 'rb') as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode), 'wav.file_type', 'capture must be a regular file')
        require(info.st_size <= MAX_FILE_BYTES, 'wav.size', 'capture exceeds 4 MiB')
        blob = source.read(MAX_FILE_BYTES + 1)  # Bound growth after fstat as well.
    return analyze(blob, case)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('case', choices=('tone', 'silence'))
    parser.add_argument('capture')
    args = parser.parse_args(argv)
    try:
        result = dict(analyze_file(args.capture, args.case), ok=True)
    except (CaptureError, OSError) as error:
        print(json.dumps({'scope': 'offline_pcm_only', 'case': args.case, 'ok': False,
                          'code': getattr(error, 'code', 'io'), 'error': str(error)}))
        return 1
    print(json.dumps(result, allow_nan=False))
    return 0


if __name__ == '__main__':
    sys.exit(main())
