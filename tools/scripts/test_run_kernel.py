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

    def recorded(self, name='rec'):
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
             'result': {'ended': '2026-01-01T00:00:00'}}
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
        self.assertEqual(sorted(os.listdir(self.runs)), ['a-long', 'd-booting', 'e-own'])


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
