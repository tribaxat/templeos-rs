"""Verify fresh-session rollovers against fixture T3 databases (FA2, issue #720)."""
import contextlib
import io
import json
import os
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import checkpoint
import rollover

CLAUDE = {'providerInstanceId': 'claudeAgent', 'model': 'claude-sonnet-5-5', 'options': {'effort': 'medium'}}


class T3:
    """A minimal T3 state database with the projection columns the fleet scripts read."""
    SCHEMA = """
    CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT PRIMARY KEY, title TEXT, archived_at TEXT,
        deleted_at TEXT, payload_json TEXT NOT NULL);
    CREATE TABLE orchestration_v2_projection_runs (run_id TEXT PRIMARY KEY, thread_id TEXT, ordinal INTEGER,
        provider_thread_id TEXT, status TEXT, requested_at TEXT, completed_at TEXT, payload_json TEXT,
        provider_instance_id TEXT);
    CREATE TABLE orchestration_v2_projection_provider_threads (provider_thread_id TEXT PRIMARY KEY, thread_id TEXT,
        first_run_ordinal INTEGER, payload_json TEXT);
    CREATE TABLE orchestration_v2_projection_provider_turns (provider_turn_id TEXT PRIMARY KEY, thread_id TEXT,
        provider_thread_id TEXT, ordinal INTEGER, status TEXT, payload_json TEXT);
    CREATE TABLE orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY, thread_id TEXT, run_id TEXT,
        created_at TEXT, payload_json TEXT);
    CREATE TABLE orchestration_v2_projection_context_handoffs (context_handoff_id TEXT PRIMARY KEY, thread_id TEXT,
        target_run_id TEXT, to_provider_thread_id TEXT, strategy TEXT, payload_json TEXT);
    CREATE TABLE orchestration_v2_projection_turn_items (turn_item_id TEXT PRIMARY KEY, thread_id TEXT, run_id TEXT,
        type TEXT, payload_json TEXT);
    """

    def __init__(self, path):
        self.path = path
        self.db = sqlite3.connect(path)
        self.db.executescript(self.SCHEMA)
        self.n = 0

    def thread(self, thread, parent=None, worktree=None, title='owner'):
        payload = {'id': thread, 'worktreePath': worktree, 'lineage': {'parentThreadId': parent} if parent else None}
        self.db.execute('INSERT INTO orchestration_v2_projection_threads VALUES (?,?,?,?,?)',
                        (thread, title, None, None, json.dumps(payload)))

    def run(self, thread, ordinal, session, status='completed', at='2026-12-17T10:00:00.000Z', done=None,
            instance='claudeAgent', model='claude-sonnet-5-5', used=None, request=None, fresh=False, handoff=None,
            limit=False):
        run_id = f'run:{thread}:{ordinal}'
        self.db.execute('INSERT INTO orchestration_v2_projection_runs VALUES (?,?,?,?,?,?,?,?,?)',
                        (run_id, thread, ordinal, session, status, at, done or (None if status == 'running' else at),
                         json.dumps({'modelSelection': {'instanceId': instance, 'model': model}}), instance))
        if fresh:
            self.db.execute('INSERT INTO orchestration_v2_projection_provider_threads VALUES (?,?,?,?)',
                            (session, thread, ordinal, '{}'))
        if used is not None:
            self.n += 1
            self.db.execute('INSERT INTO orchestration_v2_projection_provider_turns VALUES (?,?,?,?,?,?)',
                            (f'turn{self.n}', thread, session, ordinal, 'completed',
                             json.dumps({'tokenUsage': {'usedTokens': used}})))
        if request:
            self.db.execute('INSERT INTO orchestration_v2_projection_messages VALUES (?,?,?,?,?)',
                            (f'message:mcp:x:thread-send:{request}', thread, run_id, at, '{}'))
        if handoff:
            self.db.execute('INSERT INTO orchestration_v2_projection_context_handoffs VALUES (?,?,?,?,?,?)',
                            (f'h{ordinal}', thread, run_id, session, handoff, '{}'))
        if limit is not False:
            self.n += 1
            self.db.execute('INSERT INTO orchestration_v2_projection_turn_items VALUES (?,?,?,?,?)',
                            (f'item{self.n}', thread, run_id, 'error', json.dumps(
                                {'failure': {'class': 'usage_limit', 'message': 'limit', 'resetAt': limit}})))
        self.db.commit()
        return run_id


class Verify(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.t3 = T3(self.root / 'state.sqlite')
        self.t3.thread('t')
        self.t3.run('t', 1, 'old', instance='codex', model='gpt', fresh=True, used=90_000)
        self.t3.run('t', 2, 'old', instance='codex', model='gpt', used=400_000)

    def tearDown(self):
        self.t3.db.close()
        self.tmp.cleanup()

    def check(self, request='r1', since=None):
        return rollover.verify(self.t3.path, 't', CLAUDE, None if since else request, since)

    def test_real_fresh_session_passes(self):
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=140_000)
        result = self.check()
        self.assertEqual(result['status'], 'pass', result)
        self.assertEqual((result['usedTokens'], result['previousUsedTokens']), (140_000, 400_000))
        self.assertEqual(self.check(since='2026-12-17T09:00:00.000Z')['status'], 'fail')  # since finds run 1
        self.assertEqual(rollover.EXIT['pass'], 0)

    def test_model_only_switch_fails(self):
        # The thread's model changed but the run continued the old provider session.
        self.t3.run('t', 3, 'old', request='r1', used=401_000)
        self.assertIn('model-only switch', self.check()['reason'])
        self.assertEqual(self.check()['status'], 'fail')

    def test_carried_context_fails(self):
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=300_000, handoff='full_thread_summary')
        result = self.check()
        self.assertEqual(result['status'], 'fail')
        self.assertIn('full_thread_summary', result['reason'])

    def test_wrong_provider_or_model_fails(self):
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=100_000, instance='codex', model='gpt')
        self.assertIn('runs codex gpt', self.check()['reason'])

    def test_long_first_turn_still_passes(self):
        # A turn's only sample is taken at the end of its run, so a busy fresh session can read above the old one.
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=854_000)
        result = self.check()
        self.assertEqual(result['status'], 'pass', result)
        self.assertEqual(result['usedTokens'], 854_000)

    def test_failed_send_fails_so_plan_sends_again(self):
        for status in ('failed', 'cancelled', 'interrupted'):
            self.t3.db.execute('DELETE FROM orchestration_v2_projection_runs WHERE ordinal=3')
            self.t3.db.execute('DELETE FROM orchestration_v2_projection_messages')
            self.t3.run('t', 3, f'new-{status}', status=status, request='r1', fresh=True)
            result = self.check()
            self.assertEqual(result['status'], 'fail', status)
            self.assertIn('run plan again', result['reason'])

    def test_previous_session_sample_skips_failed_one_run_sessions(self):
        self.t3.run('t', 3, 'stub', status='failed', fresh=True)  # a failed run's own session, no sample
        self.t3.run('t', 4, 'new', request='r1', fresh=True, used=120_000)
        result = self.check()
        self.assertEqual((result['status'], result['previousUsedTokens']), ('pass', 400_000))

    def test_pending_states(self):
        self.assertEqual(self.check()['status'], 'pending')  # send not recorded
        self.t3.run('t', 3, None, status='running', request='r1')
        self.assertEqual(self.check()['reason'], 'run 3 running without a provider session')
        self.assertEqual(self.check()['status'], 'pending')

    def test_new_session_without_sample(self):
        self.t3.run('t', 3, 'new', status='running', request='r1', fresh=True)
        self.assertEqual(self.check()['status'], 'pending')
        self.t3.db.execute("UPDATE orchestration_v2_projection_runs SET status='completed' WHERE ordinal=3")
        self.t3.db.commit()
        result = self.check()
        self.assertEqual((result['status'], result['usedTokens']), ('pass', None))  # samples only inform

    def test_previous_sample_missing_still_passes(self):
        self.t3.db.execute('DELETE FROM orchestration_v2_projection_provider_turns')
        self.t3.db.commit()
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=100_000)
        result = self.check()
        self.assertEqual((result['status'], result['previousUsedTokens']), ('pass', None))

    def test_duplicate_send_uses_first_run(self):
        self.t3.run('t', 3, 'new', request='r1', fresh=True, used=100_000)
        self.t3.db.execute('INSERT INTO orchestration_v2_projection_messages VALUES (?,?,?,?,?)',
                           ('message:mcp:y:thread-send:r1', 't', 'run:t:9', '2026-12-17T11:00:00.000Z', '{}'))
        self.t3.db.commit()
        self.assertEqual(self.check()['status'], 'pass')

    def test_unreadable_or_changed_schema_is_unknown(self):
        self.t3.db.execute('DROP TABLE orchestration_v2_projection_context_handoffs')
        self.t3.db.commit()
        self.t3.db.execute("INSERT INTO orchestration_v2_projection_runs VALUES ('run:t:3','t',3,'new','completed',"
                           "'2026-12-17T10:00:00.000Z',NULL,'{}','claudeAgent')")
        self.t3.db.execute("INSERT INTO orchestration_v2_projection_provider_threads VALUES ('new','t',3,'{}')")
        self.t3.db.execute("INSERT INTO orchestration_v2_projection_messages VALUES "
                           "('message:mcp:x:thread-send:r1','t','run:t:3','x','{}')")
        self.t3.db.commit()
        self.assertEqual(self.check()['status'], 'unknown')
        self.assertEqual(rollover.verify(self.root / 'missing' / 'db', 't', CLAUDE, 'r1')['status'], 'unknown')


class Plan(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.t3 = T3(self.root / 'state.sqlite')
        self.thread = 'thread:delegated-task:command%3Amcp%3Aabc'
        self.t3.thread(self.thread)
        self.checkpoints = self.root / 'checkpoints'

    def tearDown(self):
        self.t3.db.close()
        self.tmp.cleanup()

    def test_refuses_active_turn_and_missing_checkpoint(self):
        self.t3.run(self.thread, 1, 's', status='running')
        self.assertIn('wait until no turn is active',
                      rollover.plan(self.t3.path, self.thread, 'implementer', CLAUDE, self.checkpoints)['reason'])
        self.t3.db.execute("UPDATE orchestration_v2_projection_runs SET status='failed'")
        self.t3.db.commit()
        result = rollover.plan(self.t3.path, self.thread, 'implementer', CLAUDE, self.checkpoints)
        self.assertEqual(result['status'], 'refused')
        self.assertIn('write its checkpoint first', result['reason'])

    def test_ordered_calls_with_stable_request_id(self):
        self.t3.run(self.thread, 7, 's', status='failed')
        checkpoint.write(self.checkpoints, 'implementer', self.thread, {'next': 'rerun the focused gate'})
        first = rollover.plan(self.t3.path, self.thread, 'implementer', CLAUDE, self.checkpoints)
        self.assertEqual(first['status'], 'ready')
        tools = [c.get('tool') or 'verify' for c in first['calls']]
        self.assertEqual(tools, ['t3_thread_configure', 't3_thread_send', 'verify'])
        configure, send, verify = first['calls']
        self.assertEqual(configure['args']['modelSelection'],
                         {'instanceId': 'claudeAgent', 'model': 'claude-sonnet-5-5', 'options': {'effort': 'medium'}})
        self.assertTrue(send['args']['freshContext'])
        self.assertEqual(send['args']['mode'], 'queue')
        self.assertIn('checkpoint.py read', send['args']['message'])
        self.assertIn(send['args']['clientRequestId'], verify['command'])
        again = rollover.plan(self.t3.path, self.thread, 'implementer', CLAUDE, self.checkpoints)
        self.assertEqual(again['calls'][1]['args']['clientRequestId'], send['args']['clientRequestId'])
        self.t3.run(self.thread, 8, 's', status='completed')
        later = rollover.plan(self.t3.path, self.thread, 'implementer', CLAUDE, self.checkpoints)
        self.assertNotEqual(later['calls'][1]['args']['clientRequestId'], send['args']['clientRequestId'])

    def test_cli_exit_codes(self):
        ledger = self.root / 'ledger.json'
        ledger.write_text(json.dumps({'fleetProfile': {'set': 'claude'}}), encoding='utf-8')
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = rollover.main(['verify', self.thread, 'reviewer', '--request-id', 'nope', '--ledger', str(ledger),
                                  '--database', str(self.t3.path)])
        self.assertEqual(code, 2)
        self.assertEqual(json.loads(out.getvalue())['expected']['model'], 'claude-sonnet-5-5')
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            rollover.main(['verify', self.thread, 'reviewer', '--since', '2026-12-17T10:00:00', '--ledger', str(ledger)])


if __name__ == '__main__':
    unittest.main()
