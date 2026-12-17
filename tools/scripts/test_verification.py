"""Exercise final grants, fail-closed scheduling and the real kernel case list without a VM."""
import json
import os
import sqlite3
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


WT = 'C:\\Users\\me\\.t3\\worktrees\\TempleOS\\'
STOPPED = dict(state='stopped', outcome='completed')


def granted(issue, thread, **extra):
    return dict(state='granted', issue=issue, threadId=thread, requestId=f'r{issue}',
                previousOwner=dict(state='free', reason='older'), **extra)


class Reap(unittest.TestCase):
    """The 2026-12-17 incident: two owners stopped on a usage limit with lanes granted."""

    def setUp(self):
        self.lanes = {'lane1': granted(698, 'a'), 'lane2': dict(state='free'),
                      'lane3': granted(624, 'b'), 'lane4': granted(624, 'b', secondaryOf='lane3'),
                      'lane5': dict(state='free'), 'lane6': dict(state='free')}
        self.ledger = dict(maxVmInstances=6, vmLanes=self.lanes,
                           tasks={'698': dict(worktreePath=WT + 't3-aaa'), '624': dict(worktreePath=WT + 't3-bbb')})
        self.threads = {'a': STOPPED, 'b': dict(STOPPED, outcome='failed')}
        self.procs = []

    def reap(self):
        return v.reap(self.ledger, self.threads.get, lambda: self.procs, clock='T')

    def test_stopped_owners_are_freed_with_history(self):
        self.procs = [dict(pid=1, name='qemu-system-x86_64.exe', commandLine=f'-drive file={WT}t3-ccc/target/runs/x'),
                      dict(pid=2, name='python.exe', commandLine='claude_bridge.py --port 1'),
                      dict(pid=3, name='code.exe', commandLine=f'{WT}t3-aaa')]
        report = self.reap()
        self.assertCountEqual(report['freed'], ['lane1', 'lane3', 'lane4'])
        for name in ('lane1', 'lane3', 'lane4'):
            lane = self.lanes[name]
            self.assertEqual((lane['state'], lane['threadId'], lane['releasedAtUtc']), ('free', None, 'T'))
            self.assertIn('reaped', lane['reason'])
            self.assertEqual(lane['previousOwner']['state'], 'granted')
            self.assertEqual(lane['previousOwner']['previousOwner']['reason'], 'older')
        self.assertEqual(self.lanes['lane4']['previousOwner']['secondaryOf'], 'lane3')
        # The owner resumes and is granted again; the spare procedure works on the reaped lanes.
        self.lanes['lane3'] = granted(624, 'b')
        self.assertEqual(v.spare(self.ledger, 'lane3', 'r624'), 'lane1')

    def test_live_process_keeps_the_owner(self):
        for proc in [dict(pid=9, name='qemu-system-x86_64.exe', commandLine=f'-serial file:{WT}T3-AAA/target/runs/1/s'),
                     dict(pid=9, name='cargo.exe', commandLine='cargo test -p klib'),
                     dict(pid=9, name='py.exe', commandLine=f'-I {WT}t3-aaa/tools/scripts/test_kernel.py')]:
            self.lanes['lane1'] = granted(698, 'a')
            self.lanes['lane3'] = granted(624, 'b', runDir='D:/elsewhere/run3')
            self.procs = [proc]
            report = self.reap()
            self.assertEqual(self.lanes['lane1']['state'], 'granted')
            self.assertIn('process 9', report['kept']['a'])
        # A test in a's worktree does not hold b; an unattributed cargo held both above.
        self.assertEqual(self.lanes['lane3']['state'], 'free')
        self.lanes['lane3'] = granted(624, 'b', runDir='D:/elsewhere/run3')
        self.lanes['lane4'] = granted(624, 'b', secondaryOf='lane3')
        self.procs = [dict(pid=9, name='rustc.exe', commandLine=f'--out-dir D:/elsewhere/run3/x {WT}t3-ccc/src')]
        self.reap()
        self.assertEqual((self.lanes['lane1']['state'], self.lanes['lane3']['state']), ('free', 'granted'))

    def test_running_idle_and_unknown_owners_are_kept(self):
        for state in [dict(state='active', outcome='running'), dict(state='idle', outcome='interrupted'),
                      dict(state='unknown', reason='schema'), None]:
            self.threads = {'a': state, 'b': state}
            self.assertEqual(self.reap()['freed'], {})
            self.assertTrue(all(self.lanes[n]['state'] == 'granted' for n in ('lane1', 'lane3', 'lane4')))
        self.threads = {'a': STOPPED}
        self.ledger['tasks'] = {}
        self.assertEqual(self.reap()['kept']['a'], 'owner worktree unknown')
        self.assertEqual(self.reap()['kept']['b'], 'owner unknown: None')

    def test_unknown_processes_holds_and_stale_grants_free_nothing(self):
        before = json.dumps(self.ledger)
        self.assertEqual(v.reap(self.ledger, self.threads.get, lambda: None)['freed'], {})
        for hold in [dict(kind='TCG all-4 exclusive', threadId='z', grantedAtUtc='T'), 'malformed']:
            self.ledger['tcgHoldHistory'] = [dict(releasedAtUtc='old'), hold]
            self.assertEqual(self.reap()['kept'], {'*': 'exclusive hold active'})
        self.ledger['tcgHoldHistory'] = []
        self.ledger['exclusiveVmQueue'] = [dict(state='done'), dict(state='queued')]
        self.lanes['lane4']['threadId'] = 'other'
        self.lanes['lane1']['kind'] = 'TCG timing'
        self.lanes['lane5'] = dict(state='granted', issue=1)
        report = self.reap()
        self.assertEqual(report['freed'], {})
        self.assertEqual(set(report['kept']), {'a', 'b', 'other', 'lane5'})
        self.lanes['lane4']['threadId'] = 'b'
        del self.lanes['lane1']['kind'], self.ledger['tcgHoldHistory'], self.ledger['exclusiveVmQueue']
        self.lanes['lane5'] = dict(state='free')
        self.assertEqual(json.dumps(self.ledger), before)

    def test_owner_release(self):
        self.assertCountEqual(v.release(self.ledger, 'b', 'PR ready', clock='T'), ['lane3', 'lane4'])
        self.assertEqual(self.lanes['lane4']['reason'], 'PR ready')
        self.assertEqual(self.lanes['lane1']['state'], 'granted')
        self.assertEqual(v.release(self.ledger, 'b'), [])
        for bad in (None, ''):
            with self.assertRaises(ValueError):
                v.release(self.ledger, bad)
        self.ledger['exclusiveVmQueue'] = [dict(threadId='a', state='granted')]
        with self.assertRaises(ValueError):
            v.release(self.ledger, 'a')
        self.assertEqual(self.lanes['lane1']['state'], 'granted')


class T3State(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.path = os.path.join(root.name, 'state.sqlite')

    def database(self, runs, turns=(), schema=True):
        db = sqlite3.connect(self.path)
        if schema:
            db.execute('CREATE TABLE orchestration_v2_projection_threads (thread_id, payload_json, deleted_at)')
            db.execute('CREATE TABLE orchestration_v2_projection_runs (thread_id, ordinal, status)')
            db.execute('CREATE TABLE orchestration_v2_projection_provider_turns (thread_id, status)')
            db.execute('INSERT INTO orchestration_v2_projection_threads VALUES (?,?,NULL)',
                       ('t', json.dumps({'worktreePath': 'W'})))
            db.executemany('INSERT INTO orchestration_v2_projection_runs VALUES (?,?,?)',
                           [('t', i, s) for i, s in enumerate(runs)])
            db.executemany('INSERT INTO orchestration_v2_projection_provider_turns VALUES (?,?)',
                           [('t', s) for s in turns])
        db.commit()
        db.close()
        return v.t3_threads(self.path)('t')

    def test_states(self):
        self.assertEqual(self.database(['failed', 'completed'], ['completed']),
                         dict(state='stopped', outcome='completed', worktree='W'))
        os.remove(self.path)
        self.assertEqual(self.database(['completed', 'failed'])['state'], 'stopped')
        os.remove(self.path)
        self.assertEqual(self.database(['completed'], ['running'])['state'], 'active')
        os.remove(self.path)
        self.assertEqual(self.database(['completed', 'interrupted'])['state'], 'idle')
        os.remove(self.path)
        self.assertEqual(self.database(['completed', 'paused'])['state'], 'unknown')
        os.remove(self.path)
        self.assertEqual(self.database([])['state'], 'unknown')
        self.assertEqual(v.t3_threads(self.path)('missing')['state'], 'unknown')
        os.remove(self.path)
        self.assertEqual(self.database([], schema=False)['state'], 'unknown')
        self.assertEqual(v.t3_threads(self.path + '.absent')('t')['state'], 'unknown')


class Command(unittest.TestCase):
    def test_locked_release_and_busy_lock(self):
        with tempfile.TemporaryDirectory() as root:
            ledger = os.path.join(root, 'ledger.json')
            data = dict(maxVmInstances=2, vmLanes={'lane1': granted(7, 'o'), 'lane2': granted(7, 'o', secondaryOf='lane1')})
            with open(ledger, 'w', encoding='utf-8', newline='\n') as f:
                json.dump(data, f)
            lock = os.path.join(root, 'dispatch.lock')
            with open(lock, 'w') as f:
                f.write('{"owner": "coordinator"}')
            with self.assertRaisesRegex(SystemExit, 'BUSY'):
                v.main(['release', 'o', '--ledger', ledger])
            with open(ledger, encoding='utf-8') as f:
                self.assertEqual(json.load(f), data)
            os.remove(lock)
            with mock.patch('builtins.print'):
                v.main(['release', 'o', '--ledger', ledger, '--reason', 'blocked'])
            with open(ledger, encoding='utf-8') as f:
                lanes = json.load(f)['vmLanes']
            self.assertEqual({lane['state'] for lane in lanes.values()}, {'free'})
            self.assertEqual(sorted(os.listdir(root)), ['ledger.json'])
            with self.assertRaises(SystemExit):
                v.main(['reap', 'o', '--ledger', ledger])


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
