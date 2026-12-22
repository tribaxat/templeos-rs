"""Run the real reference comparator against fixtures, without launching a VM.

Usage: py -I tools/scripts/test_kernel_ref_host.py
"""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from unittest.mock import ANY, call, patch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_kernel_ref as gate  # noqa: E402


def fixture(count, visible):
    rows = {'mp.count': str(visible), 'hwmp.count': str(count),
            'mp.cpu.0.num': '0', 'mp.cpu.0.self': '1', 'mp.cpu.0.tr': '0',
            'mp.cpu.0.tss_tr': '80', 'mp.cpu.0.seth': '1', 'mp.cpu.0.idle': '1',
            'mp.apic.0': '1'}
    for cpu in range(count):
        rows.update({f'hwmp.cpu.{cpu}.num': str(cpu), f'hwmp.cpu.{cpu}.self': '1',
                     f'hwmp.cpu.{cpu}.tr': '0', f'hwmp.cpu.{cpu}.tss_tr': f'{0x80 + 16 * cpu:X}',
                     f'hwmp.cpu.{cpu}.seth': '1', f'hwmp.cpu.{cpu}.idle': '1',
                     f'hwmp.apic.{cpu}': '1'})
    return rows


def compare(old, new, timed_out=True, qemu_exit=0):
    def text(rows):
        return chr(10).join(f'ref {key}={value}' for key, value in rows.items())

    def booted(record, **_):
        record['run'] = directory
        with open(os.path.join(directory, 'run.json'), 'w', encoding='utf-8') as f:
            json.dump({'result': {'timed_out': timed_out, 'qemu_exit': qemu_exit}}, f)
        return text(new)
    with tempfile.TemporaryDirectory() as directory, \
            patch.object(gate.tos_ref, 'run', return_value=text(old)), \
            patch.object(gate.run_kernel, 'run', side_effect=booted) as boot, \
            contextlib.redirect_stdout(io.StringIO()):
        gate.main()
    return boot


class TimeLimit(unittest.TestCase):
    def test_no_key_is_typed_and_the_default_limit_stays(self):
        # Typing makes the verdict depend on where the time limit falls between two keys (#832).
        boot = compare(fixture(1, 1), fixture(1, 1))
        self.assertEqual(boot.call_args, call(keys=None, record=ANY))

    def test_a_kernel_that_ends_before_the_limit_is_rejected(self):
        for code in (0, 1, 3):   # a reset, and exits through isa-debug-exit
            with self.subTest(code=code), self.assertRaisesRegex(SystemExit, 'before the time limit'):
                compare(fixture(1, 1), fixture(1, 1), timed_out=False, qemu_exit=code)

    def test_a_fact_missing_at_the_limit_is_rejected(self):
        new = fixture(1, 1)
        new.popitem()
        with self.assertRaises(SystemExit):
            compare(fixture(1, 1), new)


class ReferenceBoundary(unittest.TestCase):
    def test_single_and_four_cpu_hardware(self):
        for count in (1, 4):
            with self.subTest(count=count):
                compare(fixture(count, count), fixture(count, count))

    def test_hiding_cores_is_rejected(self):
        with self.assertRaises(SystemExit):
            compare(fixture(4, 4), fixture(4, 1))

    def test_missing_hardware_cpu_is_not_expected(self):
        with self.assertRaises(SystemExit):
            compare(fixture(4, 4), fixture(3, 3))

    def test_wrong_hardware_count_is_not_expected(self):
        new = fixture(4, 4)
        new['hwmp.count'] = '3'
        with self.assertRaises(SystemExit):
            compare(fixture(4, 4), new)

    def test_wrong_ap_record_or_id_is_not_expected(self):
        for key, value in (('hwmp.cpu.3.num', '0'), ('hwmp.cpu.3.tss_tr', '80'),
                           ('hwmp.apic.3', '0')):
            new = fixture(4, 4)
            new[key] = value
            with self.subTest(key=key), self.assertRaises(SystemExit):
                compare(fixture(4, 4), new)

    def test_every_core_requires_live_executive_and_idle_task(self):
        for key in ('mp.cpu.0.seth', 'mp.cpu.0.idle', 'hwmp.cpu.2.seth', 'hwmp.cpu.3.idle'):
            new = fixture(4, 4)
            new[key] = '0'
            with self.subTest(key=key), self.assertRaises(SystemExit):
                compare(fixture(4, 4), new)


if __name__ == '__main__':
    unittest.main()
