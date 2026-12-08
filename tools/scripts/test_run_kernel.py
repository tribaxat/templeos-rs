"""Tests of run_kernel.py's run records that boot nothing: retention, replay checks, failure records,
the image a run boots, and the suite's tree.

Usage: py -I tools/scripts/test_run_kernel.py

Each test points run_kernel at a temporary root, so target/ of the checkout is not touched. The suite
test needs an extracted tree (TOS_TREE or extracted/TempleOS) and is skipped without one.
"""
import json
import os
import shutil
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import tos_suite    # noqa: E402


def put(path, data=b''):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'wb') as f:
        f.write(data)


class Fixture(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.saved = {k: getattr(run_kernel, k) for k in ('ROOT', 'IMAGE', 'QEMU_DIR', 'toolchain')}
        run_kernel.ROOT = self.root
        run_kernel.IMAGE = os.path.join(self.root, 'target/esp/TempleOS.IMG')
        run_kernel.QEMU_DIR = os.path.join(self.root, 'no-qemu')   # launching QEMU fails
        run_kernel.toolchain = dict
        self.runs = os.path.join(self.root, run_kernel.RUNS)

    def tearDown(self):
        for k, v in self.saved.items():
            setattr(run_kernel, k, v)
        shutil.rmtree(self.root, ignore_errors=True)

    def manifest(self, name):
        with open(os.path.join(self.runs, name, 'run.json')) as f:
            return json.load(f)

    def recorded(self, name='rec', result=None):
        """A recorded run with a kernel, an image, a Test.HC and firmware files, all with their hashes."""
        d = os.path.join(self.runs, name)
        put(os.path.join(d, 'esp/EFI/BOOT/BOOTX64.EFI'), b'kernel')
        put(os.path.join(d, 'esp/TempleOS.IMG'), b'image')
        put(os.path.join(d, 'esp/Test.HC'), b'\x01Test\n')
        code, template = os.path.join(self.root, 'fw/code.fd'), os.path.join(self.root, 'fw/vars.fd')
        put(code, b'code')
        put(template, b'vars')
        sha = run_kernel.sha256
        m = {'id': name, 'source': {'head': 'abc'}, 'toolchain': {'rustc': 'x'},
             'build': {'kernel_sha256': sha(os.path.join(d, 'esp/EFI/BOOT/BOOTX64.EFI'))},
             'image': {'source': 'cache', 'sha256': sha(os.path.join(d, 'esp/TempleOS.IMG'))},
             'test': {'sha256': sha(os.path.join(d, 'esp/Test.HC'))},
             'firmware': {'code': code, 'code_sha256': sha(code), 'vars_template': template, 'vars_sha256': sha(template)},
             'qemu': {'extra': [], 'debug_exit': True}, 'timeout': 1, 'keys': None, 'ready': ['prompt', 2],
             'result': result if result is not None else {'ended': '2026-01-01T00:00:00'}}
        with open(os.path.join(d, 'run.json'), 'w') as f:
            json.dump(m, f)
        return d


class Retention(Fixture):
    def finished(self, name, ended):
        put(os.path.join(self.runs, name, 'run.json'), json.dumps({'result': {'ended': ended}}).encode())

    def test_keeps_runs_that_ended_last_and_the_callers_run(self):
        self.finished('a-long', '2026-01-01T00:09')   # started first, ended last
        self.finished('b', '2026-01-01T00:02')
        self.finished('c', '2026-01-01T00:03')
        put(os.path.join(self.runs, 'd-booting', 'run.json'), b'{}')
        self.finished('e-own', '2026-01-01T00:01')
        run_kernel.prune(2, f'{run_kernel.RUNS}/e-own')
        self.assertEqual(sorted(os.listdir(self.runs)), ['.lock', 'a-long', 'd-booting', 'e-own'])


class Replay(Fixture):
    def test_launch_failure_is_recorded_with_the_recorded_provenance(self):
        rec = self.recorded()
        with self.assertRaises(OSError):
            run_kernel.run(replay=rec)
        new = [n for n in os.listdir(self.runs) if n not in ('rec', '.lock')]
        m = self.manifest(new[0])
        self.assertEqual(m['result']['failed_stage'], 'launch')
        self.assertEqual(m['replay_of']['id'], 'rec')
        self.assertEqual(m['image'], self.manifest('rec')['image'])

    def check_refused(self, path):
        rec = self.recorded()
        put(os.path.join(rec, path) if not os.path.isabs(path) else path, b'changed')
        with self.assertRaises(SystemExit) as e:
            run_kernel.run(replay=rec)
        self.assertIn('does not match the recording', str(e.exception))
        new = [n for n in os.listdir(self.runs) if n not in ('rec', '.lock')]
        self.assertEqual(self.manifest(new[0])['result']['failed_stage'], 'replay')

    def test_changed_image_is_refused(self):
        self.check_refused('esp/TempleOS.IMG')

    def test_changed_kernel_is_refused(self):
        self.check_refused('esp/EFI/BOOT/BOOTX64.EFI')

    def test_changed_test_is_refused(self):
        self.check_refused('esp/Test.HC')

    def test_changed_firmware_is_refused(self):
        self.check_refused(os.path.join(self.root, 'fw/code.fd'))


class FailedRuns(Fixture):
    def failed(self):
        return [n for n in os.listdir(self.runs) if n not in ('rec', '.lock')]

    def test_failed_runs_are_pruned_too(self):
        rec = self.recorded(result={'kept': 'no end time, so never pruned'})
        os.environ['TOS_RUNS_KEEP'] = '1'
        try:
            for _ in range(3):
                with self.assertRaises(OSError):
                    run_kernel.run(replay=rec)
        finally:
            del os.environ['TOS_RUNS_KEEP']
        self.assertEqual(len(self.failed()), 1)
        self.assertTrue(os.path.isdir(rec))

    def test_a_pruning_error_does_not_hide_the_runs_error(self):
        rec = self.recorded()

        def broken(keep, current):
            raise ValueError('broken retention')
        saved, run_kernel.prune = run_kernel.prune, broken
        try:
            with self.assertRaises(FileNotFoundError):
                run_kernel.run(replay=rec)
        finally:
            run_kernel.prune = saved
        self.assertEqual(self.manifest(self.failed()[0])['result']['failed_stage'], 'launch')


class Malformed(Fixture):
    def test_records_without_a_valid_end_time_are_skipped(self):
        bad = {'none': b'{"result": {"ended": null}}', 'text': b'{"result": {"ended": "yesterday"}}',
               'nan': b'{"result": {"ended": NaN}}', 'number': b'{"result": {"ended": 5}}',
               'list': b'{"result": []}', 'junk': b'{'}
        for name, data in bad.items():
            put(os.path.join(self.runs, name, 'run.json'), data)
        for name, ended in (('old', '2026-01-01T00:00:00'), ('zoned', '2026-01-02T00:00:00+01:00'),
                            ('own', '2026-01-03T00:00:00')):
            put(os.path.join(self.runs, name, 'run.json'), json.dumps({'result': {'ended': ended}}).encode())
        run_kernel.prune(1, f'{run_kernel.RUNS}/own')
        self.assertEqual(sorted(n for n in os.listdir(self.runs) if n != '.lock'), sorted([*bad, 'own']))


HOLDER = '''
import sys, time
sys.path.insert(0, sys.argv[1])
import run_kernel
run_kernel.ROOT = sys.argv[2]
with run_kernel.Lock():
    print('held', flush=True)
    time.sleep(60)
'''


class LockHeldByOs(Fixture):
    def test_live_lock_excludes_and_a_killed_holder_releases_it(self):
        import subprocess
        child = subprocess.Popen([sys.executable, '-I', '-c', HOLDER, HERE, self.root],
                                 stdout=subprocess.PIPE, text=True)
        try:
            self.assertEqual(child.stdout.readline().strip(), 'held')
            run_kernel.LOCK_WAIT = 0.5
            with self.assertRaises(TimeoutError):
                with run_kernel.Lock():
                    pass
            self.assertTrue(os.path.exists(os.path.join(self.runs, '.lock')))   # never stolen or removed
        finally:
            child.kill()
            child.wait()
            child.stdout.close()
            run_kernel.LOCK_WAIT = 60
        run_kernel.LOCK_WAIT = 5
        try:
            with run_kernel.Lock():
                pass
        finally:
            run_kernel.LOCK_WAIT = 60


class FakeQemu:
    """Stands in for QEMU: writes the serial log the arguments name and exits at once."""
    def __init__(self, args, cwd, **kw):
        log = next(a[5:] for a in args if a.startswith('file:') and a.endswith('serial.log'))
        put(os.path.join(cwd, log), b'prompt\n')
        self.returncode = 0

    def poll(self):
        return 0


class LockTimeoutAtRetention(Fixture):
    """Another process holds the run lock from launch on, so pruning after the run times out."""
    def setUp(self):
        super().setUp()
        self.child = None
        self.popen = run_kernel.subprocess.Popen
        run_kernel.LOCK_WAIT = 0.2

    def tearDown(self):
        run_kernel.subprocess.Popen = self.popen
        run_kernel.LOCK_WAIT = 60
        if self.child:
            self.child.kill()
            self.child.wait()
            self.child.stdout.close()
        super().tearDown()

    def hold_lock(self):
        self.child = self.popen([sys.executable, '-I', '-c', HOLDER, HERE, self.root],
                                stdout=run_kernel.subprocess.PIPE, text=True)
        self.assertEqual(self.child.stdout.readline().strip(), 'held')

    def fake(self, launch):
        """Replaces only the QEMU launch; git and the lock holder still start for real."""
        def popen(args, **kw):
            if not os.path.basename(args[0]).startswith('qemu-system'):
                return self.popen(args, **kw)
            self.hold_lock()
            return launch(args, **kw)
        run_kernel.subprocess.Popen = popen

    def launched(self):
        return self.manifest(next(n for n in os.listdir(self.runs) if n not in ('rec', '.lock')))

    def test_success_is_still_reported(self):
        rec = self.recorded()
        self.fake(FakeQemu)
        self.assertEqual(run_kernel.run(replay=rec), 'prompt\n')
        self.assertEqual(self.launched()['result']['qemu_exit'], 0)

    def test_the_original_failure_is_still_raised(self):
        rec = self.recorded()

        def broken(args, **kw):
            raise FileNotFoundError('fake QEMU did not start')
        self.fake(broken)
        with self.assertRaises(FileNotFoundError) as e:
            run_kernel.run(replay=rec)
        self.assertIn('fake QEMU', str(e.exception))
        self.assertEqual(self.launched()['result']['failed_stage'], 'launch')


class Image(Fixture):
    def test_given_image_and_cache_are_copied_into_the_run(self):
        put(run_kernel.IMAGE, b'cached')
        dest = os.path.join(self.root, 'run.img')
        self.assertEqual(run_kernel.image_into(dest), {'source': 'cache'})
        with open(dest, 'rb') as f:
            self.assertEqual(f.read(), b'cached')
        own = os.path.join(self.root, 'own.img')
        put(own, b'own')
        self.assertEqual(run_kernel.image_into(dest, own), {'source': own})
        with open(dest, 'rb') as f:
            self.assertEqual(f.read(), b'own')


TREE = os.environ.get('TOS_TREE') or os.path.join(run_kernel.ROOT, 'extracted/TempleOS')


class Suite(unittest.TestCase):
    @unittest.skipUnless(os.path.isdir(TREE), 'no extracted tree')
    def test_chunks_come_from_the_given_tree(self):
        self.assertEqual(len(tos_suite.chunks(tree=TREE)), 7)
        with self.assertRaises(FileNotFoundError):
            tos_suite.chunks(tree=os.path.join(tempfile.gettempdir(), 'no-such-tree'))


if __name__ == '__main__':
    unittest.main()
