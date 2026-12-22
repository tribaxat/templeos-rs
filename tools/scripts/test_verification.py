"""Exercise final grants, fail-closed scheduling and the real kernel case list without a VM."""
import io
import json
import os
import sqlite3
import sys
import tempfile
import threading
import time
import unittest
from datetime import datetime, timezone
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


NOW = datetime(2026, 12, 17, 18, tzinfo=timezone.utc)


def granted(issue, thread, **extra):
    return dict(state='granted', issue=issue, threadId=thread, requestId=f'r{issue}',
                grantedAtUtc='2026-12-17T06:23:37Z', previousOwner=dict(state='free', reason='older'), **extra)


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
        return v.reap(self.ledger, self.threads.get, lambda: self.procs, clock=NOW)

    def test_stopped_owners_are_freed_with_history(self):
        self.procs = [dict(pid=1, name='qemu-system-x86_64.exe', commandLine=f'-drive file={WT}t3-ccc/target/runs/x'),
                      dict(pid=2, name='python.exe', commandLine='claude_bridge.py --port 1'),
                      dict(pid=3, name='code.exe', commandLine=f'{WT}t3-aaa')]
        report = self.reap()
        self.assertCountEqual(report['freed'], ['lane1', 'lane3', 'lane4'])
        for name in ('lane1', 'lane3', 'lane4'):
            lane = self.lanes[name]
            self.assertEqual((lane['state'], lane['threadId'], lane['releasedAtUtc']), ('free', None, NOW.isoformat()))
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
                     dict(pid=9, name='py.exe', commandLine=f'-I {WT}t3-aaa/tools/scripts/test_kernel.py'),
                     dict(pid=9, name='cargo-clippy.exe', commandLine='clippy -p kernel'),
                     dict(pid=9, name='lld-link.exe', commandLine='/out:kernel.efi'),
                     dict(pid=9, name='bash.exe', commandLine=f'-c "cd {WT}t3-aaa && sh tools/scripts/gen.sh"')]:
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
        # A shell counts only when it names the owner's paths.
        self.procs = [dict(pid=9, name='pwsh.exe', commandLine='-NoProfile'), dict(pid=8, name='cmd.exe')]
        self.assertCountEqual(self.reap()['freed'], ['lane3', 'lane4'])

    def test_fresh_unknown_and_changed_grants_are_kept(self):
        # The coordinator regranted a stopped owner; its resumed run does not exist yet.
        self.lanes['lane1']['grantedAtUtc'] = (NOW - v.GRACE / 2).isoformat()
        for bad in ('yesterday', None, '2026-12-17T06:00:00'):
            self.lanes['lane3']['grantedAtUtc'] = bad
            report = self.reap()
            self.assertEqual(report['freed'], {})
            self.assertEqual(report['kept'], {'a': f'granted less than {v.GRACE} ago', 'b': 'grant time unknown'})
        del self.lanes['lane4']['grantedAtUtc']
        self.lanes['lane1']['grantedAtUtc'] = (NOW - v.GRACE).isoformat()
        self.lanes['lane3']['grantedAtUtc'] = '2026-12-17T06:00:00+00:00'
        self.assertEqual(self.reap()['kept'], {'b': 'grant time unknown'})
        self.lanes['lane1'] = granted(698, 'a')
        self.lanes['lane4'] = granted(624, 'b', secondaryOf='lane3')
        expected = {n: v._identity(lane) for n, lane in self.lanes.items()}
        self.lanes['lane3']['requestId'] = 'regrant'
        report = v.reap(self.ledger, self.threads.get, lambda: [], clock=NOW, expected=expected)
        self.assertEqual((list(report['freed']), report['kept']), (['lane1'], {'b': 'grant changed since the probe'}))

    def test_secondary_paired_with_another_threads_primary_is_stale(self):
        self.lanes['lane4'] = granted(698, 'b', secondaryOf='lane1')
        report = self.reap()
        self.assertEqual(report['freed'], {})
        self.assertEqual(report['kept'], {'a': 'stale secondary grant lane4', 'b': 'stale secondary grant lane4'})
        with self.assertRaisesRegex(ValueError, 'stale'):
            v.release(self.ledger, 'b', processes=list)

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

    def test_owner_awaiting_a_background_task_is_kept(self):
        # 2026-12-22 (#831): the gate ran in another worktree, or the owner waited for a free host.
        self.threads['b'] = dict(STOPPED, awaiting='b1: gate_run.py')
        report = self.reap()
        self.assertEqual(report['kept'], {'b': 'owner waits for background task b1: gate_run.py'})
        self.assertEqual(list(report['freed']), ['lane1'])
        self.assertEqual((self.lanes['lane3']['state'], self.lanes['lane4']['state']), ('granted', 'granted'))
        self.threads['b'] = STOPPED
        self.assertCountEqual(self.reap()['freed'], ['lane3', 'lane4'])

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
        qemu = dict(pid=9, name='qemu-system-x86_64.exe', commandLine=f'{WT}t3-bbb/target/runs/1/disk')
        for procs in (lambda: None, lambda: [qemu]):
            with self.assertRaises(ValueError):
                v.release(self.ledger, 'b', processes=procs)
            self.assertEqual(self.lanes['lane3']['state'], 'granted')
        # The owner's own shell chain names its worktree; another bash doing so still holds the lane.
        me = os.getpid()
        chain = [dict(pid=me, parentPid=70, created=3, name='python.exe', commandLine='verification.py release b'),
                 dict(pid=70, parentPid=60, created=2, name='bash.exe', commandLine=f'-c "cd {WT}t3-bbb && py -I ..."'),
                 dict(pid=60, parentPid=70, created=1, name='pwsh.exe', commandLine=f'-c cd {WT}t3-bbb'),
                 dict(pid=71, parentPid=1, created=4, name='bash.exe', commandLine=f'-c "cd {WT}t3-bbb && cargo test"')]
        with self.assertRaisesRegex(ValueError, 'process 71'):
            v.release(self.ledger, 'b', processes=lambda: chain)
        # A QEMU with relative paths whose ancestor names the owner's worktree is the owner's. (A shell
        # naming it would itself count; node, the agent host here, does not.)
        child = [dict(pid=80, parentPid=81, created=2, name='node.exe', commandLine=f'agent.js --cwd {WT}t3-bbb'),
                 dict(pid=81, parentPid=None, created=1, name='explorer.exe'),
                 dict(pid=82, parentPid=83, created=4, name='qemu-system-x86_64.exe',
                      commandLine='-drive file=target/runs/1/d'),
                 dict(pid=83, parentPid=80, created=3, name='python.exe', commandLine='-I tools/scripts/test_x.py')]
        with self.assertRaisesRegex(ValueError, 'process 82'):
            v.release(self.ledger, 'b', processes=lambda: child)
        # Another owner's unattributed test blocks reap of every lane, but not the owner's own release.
        other = [dict(pid=90, parentPid=91, created=2, name='py.exe', commandLine='-I tools/scripts/test_x.py'),
                 dict(pid=91, parentPid=None, created=1, name='sh.exe', commandLine='-c "py -I tools/scripts/test_x.py"')]
        # An orphan QEMU in b's run directory whose parent PID was reused by a newer process naming another
        # worktree (or whose times are unknown) stays unattributed, so reap keeps the lane.
        for parent_born, born in ((9, 5), (None, 5), (1, None)):
            orphan = [dict(pid=95, parentPid=96, created=born, name='qemu-system-x86_64.exe',
                           commandLine='-drive file=target/runs/7/disk'),
                      dict(pid=96, parentPid=None, created=parent_born, name='node.exe', commandLine=f'{WT}t3-ccc')]
            report = v.reap(json.loads(json.dumps(self.ledger)), self.threads.get, lambda: orphan, clock=NOW)
            self.assertEqual((report['freed'], report['kept']['b']), ({}, 'process 95 qemu-system-x86_64.exe may use the lane'))
        orphan[1]['created'], orphan[0]['created'] = 1, 5  # the real, older parent attributes it elsewhere
        self.assertIn('lane3', v.reap(json.loads(json.dumps(self.ledger)), self.threads.get, lambda: orphan,
                                      clock=NOW)['freed'])
        report = v.reap(self.ledger, self.threads.get, lambda: other, clock=NOW)
        self.assertEqual((report['freed'], report['kept']['b']), ({}, 'process 90 py.exe may use the lane'))
        # The same test under a shell naming another worktree is attributed there, so reap frees b.
        ledger = json.loads(json.dumps(self.ledger))
        moved = [other[0], dict(other[1], commandLine=f'-c "cd {WT}t3-ccc && py -I tools/scripts/test_x.py"')]
        report = v.reap(ledger, self.threads.get, lambda: moved, clock=NOW)
        self.assertIn('lane3', report['freed'])
        released = v.release(self.ledger, 'b', 'PR ready', clock=NOW,
                             processes=lambda: chain[:3] + other + [dict(qemu, commandLine=WT + 't3-aaa')])
        self.assertCountEqual(released, ['lane3', 'lane4'])
        self.assertEqual(self.lanes['lane4']['reason'], 'PR ready')
        self.assertEqual(self.lanes['lane1']['state'], 'granted')
        self.assertEqual(v.release(self.ledger, 'b', processes=lambda: None), [])
        for bad in (None, ''):
            with self.assertRaises(ValueError):
                v.release(self.ledger, bad, processes=list)
        self.ledger['exclusiveVmQueue'] = [dict(threadId='a', state='granted')]
        with self.assertRaises(ValueError):
            v.release(self.ledger, 'a', processes=list)
        self.assertEqual(self.lanes['lane1']['state'], 'granted')


class T3State(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.path = os.path.join(root.name, 'state.sqlite')

    def database(self, runs, turns=(), schema=True, sessions=(), active=None):
        db = sqlite3.connect(self.path)
        if schema:
            db.execute('CREATE TABLE orchestration_v2_projection_threads (thread_id, payload_json, deleted_at)')
            db.execute('CREATE TABLE orchestration_v2_projection_runs (thread_id, ordinal, status)')
            db.execute('CREATE TABLE orchestration_v2_projection_provider_turns (thread_id, status)')
            db.execute('CREATE TABLE orchestration_v2_projection_provider_threads '
                       '(provider_thread_id, thread_id, payload_json)')
            db.executemany('INSERT INTO orchestration_v2_projection_provider_threads VALUES (?,?,?)',
                           [('p', 'other', '{"pendingBackgroundTasks": [{"taskId": "x", "awaited": true}]}')]
                           + [(f'p{i}', 't', json.dumps(s)) for i, s in enumerate(sessions)])
            db.execute('INSERT INTO orchestration_v2_projection_threads VALUES (?,?,NULL)',
                       ('t', json.dumps({'worktreePath': 'W', 'activeProviderThreadId': active})))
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

    def test_awaited_background_task(self):
        stopped = dict(state='stopped', outcome='completed', worktree='W')
        task = dict(taskId='b1', description='gate_run.py', awaited=True)
        unmarked = {k: value for k, value in task.items() if k != 'awaited'}
        for sessions, expected in [
                ([{}, dict(pendingBackgroundTasks=None), dict(pendingBackgroundTasks=[])], stopped),
                ([dict(pendingBackgroundTasks=[unmarked, dict(task, awaited=False)])], stopped),
                ([dict(pendingBackgroundTasks=[]), dict(pendingBackgroundTasks=[unmarked, task])],
                 dict(stopped, awaiting='b1: gate_run.py'))]:
            self.assertEqual(self.database(['completed'], sessions=sessions), expected)
            os.remove(self.path)
        # A task of an earlier provider thread does not count once the thread names its active one.
        sessions = [dict(pendingBackgroundTasks=[task]), {}]
        self.assertEqual(self.database(['completed'], sessions=sessions, active='p1'), stopped)
        os.remove(self.path)
        self.assertEqual(self.database(['completed'], sessions=sessions, active='p0')['awaiting'], 'b1: gate_run.py')
        os.remove(self.path)
        for bad in (['b1'], 7, {}, '', 0):
            self.assertEqual(self.database(['completed'], sessions=[dict(pendingBackgroundTasks=bad)])['state'],
                             'unknown')
            os.remove(self.path)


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
            fakes = dict(threads=lambda t: dict(state='stopped', outcome='failed', worktree=WT + 'o'), processes=list)
            with self.assertRaisesRegex(SystemExit, 'BUSY'):
                v.main(['release', 'o', '--ledger', ledger], **fakes)
            with open(ledger, encoding='utf-8') as f:
                self.assertEqual(json.load(f), data)
            os.remove(lock)
            # Nothing to free (grant inside the grace period): the ledger is not rewritten.
            stat = os.stat(ledger)
            with mock.patch('builtins.print'), mock.patch.object(v, 'GRACE', v.timedelta(days=36500)):
                v.main(['reap', '--ledger', ledger], **fakes)
            self.assertEqual(os.stat(ledger).st_mtime_ns, stat.st_mtime_ns)
            self.assertEqual(sorted(os.listdir(root)), ['ledger.json'])
            # The owner resumed between the probe and the lock: kept, nothing written.
            states = iter([dict(state='stopped', outcome='failed'), dict(state='active', outcome='running')])
            with mock.patch('builtins.print'):
                v.main(['reap', '--ledger', ledger], threads=lambda t: next(states), processes=list)
            self.assertEqual(os.stat(ledger).st_mtime_ns, stat.st_mtime_ns)
            with mock.patch('builtins.print'):
                v.main(['reap', '--ledger', ledger], **fakes)
            with open(ledger, encoding='utf-8') as f:
                self.assertEqual({lane['state'] for lane in json.load(f)['vmLanes'].values()}, {'free'})
            with open(ledger, 'w', encoding='utf-8', newline='\n') as f:
                json.dump(data, f)
            with mock.patch('builtins.print'):
                v.main(['release', 'o', '--ledger', ledger, '--reason', 'blocked'], **fakes)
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


class Pool(unittest.TestCase):
    """verification.boots with fake boots: a slow one, a failing one and a successful control."""
    def setUp(self):
        self.lock = threading.Lock()
        self.live = self.most = 0
        self.started = []

    def boot(self, name, seconds, fail=False):
        def action():
            with self.lock:
                self.started.append(name)
                self.live += 1
                self.most = max(self.most, self.live)
            print(f'{name} line 1')
            time.sleep(seconds)
            print(f'run recorded in target/runs/{name}', file=sys.stderr)
            print(f'{name} line 2')
            with self.lock:
                self.live -= 1
            if fail:
                raise SystemExit(f'{name} check failed')
            return name.upper()
        return name, action

    def run_pool(self, cases, jobs, **opts):
        out = io.StringIO()
        with mock.patch.object(sys, 'stdout', out), mock.patch.object(sys, 'stderr', out):
            try:
                return v.boots(cases, jobs, **opts), out.getvalue()
            except BaseException as error:
                error.output = out.getvalue()
                raise
            finally:
                self.assertIs(sys.stdout, out)
                self.assertIs(sys.stderr, out)

    def test_two_jobs_order_results_and_output(self):
        cases = [self.boot('slow', 0.3), self.boot('a', 0.05), self.boot('b', 0.05), self.boot('c', 0)]
        results, out = self.run_pool(cases, 2)
        self.assertEqual(results, ['SLOW', 'A', 'B', 'C'])
        self.assertEqual(self.most, 2)
        lines = [line for line in out.splitlines() if ' done in ' not in line]
        self.assertEqual(lines, [f'{n} line {k}' if k else f'run recorded in target/runs/{n}'
                                 for n in ('slow', 'a', 'b', 'c') for k in (1, 0, 2)])
        self.assertEqual([line.split(':')[0] for line in out.splitlines() if ' done in ' in line],
                         ['slow', 'a', 'b', 'c'])

    def test_one_job_keeps_sequence(self):
        results, out = self.run_pool([self.boot('a', 0.05), self.boot('b', 0)], 1)
        self.assertEqual((results, self.most, self.started), (['A', 'B'], 1, ['a', 'b']))

    def test_failure_drains_reports_its_runs_and_starts_nothing_more(self):
        cases = [self.boot('slow', 0.3), self.boot('bad', 0.05, fail=True), self.boot('late', 0)]
        with self.assertRaisesRegex(SystemExit, 'bad check failed') as caught:
            self.run_pool(cases, 2)
        self.assertEqual(self.started, ['slow', 'bad'])
        self.assertEqual(self.live, 0)
        out = caught.exception.output
        self.assertIn('slow line 2', out)   # the running case finished
        self.assertIn('FAILED case bad: bad check failed; run directory: target/runs/bad', out)
        self.assertLess(out.index('slow line 2'), out.index('bad line 1'))

    def test_a_follower_waits_for_its_disk_and_the_next_ready_case_runs_first(self):
        cases = [self.boot('chain', 0.2), (*self.boot('fork', 0), 'chain'), self.boot('free', 0.05)]
        results, out = self.run_pool(cases, 2)
        self.assertEqual((results, self.started), (['CHAIN', 'FORK', 'FREE'], ['chain', 'free', 'fork']))
        self.assertLess(out.index('chain line 2'), out.index('fork line 1'))
        self.started.clear()
        self.run_pool(cases, 1)
        self.assertEqual(self.started, ['chain', 'fork', 'free'])

    def test_a_follower_of_a_failed_case_never_starts(self):
        cases = [self.boot('bad', 0, fail=True), (*self.boot('fork', 0), 'bad'), self.boot('slow', 0.1)]
        with self.assertRaisesRegex(SystemExit, 'bad check failed'):
            self.run_pool(cases, 2)
        self.assertNotIn('fork', self.started)

    def test_every_finished_case_and_failure_is_reported_past_a_case_that_never_started(self):
        cases = [self.boot('bad', 0.05, fail=True), (*self.boot('fork', 0), 'bad'),
                 self.boot('slow', 0.2, fail=True)]
        with self.assertRaisesRegex(SystemExit, 'bad check failed') as caught:
            self.run_pool(cases, 2)
        out = caught.exception.output
        for line in ('bad line 2', 'slow line 2', 'FAILED case bad: bad check failed; run directory: target/runs/bad',
                     'FAILED case slow: slow check failed; run directory: target/runs/slow'):
            self.assertIn(line, out)
        self.assertNotIn('fork', self.started)

    def test_the_failing_boots_directory_is_named(self):
        def boots():
            print('run recorded in target/runs/first', file=sys.stderr)
            print('run failed at keys; recorded in target/runs/second', file=sys.stderr)
            raise SystemExit('keys')
        with self.assertRaises(SystemExit) as caught:
            self.run_pool([('two', boots)], 1)
        self.assertIn('FAILED case two: keys; run directory: target/runs/second\n', caught.exception.output)

    def test_case_names_are_unique(self):
        with self.assertRaisesRegex(ValueError, 'unique'):
            self.run_pool([self.boot('a', 0), self.boot('a', 0)], 2)
        self.assertEqual(self.started, [])

    def test_a_follower_must_follow_an_earlier_case(self):
        for cases in ([(*self.boot('fork', 0), 'later'), self.boot('later', 0)], [(*self.boot('self', 0), 'self')]):
            with self.assertRaisesRegex(ValueError, 'not an earlier case'):
                self.run_pool(cases, 2)
        self.assertEqual(self.started, [])

    def test_one_job_failure_stops_the_sequence(self):
        with self.assertRaises(SystemExit):
            self.run_pool([self.boot('bad', 0, fail=True), self.boot('next', 0)], 1)
        self.assertEqual(self.started, ['bad'])

    def test_interrupt_stops_running_boots(self):
        halt = threading.Event()

        def waiting():
            self.started.append('waiting')
            if not halt.wait(5):
                raise AssertionError('not stopped')
            raise KeyboardInterrupt('stopped by the boot pool')

        real = v.wait
        calls = iter([KeyboardInterrupt()])

        def interrupted(*args, **kw):
            error = next(calls, None)
            if error:
                raise error
            return real(*args, **kw)

        with mock.patch.object(v, 'wait', interrupted), self.assertRaises(KeyboardInterrupt):
            self.run_pool([('waiting', waiting), self.boot('never', 0)], 1, stop=halt.set)
        self.assertTrue(halt.is_set())
        self.assertEqual(self.started, ['waiting'])


if __name__ == '__main__':
    unittest.main()
