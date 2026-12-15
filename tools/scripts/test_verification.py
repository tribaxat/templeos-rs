"""Exercise final grants, fail-closed scheduling and the real kernel case list without a VM."""
import json
import os
import sys
import tempfile
import threading
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_kernel as kernel
import verification as v


class Grants(unittest.TestCase):
    def setUp(self):
        self.lanes = {'lane1': dict(state='granted', issue=7, threadId='owner', requestId='r'),
                      'lane2': dict(state='free')}
        self.ledger = dict(maxVmInstances=2, vmLanes=self.lanes)

    def test_repeat_release_and_stale_request(self):
        for _ in range(2):
            self.assertEqual(v.spare(self.ledger, 'lane1', 'r'), 'lane2')
        with self.assertRaises(ValueError):
            v.spare(self.ledger, 'lane1', 'old', release=True)
        self.assertEqual(self.lanes['lane2']['state'], 'granted')
        v.spare(self.ledger, 'lane1', 'r', release=True)
        self.assertEqual(self.lanes['lane2']['state'], 'free')
        self.assertEqual(self.lanes['lane1']['state'], 'granted')

    def test_competition_and_inconsistent_snapshot(self):
        for lane in [dict(state='granted', issue=8), dict(state='free', threadId='other'),
                     dict(state='reserved')]:
            self.lanes['lane2'] = lane
            self.assertIsNone(v.spare(self.ledger, 'lane1', 'r'))
            self.assertIs(self.lanes['lane2'], lane)
        self.ledger['maxVmInstances'] = 1
        self.lanes['lane2'] = dict(state='free')
        with self.assertRaises(ValueError):
            v.spare(self.ledger, 'lane1', 'r')

    def test_bounded_history_and_invalid_regrant(self):
        for _ in range(100):
            self.assertEqual(v.spare(self.ledger, 'lane1', 'r'), 'lane2')
            v.spare(self.ledger, 'lane1', 'r', release=True)
        self.assertNotIn('previousOwner', self.lanes['lane2']['previousOwner'])
        v.spare(self.ledger, 'lane1', 'r')
        self.ledger['maxVmInstances'] = 3
        with self.assertRaises(ValueError):
            v.spare(self.ledger, 'lane1', 'r')
        self.lanes['lane3'] = self.lanes['lane2'].copy()
        with self.assertRaises(ValueError):
            v.spare(self.ledger, 'lane1', 'r', release=True)
        self.assertEqual(self.lanes['lane2']['state'], 'granted')
        del self.lanes['lane3']
        self.ledger['maxVmInstances'] = 2
        self.lanes['lane1']['secondaryOf'] = 'lane1'
        with self.assertRaises(ValueError):
            v.spare(self.ledger, 'lane1', 'r', release=True)
        self.assertEqual(self.lanes['lane1']['state'], 'granted')

    def test_capacity(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            self.assertEqual(v.capacity(), 1)
            for bad in ('0', '-1', '3', 'two', ''):
                os.environ['TOS_KERNEL_JOBS'] = bad
                with self.assertRaises(SystemExit):
                    v.capacity()
            os.environ['TOS_KERNEL_JOBS'] = '2'
            self.assertEqual(v.capacity(), 2)
            os.environ['KERNEL_NVME'] = 'qemu'
            self.assertEqual(v.capacity(), 1)


class Matrix(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.schedule = v.Schedule(root.name)

    def rows(self):
        return [json.loads(line) for line in self.schedule.path.read_text().splitlines()]

    def test_two_live_then_drain_on_failure(self):
        both = threading.Barrier(2, timeout=5)

        def fail(row):
            both.wait()
            raise SystemExit('failed boot')

        with self.assertRaisesRegex(SystemExit, 'failed boot'):
            self.schedule.independent([('a', fail), ('b', fail), ('c', self.fail)], 2)
        self.assertCountEqual([r['case'] for r in self.rows()], ['a', 'b'])
        self.assertTrue(all(r['result'] == 'failed' for r in self.rows()))

    def test_matrix(self):
        calls = []

        def boot(timeout, **opts):
            fault = os.environ['KERNEL_FAULT']
            calls.append((fault, opts['qemu_args'], opts['batch'] is kernel.plain))
            opts['record']['run'] = 'target/runs/example'
            return ' '.join(kernel.DBG) + ' PCI Express Some('

        with (mock.patch.dict(os.environ, {'TOS_KERNEL_JOBS': '2', 'KERNEL_NVME': '', 'TOS_QEMU_ARGS': 'outer'}),
              mock.patch.object(kernel.run_kernel, 'run', boot),
              mock.patch.object(kernel, 'check', return_value='\n42\n392\nreset: triple fault\n'),
              mock.patch.object(kernel, 'number')):
            kernel.full(self.schedule)
            self.assertEqual(os.environ['TOS_QEMU_ARGS'], 'outer')
        self.assertEqual(calls[:6], [(f, kernel.SMP.strip(), False) for f in sorted(kernel.FAULTS) + ['throw']])
        expected = [a for a, _ in kernel.MACHINES] + ['', '-accel whpx']
        self.assertCountEqual(calls[6:], [('', (a + kernel.SMP).strip(), True) for a in expected])
        self.assertEqual(len(self.rows()), len(calls))
        for row in self.rows():
            self.assertEqual(row['result'], 'passed')
            self.assertEqual(row['run'], 'target/runs/example')
            self.assertGreaterEqual(row['elapsed_s'], 0)
            self.assertGreaterEqual(row['wait_s'], 0)


if __name__ == '__main__':
    unittest.main()
