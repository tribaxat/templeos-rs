"""Host-only AD4 recovery fixtures; no cargo, QEMU or reference VM is started.

Usage: py -I tools/scripts/test_dev_recovery.py

Reuse test_run_kernel's disposable root and process fixture. Exercise the real
runner and differential acceptance script with simulated build/process inputs.
Temporary records are assertions, not retained real-VM acceptance evidence.
"""
import io
import os
import subprocess
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import test_run_kernel as fixtures   # noqa: E402
import test_kernel_diff   # noqa: E402

run_kernel = fixtures.run_kernel
put = fixtures.put


class Recovery(fixtures.Fixture):
    GOOD = b'\n=== Recovery\n42\n\n=== end\n'

    def setUp(self):
        super().setUp()
        self.addCleanup(super().tearDown)
        self.serial = self.GOOD
        self.hang = self.stubborn = False
        self.build_exit = 0
        self.processes = []
        self.diff = os.path.join(self.root, 'holyc/tests/diff')
        self.kernel = os.path.join(self.root, 'target/x86_64-unknown-uefi/debug/kernel.efi')
        self.sentinel = os.path.join(self.root, 'unrelated/work-in-progress.txt')
        self.code = os.path.join(self.root, 'firmware/code.fd')
        self.template = os.path.join(self.root, 'firmware/vars.fd')
        for path, data in ((self.kernel, b'last-good kernel'), (run_kernel.IMAGE, b'last-good image'),
                           (self.sentinel, b'uncommitted unrelated work\x00\xff'),
                           (self.code, b'fixture code'), (self.template, b'fixture vars'),
                           (os.path.join(self.root, 'target/kernel.map'), b'fixture map'),
                           (os.path.join(self.diff, 'Recovery.HC'), b'Print("%d\\n",6*7);'),
                           (os.path.join(self.diff, 'Recovery.txt'), b'42\n')):
            put(path, data)
        self.before = {self.sentinel: Path(self.sentinel).read_bytes(),
                       run_kernel.IMAGE: Path(run_kernel.IMAGE).read_bytes()}
        self.stderr, self.stdout = io.StringIO(), io.StringIO()
        for patch in (
                mock.patch.dict(os.environ, {'TOS_RUNS_KEEP': '100', 'TOS_IMAGE': '',
                                             'TOS_QEMU_ARGS': '', 'KERNEL_FAULT': '', 'KERNEL_TRACE': '',
                                             'TOS_DEBUGKEY_TRACE': ''}),
                mock.patch.object(run_kernel, 'CODE', self.code),
                mock.patch.object(run_kernel, 'VARS_TEMPLATE', self.template),
                mock.patch.object(run_kernel, 'cargo', return_value='fixture-cargo'),
                mock.patch.object(run_kernel, 'output', side_effect=self.source_output),
                mock.patch.object(run_kernel.subprocess, 'run', side_effect=self.build),
                mock.patch.object(run_kernel.subprocess, 'Popen', side_effect=self.launch),
                mock.patch.object(run_kernel.time, 'sleep', side_effect=AssertionError('fixture must not sleep')),
                mock.patch.object(test_kernel_diff, 'ROOT', self.root),
                mock.patch.object(test_kernel_diff, 'DIFF', self.diff),
                mock.patch.object(sys, 'argv', ['test_kernel_diff.py', 'Recovery'])):
            self.enterContext(patch)
        with redirect_stderr(self.stderr), redirect_stdout(self.stdout):
            test_kernel_diff.main()
        self.assertIn('kernel differential run ok: 1 programs', self.stdout.getvalue())
        self.good = self.latest()
        self.good_dir = os.path.join(self.runs, self.good['id'])
        self.good_bytes = self.snapshot(self.good_dir)
        self.assert_result(self.good, self.GOOD)
        self.assertEqual(self.good['image']['source'], 'cache')
        self.assertFalse(self.good['source']['dirty'])
        self.assertEqual(self.good['build']['kernel_sha256'], run_kernel.sha256(self.kernel))
        self.assertEqual(self.good['image']['sha256'], run_kernel.sha256(run_kernel.IMAGE))
        self.stderr.seek(0)
        self.stderr.truncate()
        self.stdout.seek(0)
        self.stdout.truncate()

    def source_output(self, *cmd):
        # Keep production source.diff writing/hashing; replace only external git commands.
        candidate = self.build_exit or self.serial != self.GOOD
        return {('git', 'diff', 'HEAD', '--binary'): 'fixture candidate diff' if candidate else '',
                ('git', 'status', '--porcelain'): ' M owned.HC' if candidate else '',
                ('git', 'rev-parse', 'HEAD'): 'fixture-head',
                ('git', 'rev-parse', '--abbrev-ref', 'HEAD'): 'fixture-branch'}[cmd]

    def build(self, args, cwd, stdout, env):
        self.assertEqual(args, ['fixture-cargo', 'build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi',
                                '--features', 'dev-guest-events'])
        self.assertEqual(cwd, self.root)
        if self.build_exit:
            print('error[E0425]: cannot find value `broken` in owned.HC:1', file=stdout)
        return subprocess.CompletedProcess(args, self.build_exit)

    def tearDown(self):
        # Registered before patches so it also runs after a failed setUp, after patches unwind.
        pass

    def launch(self, args, cwd, **kw):
        owner = self

        class Process(fixtures.FakeQemu):
            def __init__(self):
                super().__init__(args, cwd, **kw)
                log = next(a[5:] for a in args if a.startswith('file:') and a.endswith('serial.log'))
                put(os.path.join(cwd, log), owner.serial)
                self.returncode = None if owner.hang else 0
                self.stdin = io.StringIO()
                self.waits = []
                self.killed = False

            def poll(self):
                return self.returncode

            def wait(self, timeout):
                self.waits.append(timeout)
                if owner.stubborn and not self.killed:
                    raise subprocess.TimeoutExpired(args[0], timeout)
                self.returncode = -9 if self.killed else 0
                return self.returncode

            def kill(self):
                self.killed = True
                self.returncode = -9

        process = Process()
        self.processes.append(process)
        return process

    def latest(self):
        names = [p.name for p in Path(self.runs).iterdir() if p.is_dir()]
        records = [self.manifest(name) for name in names]
        return max(records, key=lambda m: m['result']['ended'])

    def snapshot(self, directory):
        return {str(p.relative_to(directory)): p.read_bytes()
                for p in Path(directory).rglob('*') if p.is_file()}

    def assert_result(self, record, data, timed_out=False):
        result = record['result']
        log = os.path.join(self.runs, record['id'], 'serial.log')
        self.assertEqual(Path(log).read_bytes(), data)
        self.assertEqual(result['serial_bytes'], len(data))
        self.assertEqual(result['serial_sha256'], run_kernel.sha256(log))
        self.assertEqual(result['qemu_exit'], 0)
        self.assertEqual(result['timed_out'], timed_out)
        self.assertIn('ended', result)
        self.assertNotIn('failed_stage', result)

    def assert_recovered(self, failed):
        # A failed candidate must leave the whole baseline and unrelated work byte-identical.
        failed_dir = os.path.join(self.runs, failed['id'])
        failed_bytes = self.snapshot(failed_dir)
        self.assertEqual(Path(os.path.join(failed_dir, 'source.diff')).read_bytes(), b'fixture candidate diff\n')
        self.assertEqual(self.snapshot(self.good_dir), self.good_bytes)
        for path, data in self.before.items():
            self.assertEqual(Path(path).read_bytes(), data)
        self.assertNotEqual(failed['id'], self.good['id'])
        self.assertFalse(os.path.exists(os.path.join(self.root, f'target/TestDiff-{os.getpid()}.HC')))
        self.serial, self.hang, self.stubborn = self.GOOD, False, False
        count = len(self.processes)
        # Replay must not build or consult the changed shared output/cache.
        with mock.patch.object(run_kernel.subprocess, 'run', side_effect=AssertionError('replay built')), \
                redirect_stderr(self.stderr):
            log = run_kernel.run(replay=self.good_dir)
        self.assertEqual(log, self.GOOD.decode('latin-1'))
        self.assertEqual(len(self.processes), count + 1)
        replay = self.latest()
        self.assertEqual(replay['replay_of']['id'], self.good['id'])
        for key in ('build', 'image', 'test', 'firmware'):
            self.assertEqual(replay[key], self.good[key])
        for path in ('esp/EFI/BOOT/BOOTX64.EFI', 'esp/TempleOS.IMG', 'esp/Test.HC', 'kernel.map'):
            self.assertEqual(Path(self.runs, replay['id'], path).read_bytes(), Path(self.good_dir, path).read_bytes())
        self.assertEqual(Path(self.runs, replay['id'], 'ovmf-vars.fd').read_bytes(), Path(self.template).read_bytes())
        self.assert_result(replay, self.GOOD)
        self.assertEqual(self.snapshot(self.good_dir), self.good_bytes)
        self.assertEqual(self.snapshot(failed_dir), failed_bytes)
        self.assertEqual(Path(self.sentinel).read_bytes(), self.before[self.sentinel])
        self.assertTrue(all(p.poll() is not None for p in self.processes))

    def test_build_error_preserves_baseline_and_replays_without_building(self):
        self.build_exit = 101
        count = len(self.processes)
        with redirect_stderr(self.stderr), self.assertRaisesRegex(SystemExit, 'cargo build failed with 101'):
            run_kernel.run()
        failed = self.latest()
        self.assertEqual(failed['result']['failed_stage'], 'build')
        self.assertEqual(failed['result']['error'], 'SystemExit: cargo build failed with 101')
        self.assertEqual(failed['build']['command'], self.good['build']['command'])
        self.assertTrue(failed['source']['dirty'])
        self.assertIn('owned.HC:1', self.stderr.getvalue())
        self.assertIn('run failed at build; recorded in ', self.stderr.getvalue())
        self.assertEqual(len(self.processes), count)
        self.assertEqual(Path(self.kernel).read_bytes(), b'last-good kernel')
        self.assert_recovered(failed)

    def test_changed_candidate_is_refused_before_launch_and_good_still_replays(self):
        candidate = self.recorded('candidate')
        put(os.path.join(candidate, 'esp/Test.HC'), b'changed after recording')
        count = len(self.processes)
        self.serial = b'candidate changed'
        with redirect_stderr(self.stderr), self.assertRaisesRegex(SystemExit, 'does not match the recording'):
            run_kernel.run(replay=candidate)
        failed = self.latest()
        self.assertEqual(failed['result']['failed_stage'], 'replay')
        self.assertIn('esp/Test.HC', failed['result']['error'])
        self.assertEqual(len(self.processes), count)
        self.assert_recovered(failed)

    def test_boot_hang_records_timeout_and_quits_then_replays(self):
        self.serial, self.hang = b'boot stopped before acceptance\n', True
        # As in SerialEvidence: zero fixture timeout reaches shutdown without a live wait loop.
        with redirect_stderr(self.stderr):
            log = run_kernel.run(timeout=0, keys=None)
        failed = self.latest()
        self.assertEqual(log, self.serial.decode('latin-1'))
        self.assert_result(failed, self.serial, timed_out=True)
        self.assertIn('no exit after 0 s; QEMU stopped', self.stderr.getvalue())
        self.assertEqual(self.processes[-1].stdin.getvalue(), 'quit\n')
        self.assertEqual(self.processes[-1].waits, [30])
        self.assertFalse(self.processes[-1].killed)
        self.assert_recovered(failed)

    def test_unresponsive_shutdown_is_killed_and_records_original_error(self):
        self.serial, self.hang, self.stubborn = b'boot stuck\n', True, True
        with redirect_stderr(self.stderr), self.assertRaises(subprocess.TimeoutExpired):
            run_kernel.run(timeout=0, keys=None)
        failed = self.latest()
        self.assertEqual(failed['result']['failed_stage'], 'run')
        self.assertIn('TimeoutExpired:', failed['result']['error'])
        self.assertIn('30 seconds', failed['result']['error'])
        self.assertIn('run failed at run; recorded in ', self.stderr.getvalue())
        self.assertEqual(self.processes[-1].stdin.getvalue(), 'quit\n')
        self.assertEqual(self.processes[-1].waits, [30, 30])
        self.assertTrue(self.processes[-1].killed)
        self.assertEqual(Path(os.path.join(self.runs, failed['id'], 'serial.log')).read_bytes(), self.serial)
        self.assert_recovered(failed)

    def test_acceptance_failure_retains_candidate_and_recovers_good_record(self):
        self.serial = b'\n=== Recovery\n41\n\n=== end\n'
        put(self.kernel, b'deliberately bad candidate kernel')
        with redirect_stderr(self.stderr), redirect_stdout(self.stdout), \
                self.assertRaisesRegex(SystemExit, '1 of 1 programs differ'):
            test_kernel_diff.main()
        failed = self.latest()
        self.assertIn("FAIL Recovery: got '41', want '42'", self.stdout.getvalue())
        self.assert_result(failed, self.serial)
        self.assertTrue(failed['source']['dirty'])
        self.assertNotEqual(failed['build']['kernel_sha256'], self.good['build']['kernel_sha256'])
        self.assertEqual(failed['image']['sha256'], self.good['image']['sha256'])
        self.assertIn('run recorded in ', self.stderr.getvalue())
        self.assertNotIn('accepted', failed)
        # Failed candidate inputs remain replayable too; replay is not an acceptance verdict.
        candidate = os.path.join(self.runs, failed['id'])
        with redirect_stderr(self.stderr), mock.patch.object(
                run_kernel.subprocess, 'run', side_effect=AssertionError('replay built')):
            self.assertEqual(run_kernel.run(replay=candidate), self.serial.decode('latin-1'))
        self.assertEqual(self.latest()['replay_of']['id'], failed['id'])
        self.assert_recovered(failed)
        self.assertEqual(Path(self.kernel).read_bytes(), b'deliberately bad candidate kernel')


class SetupCleanup(unittest.TestCase):
    def test_failed_baseline_restores_globals_and_removes_root(self):
        saved = {k: getattr(run_kernel, k) for k in ('ROOT', 'IMAGE', 'QEMU_DIR', 'toolchain')}

        class BrokenBaseline(Recovery):
            def build(self, args, cwd, stdout, env):
                raise RuntimeError('deliberate setup failure')

        case = BrokenBaseline('test_build_error_preserves_baseline_and_replays_without_building')
        result = unittest.TestResult()
        case.run(result)
        self.assertEqual(len(result.errors), 1)
        self.assertIn('deliberate setup failure', result.errors[0][1])
        self.assertFalse(os.path.exists(case.root))
        self.assertEqual({k: getattr(run_kernel, k) for k in saved}, saved)


if __name__ == '__main__':
    unittest.main()
