"""Classify fixture fleets and check that each quota, stall and orphan event is reported until acknowledged (FA3)."""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import checkpoint
import fleet_watch as fw
from test_rollover import T3

NOW = datetime(2026, 12, 17, 12, 0, tzinfo=timezone.utc)
COORD = 'mcp:launch:coord'
OWNER = 'thread:delegated-task:owner'
RESET = '2026-12-23T15:05:00.000Z'


class Watch(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.t3 = T3(self.root / 'state.sqlite')
        self.ledger = self.root / 'ledger.json'
        self.procs = []
        self.save(fleetProfile={'set': 'codex'}, coordinatorThreadId=COORD, scheduledTaskId='sched-1',
                  vmLanes={'lane1': {'state': 'granted', 'threadId': OWNER, 'runDir': 'C:/w/owner/target/run1'},
                           'lane2': {'state': 'free'}})
        self.t3.thread(COORD)
        self.t3.thread(OWNER, parent=COORD, worktree='C:/w/owner')

    def tearDown(self):
        self.t3.db.close()
        self.tmp.cleanup()

    def save(self, **data):
        self.ledger.write_text(json.dumps(data), encoding='utf-8')

    def update(self, **data):
        self.save(**{**json.loads(self.ledger.read_text(encoding='utf-8')), **data})

    def main(self, *argv, clock=NOW, procs='default'):
        out = io.StringIO()
        processes = (lambda: self.procs) if procs == 'default' else (lambda: procs)
        with contextlib.redirect_stdout(out):
            self.assertEqual(fw.main(['--ledger', str(self.ledger), '--database', str(self.t3.path),
                                      '--checkpoints', str(self.root / 'cp'), *argv], processes, clock), 0)
        return json.loads(out.getvalue())

    def watch(self, *extra, clock=NOW, procs='default', ack=True):
        """One watchdog run; by default the caller then acknowledges every event it printed."""
        result = self.main(*extra, clock=clock, procs=procs)
        if ack and result.get('events') and '--dry-run' not in extra:
            self.main('--ack', *[e['key'] for e in result['events']])
        return result

    def kinds(self, result):
        return sorted(e['kind'] for e in result['events'])

    def quota_stop(self, instance='codex', reset=RESET, at='2026-12-17T11:50:00.000Z'):
        self.t3.run(COORD, 1, 'c1', status='failed', at=at, instance=instance, limit=reset)
        self.t3.run(OWNER, 1, 'o1', status='failed', at=at, instance=instance, limit=reset)

    def test_quota_stop_alerts_once_and_offers_the_other_set(self):
        self.quota_stop()
        first = self.watch()
        self.assertEqual(first['threads'][COORD]['class'], 'quota')
        self.assertEqual(first['exhausted'], {'codex': RESET})
        [event] = first['events']
        self.assertEqual((event['kind'], event['pauseSchedule'], event['offer']), ('quota', 'sched-1', '/fleet set claude'))
        self.assertEqual(event['threads'], sorted([COORD, OWNER]))
        self.assertIn(RESET, event['message'])
        for _ in range(2):
            self.assertEqual(self.watch()['events'], [])

    def test_unacknowledged_event_repeats_after_a_crash(self):
        self.quota_stop()
        first = self.watch(ack=False)  # the caller died before acting
        again = self.watch(ack=False)
        self.assertEqual(again['events'], first['events'])
        self.main('--ack', first['events'][0]['key'])
        self.assertEqual(self.watch()['events'], [])

    def test_both_providers_exhausted_offers_no_switch(self):
        self.t3.thread('other')
        self.t3.run('other', 1, 'x', status='failed', at='2026-12-17T11:00:00.000Z', instance='claudeAgent',
                    limit='2026-12-18T00:00:00.000Z')
        self.quota_stop()
        [event] = self.watch()['events']
        self.assertIsNone(event['offer'])
        self.assertIn('No switch is offered', event['message'])

    def test_reset_passing_first_resumes_the_schedule(self):
        self.quota_stop()
        self.watch()
        later = self.watch(clock=datetime(2026, 12, 23, 16, 0, tzinfo=timezone.utc))
        self.assertEqual(self.kinds(later), ['resume', 'stuck'])  # the owner owes a report; the coordinator waits
        resume = next(e for e in later['events'] if e['kind'] == 'resume')
        self.assertEqual(resume['resumeSchedule'], 'sched-1')
        self.assertEqual(self.watch(clock=datetime(2026, 12, 23, 16, 5, tzinfo=timezone.utc))['events'], [])
        # No tick within one stall bound of the resume: now the coordinator itself is stuck, and the user is told.
        late = self.watch(clock=datetime(2026, 12, 23, 17, 0, tzinfo=timezone.utc))['events']
        self.assertEqual([(e['kind'], e['thread'], e['notify']) for e in late], [('stuck', COORD, 'user')])

    def test_missing_reset_time_stays_quota(self):
        self.quota_stop(reset=None)
        self.assertEqual(self.watch()['threads'][COORD]['class'], 'quota')

    def test_fleet_switch_stays_paused_until_the_coordinator_moved(self):
        self.quota_stop()
        self.watch()
        self.update(fleetProfile={'set': 'claude'})
        result = self.watch()
        self.assertEqual(self.kinds(result), ['switch', 'switch'])  # no resume while the coordinator is on codex
        moves = {e['thread']: e for e in result['events']}
        self.assertEqual((moves[COORD]['actor'], moves[OWNER]['actor']), ('watchdog', 'coordinator'))
        self.assertIn(f'rollover.py plan "{OWNER}" implementer', moves[OWNER]['command'])
        self.assertEqual(self.watch()['events'], [])
        self.t3.run(COORD, 2, 'c2', status='running', at='2026-12-17T11:58:00.000Z')
        self.assertEqual(self.watch()['events'], [])  # started is not proven
        self.t3.db.execute("UPDATE orchestration_v2_projection_runs SET status='failed' WHERE run_id='run:mcp:launch:coord:2'")
        self.t3.db.commit()
        self.assertEqual(self.watch()['events'], [])  # a failed fresh run keeps the schedule paused
        self.t3.run(COORD, 3, 'c3', at='2026-12-17T11:59:00.000Z')  # the fresh claude session completed
        self.assertEqual(self.kinds(self.watch()), ['resume'])

    def test_new_reset_time_keeps_the_schedule_paused(self):
        self.quota_stop()
        self.watch()
        self.t3.run(COORD, 2, 'c2', status='failed', at='2026-12-17T11:55:00.000Z', instance='codex',
                    limit='2026-12-24T09:00:00.000Z')
        result = self.watch()
        self.assertEqual(self.kinds(result), ['quota'])
        self.assertIn('2026-12-24T09:00', result['events'][0]['key'])

    def test_owner_quota_alerts_while_the_coordinator_runs(self):
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z', instance='codex')
        self.t3.run(OWNER, 1, 'o1', status='failed', at='2026-12-17T11:00:00.000Z', instance='codex', limit=RESET)
        [event] = self.watch()['events']
        self.assertEqual((event['kind'], event['thread'], event['lane']), ('thread-quota', OWNER, 'lane1'))
        self.assertEqual(self.watch()['events'], [])

    def test_stuck_owner_once_per_episode(self):
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        self.t3.run(OWNER, 1, 'o1', at='2026-12-17T10:00:00.000Z')
        result = self.watch()
        self.assertEqual(result['threads'][OWNER]['class'], 'stuck')
        [event] = result['events']
        self.assertEqual((event['kind'], event['thread']), ('stuck', OWNER))
        self.assertIn('checkpoint.py read', event['message'])
        self.assertEqual(self.watch()['events'], [])
        self.t3.run(OWNER, 2, 'o1', at='2026-12-17T10:30:00.000Z')
        self.assertEqual(self.kinds(self.watch()), ['stuck'])

    def test_cleared_unacknowledged_stall_is_dropped(self):
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        self.t3.run(OWNER, 1, 'o1', at='2026-12-17T10:00:00.000Z')
        self.assertEqual(self.kinds(self.watch(ack=False)), ['stuck'])
        self.t3.run(OWNER, 2, 'o1', status='running', at='2026-12-17T11:59:00.000Z')
        self.assertEqual(self.watch(ack=False)['events'], [])

    def test_slow_gate_is_never_stuck(self):
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        self.t3.run(OWNER, 1, 'o1', at='2026-12-17T08:00:00.000Z')
        self.procs = [{'pid': 10, 'parentPid': 1, 'name': 'qemu-system-x86_64.exe', 'created': 5,
                       'commandLine': 'qemu-system-x86_64 -drive file=C:\\w\\owner\\target\\run1\\disk.img'}]
        result = self.watch()
        self.assertEqual(result['threads'][OWNER]['class'], 'slow-gate')
        self.assertEqual(result['events'], [])
        self.assertEqual(self.watch(procs=None)['threads'][OWNER]['class'], 'unknown')

    def test_idle_finished_owner_without_lane_is_ok(self):
        self.update(vmLanes={'lane1': {'state': 'free'}})
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        self.t3.run(OWNER, 1, 'o1', at='2026-12-17T06:00:00.000Z')
        result = self.watch()
        self.assertEqual(result['threads'][OWNER]['class'], 'ok')
        self.assertEqual(result['events'], [])

    def test_old_checkpoints_and_archived_threads_leave_the_fleet(self):
        self.update(vmLanes={'lane1': {'state': 'free'}})
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        old = 'thread:delegated-task:finished'
        self.t3.thread(old, parent=COORD)
        self.t3.run(old, 1, 'f', status='failed', at='2026-12-10T10:00:00.000Z')
        checkpoint.write(self.root / 'cp', 'implementer', old, {'next': 'merged'})
        self.t3.run(OWNER, 1, 'o1', status='failed', at='2026-12-17T10:00:00.000Z')
        self.t3.db.execute("UPDATE orchestration_v2_projection_threads SET archived_at='x' WHERE thread_id=?", (OWNER,))
        self.t3.db.commit()
        result = self.watch()
        self.assertEqual(set(result['threads']), {COORD})
        self.assertEqual(result['events'], [])

    def test_orphan_reported_once(self):
        stray = 'thread:delegated-task:stray'
        self.t3.thread(stray, parent='mcp:launch:old-coordinator')
        self.t3.run(stray, 1, 's', status='running')
        self.t3.run(COORD, 1, 'c1', at='2026-12-17T11:55:00.000Z')
        self.t3.run(OWNER, 1, 'o1', status='running')
        self.update(vmLanes={'lane1': {'state': 'granted', 'threadId': stray}})
        [event] = self.watch()['events']
        self.assertEqual((event['kind'], event['parent']), ('orphan', 'mcp:launch:old-coordinator'))
        self.assertEqual(self.watch()['events'], [])

    def test_dry_run_records_nothing_and_busy_lock_reports_nothing(self):
        self.quota_stop()
        self.assertEqual(self.kinds(self.watch('--dry-run')), ['quota'])
        self.assertNotIn('fleetWatch', json.loads(self.ledger.read_text(encoding='utf-8')))
        (self.root / 'dispatch.lock').write_text('{}', encoding='utf-8')
        busy = self.watch()
        self.assertEqual((busy['status'], busy['events']), ('busy', []))
        (self.root / 'dispatch.lock').unlink()
        self.assertEqual(self.kinds(self.watch()), ['quota'])

    def test_bad_ledger_is_an_error_not_busy(self):
        self.update(fleetProfile={'set': 'bogus'})
        with self.assertRaises(SystemExit) as caught, contextlib.redirect_stdout(io.StringIO()):
            fw.main(['--ledger', str(self.ledger), '--database', str(self.t3.path)], lambda: [], NOW)
        self.assertIn('fleetProfile is invalid', str(caught.exception))

    def test_schema_drift_is_unknown(self):
        self.t3.db.execute('DROP TABLE orchestration_v2_projection_turn_items')
        self.t3.db.commit()
        self.t3.db.execute("INSERT INTO orchestration_v2_projection_runs VALUES ('r','mcp:launch:coord',1,'c','failed',"
                           "'2026-12-17T11:00:00.000Z',NULL,'{}','codex')")
        self.t3.db.commit()
        result = self.watch()
        self.assertEqual((result['status'], result['events']), ('unknown', []))


if __name__ == '__main__':
    unittest.main()
