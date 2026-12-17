"""Host tests for checkpoint.py: atomic writes, validation, --verify and the rollover reading."""
import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import checkpoint as cp


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], check=True, capture_output=True,
                          text=True).stdout.strip()


class Checkpoints(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='tos-checkpoint-')
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dir = self.root / 'checkpoints'
        self.repo = self.root / 'wt'
        self.repo.mkdir()
        git(self.repo, 'init', '-q', '-b', 'fa1-fixture')
        git(self.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q',
            '--allow-empty', '-m', 'one')
        self.head = git(self.repo, 'rev-parse', 'HEAD')
        self.fields = {
            'issue': 710, 'worktree': str(self.repo), 'branch': 'fa1-fixture', 'head': self.head,
            'pr': 714, 'prHead': self.head, 'lane': None, 'cargo': None, 'review': 'requested',
            'gates': [{'command': 'py -I tools/scripts/test_checkpoint.py', 'inputsHead': self.head,
                       'result': 'pass', 'log': 'target/logs/checkpoint.txt'}],
            'next': 'wait for the independent review, then run check_docs.py'}

    def run_main(self, *argv, stdin=None):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), \
                mock.patch('sys.stdin', io.StringIO(stdin or '')):
            code = cp.main(['--dir', str(self.dir), *argv])
        return code, out.getvalue(), err.getvalue()

    def test_default_dir_is_next_to_the_ledger(self):
        self.assertEqual(cp.DIR.parent.name, 'templeos-rs')
        self.assertNotEqual(self.dir, cp.DIR)

    def test_fresh_session_reads_a_fixture_path_alone(self):
        path = cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        code, out, _ = self.run_main('read', str(path), '--verify')
        self.assertEqual(code, 0, out)
        for text in ('branch: fa1-fixture', f'head: {self.head}',
                     'gate: py -I tools/scripts/test_checkpoint.py -> pass',
                     'next: wait for the independent review', 'verified'):
            self.assertIn(text, out)

    def test_write_from_stdin_and_read_by_thread(self):
        code, out, err = self.run_main('write', 'reviewer', 'rev-2', '--json', '-',
                                       stdin=json.dumps(self.fields))
        self.assertEqual(code, 0, err)
        self.assertEqual(Path(out.strip()), self.dir / 'rev-2.json')
        code, out, _ = self.run_main('read', 'rev-2', '--raw')
        record = json.loads(out)
        self.assertEqual((record['schema'], record['role'], record['issue']), (1, 'reviewer', 710))
        self.assertTrue(record['updatedAtUtc'].endswith('+00:00'))

    def test_crash_mid_write_keeps_the_old_file(self):
        path = cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        before = path.read_bytes()
        with mock.patch('os.replace', side_effect=OSError('power cut')):
            with self.assertRaises(OSError):
                cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, next='other'))
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual([p.name for p in self.dir.iterdir()], ['owner-1.json'])

    def test_stale_head_after_a_later_commit(self):
        cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        git(self.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q',
            '--allow-empty', '-m', 'two')
        code, out, _ = self.run_main('read', 'owner-1', '--verify')
        self.assertEqual(code, 1)
        self.assertIn(f'MISMATCH: head: recorded {self.head}', out)

    def test_other_branch_is_reported(self):
        cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, branch='main'))
        code, out, _ = self.run_main('read', 'owner-1', '--verify')
        self.assertEqual(code, 1)
        self.assertIn('MISMATCH: branch: recorded main, worktree fa1-fixture', out)

    def test_missing_worktree(self):
        cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, worktree=str(self.root / 'gone')))
        code, out, _ = self.run_main('read', 'owner-1', '--verify')
        self.assertEqual(code, 1)
        self.assertIn('is missing', out)

    def test_malformed_oversized_and_unknown_schema_files(self):
        self.dir.mkdir()
        cases = {'bad': ('{"schema": 1,', 'not valid JSON'),
                 'big': (' ' * (cp.MAX_BYTES + 1), 'the limit is'),
                 'new': (json.dumps({'schema': 2, 'role': 'reviewer', 'thread': 'new',
                                     'updatedAtUtc': 'x', 'next': 'y'}), 'unknown schema version 2'),
                 'odd': (json.dumps({'schema': 1, 'role': 'reviewer', 'thread': 'odd',
                                     'updatedAtUtc': 'x', 'next': 'y', 'extra': 1}), "unknown field 'extra'")}
        for name, (text, message) in cases.items():
            (self.dir / f'{name}.json').write_text(text, encoding='utf-8')
            code, out, err = self.run_main('read', name)
            self.assertEqual(code, 2, name)
            self.assertIn(message, err, name)
            self.assertEqual(out, '', name)
        self.assertIn('no checkpoint', self.run_main('read', 'absent')[2])

    def test_invalid_input_is_refused_and_nothing_written(self):
        bad = [dict(self.fields, next=''), dict(self.fields, issue='710'), dict(self.fields, issue=True),
               dict(self.fields, head='HEAD'), dict(self.fields, gates=[{'command': 'x'}]),
               dict(self.fields, role='coordinator'), dict(self.fields, surprise=1),
               dict(self.fields, next='x' * cp.MAX_BYTES), ['not', 'an', 'object']]
        for fields in bad:
            with self.assertRaises(cp.CheckpointError, msg=repr(fields)[:80]):
                cp.write(self.dir, 'implementer', 'owner-1', fields)
        for thread in ('', ' owner', 'a\nb', 'x' * (cp.MAX_THREAD + 1)):
            with self.assertRaises(cp.CheckpointError, msg=thread):
                cp.write(self.dir, 'implementer', thread, self.fields)
        self.assertFalse(self.dir.exists() and any(self.dir.iterdir()))
        code, _, err = self.run_main('write', 'implementer', 'owner-1', '--json', '-', stdin='{')
        self.assertEqual(code, 2)
        self.assertIn('input is not valid UTF-8 JSON', err)

    def test_t3_and_path_like_ids_stay_in_the_directory(self):
        ids = ['mcp:launch:75026e60a7ead1c9', 'thread:delegated-task:command%3Amcp%3A8be5%3Adelegate-task%3Ax-1',
               '../ledger', 'a/b', '.hidden', 'con', 'x' * 129]
        stems = set()
        for thread in ids:
            target = cp.write(self.dir, 'implementer', thread, self.fields)
            self.assertEqual(target.parent, self.dir)
            self.assertRegex(target.name, r'^[A-Za-z0-9][A-Za-z0-9._-]*\.json$')
            self.assertEqual(cp.load(target)['thread'], thread)
            stems.add(target.stem)
        self.assertEqual(len(stems), len(ids))
        self.assertEqual(sorted(p.name for p in self.dir.iterdir()), sorted(f'{s}.json' for s in stems))
        code, out, _ = self.run_main('read', ids[1])
        self.assertEqual(code, 0)
        self.assertIn(ids[1], out)
        moved = self.dir / 'owner-1.json'
        cp.path_for(self.dir, ids[0]).replace(moved)
        with self.assertRaises(cp.CheckpointError):
            cp.load(moved)

    def test_non_ascii_round_trip_through_pipes(self):
        script = Path(cp.__file__)
        env = dict(os.environ, PYTHONIOENCODING='')  # keep the console code page default
        fields = dict(self.fields, next='go → now é')
        put = subprocess.run([sys.executable, '-I', str(script), '--dir', str(self.dir), 'write',
                              'implementer', 'owner-1', '--json', '-'], input=json.dumps(fields, ensure_ascii=False).encode('utf-8'),
                             capture_output=True, env=env)
        self.assertEqual(put.returncode, 0, put.stderr)
        self.assertEqual(cp.load(self.dir / 'owner-1.json')['next'], 'go → now é')
        for extra in ([], ['--raw']):
            got = subprocess.run([sys.executable, '-I', str(script), '--dir', str(self.dir), 'read',
                                  'owner-1', *extra], capture_output=True, env=env)
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertIn('go → now é', got.stdout.decode('utf-8'))

    def test_utf16_file_and_lone_surrogate_exit_2(self):
        utf16 = self.root / 'in16.json'
        utf16.write_text(json.dumps(self.fields), encoding='utf-16')
        code, _, err = self.run_main('write', 'implementer', 'owner-1', '--json', str(utf16))
        self.assertEqual(code, 2)
        self.assertIn('not valid UTF-8 JSON', err)
        code, _, err = self.run_main('write', 'implementer', 'owner-1', '--json', '-',
                                     stdin=json.dumps(dict(self.fields, next='\udc00')))
        self.assertEqual(code, 2, err)
        self.assertFalse((self.dir / 'owner-1.json').exists())

    def test_verify_without_worktree_and_with_detached_head(self):
        cp.write(self.dir, 'implementer', 'none', dict(self.fields, worktree=None))
        code, out, _ = self.run_main('read', 'none', '--verify')
        self.assertEqual(code, 1)
        self.assertIn('MISMATCH: no worktree recorded', out)
        git(self.repo, 'checkout', '-q', '--detach')
        cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        code, out, _ = self.run_main('read', 'owner-1', '--verify')
        self.assertEqual(code, 1)
        self.assertIn('branch: recorded fa1-fixture, worktree detached HEAD', out)
        cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, branch=None))
        self.assertEqual(self.run_main('read', 'owner-1', '--verify')[0], 0)

    def test_directory_inside_another_repository(self):
        inner = self.repo / 'sub'
        inner.mkdir()
        cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, worktree=str(inner)))
        code, out, _ = self.run_main('read', 'owner-1', '--verify')
        self.assertEqual(code, 1)
        self.assertIn('is not a worktree root', out)
        plain = self.root / 'plain'
        plain.mkdir()
        self.assertIn('is not a git worktree', cp.verify(dict(self.fields, worktree=str(plain)))[0])

    def test_fsync_failure_and_stale_temp_files(self):
        path = cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        before = path.read_bytes()
        with mock.patch('os.fsync', side_effect=OSError('disk full')):
            with self.assertRaises(OSError):
                cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, next='other'))
        self.assertEqual(path.read_bytes(), before)
        stale = self.dir / '.owner-1~killed.tmp'
        other = self.dir / '.owner-1-b~killed.tmp'
        stale.write_text('half')
        other.write_text('half')
        cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        self.assertFalse(stale.exists())
        self.assertTrue(other.exists(), 'another thread lost its temp file')

    def test_locked_target_is_retried_then_refused(self):
        path = cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        real = os.replace
        calls = []

        def flaky(src, dst):
            calls.append(src)
            if len(calls) < 3:
                raise PermissionError('in use')
            real(src, dst)

        with mock.patch('time.sleep'), mock.patch('os.replace', side_effect=flaky):
            cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, next='after retry'))
        self.assertEqual(cp.load(path)['next'], 'after retry')
        with mock.patch('time.sleep'), mock.patch('os.replace', side_effect=PermissionError('in use')):
            with self.assertRaisesRegex(cp.CheckpointError, 'locked'):
                cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, next='never'))
        self.assertEqual(cp.load(path)['next'], 'after retry')
        self.assertEqual([p.name for p in self.dir.iterdir()], ['owner-1.json'])

    def test_json_suffix_and_reserved_thread_ids(self):
        for thread in ('foo.json', 'FOO.JSON', 'nul', 'CON', 'aux.1', 'com1', 'Lpt9', 'prn'):
            target = cp.write(self.dir, 'implementer', thread, self.fields)
            self.assertNotIn('.', target.stem, thread)
            self.assertNotIn(target.stem.lower(), cp.RESERVED)
            self.assertEqual(cp.load(target)['thread'], thread)
        self.assertEqual(cp.write(self.dir, 'implementer', 'console', self.fields).name, 'console.json')

    def test_case_variants_and_hash_shaped_ids_get_their_own_files(self):
        hashed = cp.stem('a:b')
        ids = ['Owner-1', 'owner-1', 'OWNER-1', 'a:b', hashed]
        targets = {cp.write(self.dir, 'implementer', t, self.fields).name.lower() for t in ids}
        self.assertEqual(len(targets), len(ids))
        for thread in ids:
            self.assertEqual(cp.load(cp.path_for(self.dir, thread))['thread'], thread)

    def test_thread_differs_from_file_name(self):
        cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        (self.dir / 'owner-1.json').replace(self.dir / 'owner-2.json')
        code, _, err = self.run_main('read', 'owner-2')
        self.assertEqual(code, 2)
        self.assertIn("holds thread 'owner-1'", err)

    def test_two_threads_with_the_same_issue_stay_separate(self):
        cp.write(self.dir, 'implementer', 'owner-1', self.fields)
        cp.write(self.dir, 'reviewer', 'rev-2', dict(self.fields, next='review head'))
        cp.write(self.dir, 'implementer', 'owner-1', dict(self.fields, next='push'))
        self.assertEqual(cp.load(self.dir / 'rev-2.json')['next'], 'review head')
        self.assertEqual(cp.load(self.dir / 'owner-1.json')['next'], 'push')


if __name__ == '__main__':
    unittest.main()
