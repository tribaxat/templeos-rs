"""Tests of run_kernel.py's run records that boot nothing: retention, replay checks, failure records,
the image a run boots, and the suite's tree.

Usage: py -I tools/scripts/test_run_kernel.py

Each test points run_kernel at a temporary root, so target/ of the checkout is not touched. The suite
test needs an extracted tree (TOS_TREE or extracted/TempleOS) and is skipped without one.
"""
import json
import io
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import contextmanager
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import test_kernel   # noqa: E402
import tos_suite    # noqa: E402


def put(path, data=b''):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'wb') as f:
        f.write(data)


class KeyTokens(unittest.TestCase):
    def test_key_file_token_is_one_token_ending_at_its_line_feed(self):
        keys = 'a\x06C:/k/key.txt\nb\x05proc 1: x\n'
        self.assertEqual(list(run_kernel.key_tokens(keys)), ['a', '\x06C:/k/key.txt', 'b', '\x05proc 1: x'])

    def test_key_file_token_without_line_feed_is_refused(self):
        with self.assertRaises(SystemExit):
            list(run_kernel.key_tokens('\x06C:/k/key.txt'))

    def test_secret_keys_types_only_its_charset(self):
        with mock.patch.dict(run_kernel.SECRETS, {'k': 'aZ9-_'}):
            self.assertEqual(run_kernel.secret_keys('k'), ['a', 'shift-z', '9', 'minus', 'shift-minus'])
        for bad in ('', 'a b', 'a\nb', 'é', 'a/b'):
            with mock.patch.dict(run_kernel.SECRETS, {'k': bad}), self.assertRaises(SystemExit) as e:
                run_kernel.secret_keys('k')
            self.assertEqual(str(e.exception), 'keys: secret invalid or not set')
        with self.assertRaises(SystemExit):
            run_kernel.secret_keys('unset')

    def test_secret_keys_refuses_ps2_flow(self):
        with mock.patch.dict(run_kernel.SECRETS, {'k': 'abc'}), self.assertRaises(SystemExit):
            run_kernel.secret_keys('k', ps2_flow=True)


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


class BuildFeatures(Fixture):
    def test_batch_pins_bytes_only_for_the_same_build(self):
        batch = {}
        src = os.path.join(self.root, 'target/x86_64-unknown-uefi/debug/kernel.efi')
        put(src, b'plain')
        put(os.path.join(self.root, 'target/kernel.map'), b'map')

        def boot(name, status=(), diff='first'):
            dest = os.path.join(self.root, name, 'boot.efi')
            os.makedirs(os.path.dirname(dest))
            m = {'dir': name, 'id': name, 'toolchain': {}, 'build': {'profile': 'debug'},
                 'source': {'head': 'a' * 40, 'status': status, 'diff_sha256': diff}}
            run_kernel.build_kernel(['cargo'], m, dest, batch)
            return m['build']

        with mock.patch.dict(os.environ, {}, clear=True), \
                mock.patch.object(run_kernel.subprocess, 'run', return_value=mock.Mock(returncode=0)) as cargo:
            first = boot('first')
            os.environ['TOS_QEMU_ARGS'] = '-m 256'
            put(src, b'other')
            put(os.path.join(self.root, 'target/kernel.map'), b'other map')
            self.assertEqual(boot('second'), dict(first, reused_from='first'))
            with open(os.path.join(self.root, 'second/kernel.map'), 'rb') as f:
                self.assertEqual(f.read(), b'map')
            self.assertEqual(cargo.call_count, 1)
            os.environ['KERNEL_FAULT'] = 'pf'
            self.assertNotIn('reused_from', boot('fault'))
            self.assertNotIn('reused_from', boot('edited', diff='new'))
            self.assertNotIn('reused_from', boot('untracked', ['?? new.rs']))
            self.assertNotIn('reused_from', boot('still-untracked', ['?? new.rs']))
            self.assertEqual(cargo.call_count, 5)

    def test_debugkey_trace_requires_exact_opt_in_and_is_recorded(self):
        for value, features in ((None, 'dev-guest-events'), ('', 'dev-guest-events'),
                                ('0', 'dev-guest-events'), ('true', 'dev-guest-events'),
                                ('1', 'dev-guest-events,dev-debugkey-trace')):
            with self.subTest(value=value):
                env = {} if value is None else {'TOS_DEBUGKEY_TRACE': value}
                with mock.patch.dict(os.environ, env, clear=True), \
                     mock.patch.object(run_kernel, 'source', return_value={}), \
                     mock.patch.object(run_kernel, 'cargo', return_value='fake-cargo'), \
                     mock.patch.object(run_kernel.subprocess, 'run', return_value=mock.Mock(returncode=1)) as build, \
                     mock.patch.object(run_kernel.subprocess, 'Popen') as launch:
                    with self.assertRaisesRegex(SystemExit, 'cargo build failed with 1'):
                        run_kernel.run()
                command = ['build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi',
                           '--features', features]
                build.assert_called_once_with(['fake-cargo', *command], cwd=self.root, stdout=sys.stderr,
                                              env={'KERNEL_ADAM': 'dev', **env})
                launch.assert_not_called()
                record = self.manifest(next(n for n in os.listdir(self.runs) if n != '.lock'))
                self.assertEqual(record['build']['command'], command)
                self.assertEqual(record['build']['env']['TOS_DEBUGKEY_TRACE'], value)
                self.assertEqual(record['result']['failed_stage'], 'build')
                shutil.rmtree(self.runs)

    def test_release_requires_exact_opt_in_and_is_recorded(self):
        for value, profile in ((None, 'debug'), ('0', 'debug'), ('true', 'debug'), ('1', 'release')):
            with self.subTest(value=value):
                env = {} if value is None else {'TOS_RELEASE': value}
                with mock.patch.dict(os.environ, env, clear=True), \
                     mock.patch.object(run_kernel, 'source', return_value={}), \
                     mock.patch.object(run_kernel, 'cargo', return_value='fake-cargo'), \
                     mock.patch.object(run_kernel.subprocess, 'run', return_value=mock.Mock(returncode=1)) as build:
                    with self.assertRaisesRegex(SystemExit, 'cargo build failed with 1'):
                        run_kernel.run()
                command = ['build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi',
                           '--features', 'dev-guest-events'] + (['--release'] if profile == 'release' else [])
                build.assert_called_once_with(['fake-cargo', *command], cwd=self.root, stdout=sys.stderr,
                                              env={'KERNEL_ADAM': 'dev', **env})
                record = self.manifest(next(n for n in os.listdir(self.runs) if n != '.lock'))
                self.assertEqual(record['build']['command'], command)
                self.assertEqual(record['build']['profile'], profile)
                shutil.rmtree(self.runs)

    def test_build_env_overrides_one_boot_only(self):
        with mock.patch.dict(os.environ, {'KERNEL_NVME': 'qemu', 'KEEP': '1'}, clear=True), \
             mock.patch.object(run_kernel, 'source', return_value={}), \
             mock.patch.object(run_kernel, 'cargo', return_value='fake-cargo'), \
             mock.patch.object(run_kernel.subprocess, 'run', return_value=mock.Mock(returncode=1)) as build:
            with self.assertRaisesRegex(SystemExit, 'cargo build failed with 1'):
                run_kernel.run(build_env={'KERNEL_JOURNAL_FAULT': 'data', 'KERNEL_NVME': None})
            self.assertEqual(dict(os.environ), {'KERNEL_NVME': 'qemu', 'KEEP': '1'})
        self.assertEqual(build.call_args.kwargs['env'],
                         {'KERNEL_ADAM': 'dev', 'KEEP': '1', 'KERNEL_JOURNAL_FAULT': 'data'})
        env = self.manifest(next(n for n in os.listdir(self.runs) if n != '.lock'))['build']['env']
        self.assertEqual((env['KERNEL_JOURNAL_FAULT'], env['KERNEL_NVME'], env['KERNEL_ADAM']), ('data', None, 'dev'))

    def test_adam_build_is_default_and_removable(self):
        # #775: test kernels are KERNEL_ADAM=dev unless build_env removes it.
        with mock.patch.dict(os.environ, {'KEEP': '1'}, clear=True), \
             mock.patch.object(run_kernel, 'source', return_value={}), \
             mock.patch.object(run_kernel, 'cargo', return_value='fake-cargo'), \
             mock.patch.object(run_kernel.subprocess, 'run', return_value=mock.Mock(returncode=1)) as build:
            with self.assertRaisesRegex(SystemExit, 'cargo build failed with 1'):
                run_kernel.run(build_env={'KERNEL_ADAM': None})
        self.assertEqual(build.call_args.kwargs['env'], {'KEEP': '1'})

    def test_selector_is_built_and_copied_under_the_prepare_lock(self):
        for name in ('kernel', 'select'):
            put(os.path.join(self.root, f'target/x86_64-unknown-uefi/debug/{name}.efi'), name.encode())
        put(run_kernel.IMAGE, b'image')
        held = []
        copy = shutil.copyfile

        def build(cmd, **kw):
            held.append((cmd[3], run_kernel._prepare.locked(), kw['env'].get('KERNEL_NVME')))
            return mock.Mock(returncode=0)

        def copied(src, dst):
            if 'x86_64-unknown-uefi' in str(src) and os.path.basename(src) == 'select.efi':
                held.append(('copy', run_kernel._prepare.locked(), None))
            return copy(src, dst)

        with mock.patch.dict(os.environ, {'KERNEL_NVME': 'qemu'}, clear=True), \
             mock.patch.object(run_kernel, 'source', return_value={}), \
             mock.patch.object(run_kernel, 'cargo', return_value='fake-cargo'), \
             mock.patch.object(run_kernel.subprocess, 'run', side_effect=build), \
             mock.patch.object(run_kernel.shutil, 'copyfile', side_effect=copied), \
             mock.patch.object(run_kernel.subprocess, 'Popen', side_effect=FileNotFoundError('no qemu')):
            with self.assertRaises(FileNotFoundError):
                run_kernel.run()
        self.assertEqual(held, [('kernel', True, 'qemu'), ('select', True, 'qemu'), ('copy', True, None)])
        run = os.path.join(self.runs, next(n for n in os.listdir(self.runs) if n != '.lock'))
        with open(os.path.join(run, 'esp/EFI/TOS/SELECT.EFI'), 'rb') as f:
            self.assertEqual(f.read(), b'select')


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


class VmSlots(Fixture):
    def test_boots_share_a_fixed_number_of_slots_and_wait_for_a_free_one(self):
        import threading
        git = os.path.join(self.root, 'main/.git')   # a worktree's slots are the main checkout's
        put(os.path.join(git, 'worktrees/w/commondir'), b'../..\n')
        put(os.path.join(self.root, '.git'), b'gitdir: main/.git/worktrees/w\n')
        self.assertEqual(os.path.normpath(run_kernel.slot_dir()), os.path.normpath(os.path.join(git, 'vm-slots')))
        with mock.patch.dict(os.environ, {'TOS_VM_SLOTS': '2'}):
            first, second = run_kernel.Slot(), run_kernel.Slot()
            self.assertEqual((first.name, second.name), ('slot0', 'slot1'))
            timer = threading.Timer(0.3, first.close)
            timer.start()
            with mock.patch.object(sys, 'stderr', io.StringIO()) as err:
                third = run_kernel.Slot()   # both are held: it waits for the release
            timer.join()
            self.assertEqual(third.name, 'slot0')
            self.assertGreater(third.waited, 0.2)
            self.assertIn('waiting for one of 2 VM slots', err.getvalue())
            second.close()
            third.close()
        with mock.patch.dict(os.environ, {'TOS_VM_SLOTS': '0'}):
            self.assertIsNone(run_kernel.Slot().name)   # the limit is off
        with mock.patch.dict(os.environ, {'TOS_VM_SLOTS': 'many'}), self.assertRaises(SystemExit):
            run_kernel.Slot()

    def test_a_failed_launch_frees_its_slot_and_records_it(self):
        self.assertIsNone(run_kernel.Slot().name)   # no git checkout: no limit, and nothing is created
        self.assertEqual(os.listdir(self.root), [])
        os.mkdir(os.path.join(self.root, '.git'))
        with mock.patch.dict(os.environ, {'TOS_VM_SLOTS': '1'}):
            for _ in range(2):   # the second replay would wait for ever on a slot the first kept
                with self.assertRaises(FileNotFoundError), mock.patch.object(sys, 'stderr', io.StringIO()):
                    run_kernel.run(replay=self.recorded())
        new = [n for n in os.listdir(self.runs) if n not in ('rec', '.lock')]
        self.assertEqual(self.manifest(new[0])['vm_slot']['name'], 'slot0')


class FakeQemu:
    """Stands in for QEMU: writes the serial log the arguments name and exits at once."""
    def __init__(self, args, cwd, **kw):
        log = next(a[5:] for a in args if a.startswith('file:') and a.endswith('serial.log'))
        put(os.path.join(cwd, log), b'prompt\n')
        self.returncode = 0

    def poll(self):
        return 0


class Readiness(unittest.TestCase):
    def test_structured_stage_counts_replace_ambiguous_text(self):
        prompt, serves = '\n@TOS-EVENT\t1\tready\tprompt\r\n', '\nAdam serves\n'
        self.assertTrue(run_kernel.ready_for_keys('prompt prompt' + serves, ('prompt', 2)))
        self.assertFalse(run_kernel.ready_for_keys('prompt prompt' + serves + prompt, ('prompt', 2)))
        self.assertTrue(run_kernel.ready_for_keys(prompt * 2 + serves, ('prompt', 2)))
        self.assertFalse(run_kernel.ready_for_keys(prompt * 2 + serves, ('desktop', 1)))

    def test_typing_waits_for_the_end_of_start_os(self):
        # #184: both terminals prompt inside StartUpTasks, which then moves the focus; "Adam serves" ends it.
        prompt = '\n@TOS-EVENT\t1\tready\tprompt\r\n'
        self.assertFalse(run_kernel.ready_for_keys(prompt * 2, ('prompt', 2)))
        self.assertTrue(run_kernel.ready_for_keys('prompt prompt Adam serves', ('prompt', 2)))
        self.assertTrue(run_kernel.ready_for_keys(prompt * 2 + 'Adam serves\n', ('prompt', 2)))
        ad5 = '\n@TOS-EVENT\t1\tready\tad5\n'
        self.assertTrue(run_kernel.ready_for_keys(ad5, ('ad5', 1)))   # no StartOS.HC, no "Adam serves"

    def test_bad_or_limited_protocol_never_falls_back_to_text(self):
        prompt = '\n@TOS-EVENT\t1\tready\tprompt\n'
        for suffix in ('\n@TOS-EVENT\t2\tready\tprompt\n',
                       '\n@TOS-EVENT\t1\tready\tprompt',
                       '\n' + 'x' * 1025 + '\n' + prompt * 2,
                       prompt + 'x' * run_kernel.guest_events.MAX_SERIAL_BYTES):
            text = 'prompt prompt' + suffix
            self.assertFalse(run_kernel.ready_for_keys(text, ('prompt', 2)))


class SerialEvidence(Fixture):
    """Actual run()/manifest path with disposable replay inputs and no executable VM."""
    READY = b'@TOS-EVENT\t1\tready\tdesktop\r\n'
    SERVES = b'serial log ready\nAdam serves\n'   # StartOS.HC has finished, so typing may start (#184)

    def run_record(self, data=b'prompt\n', mode='exit', exit_code=0, keys='x', on_key=None, finish_after=None,
                   ps2_flow=False):
        rec = self.recorded()
        old = self.manifest('rec')
        old['timeout'] = 0  # The timeout fixture never sleeps or enters the live loop.
        old['finish_after'] = finish_after
        if ps2_flow:
            old['ps2_flow'] = True
        if mode == 'keys':
            old.update(timeout=1, keys=keys)
        with open(os.path.join(rec, 'run.json'), 'w') as f:
            json.dump(old, f)
        owner = self

        class Process:
            def __init__(self, args, cwd, **kw):
                if mode == 'launch-error':
                    raise FileNotFoundError('fixture launch failed')
                log = next(a[5:] for a in args if a.startswith('file:') and a.endswith('serial.log'))
                if data is not None:
                    put(os.path.join(cwd, log), data)
                self.returncode = None if mode in ('timeout', 'control-error', 'keys') else exit_code
                self.log_path = os.path.join(cwd, log)
                if '-trace' in args and mode != 'missing-trace':
                    path = args[args.index('-trace') + 1].split('file=')[1]
                    put(os.path.join(cwd, path), b'ps2_keyboard_event k\nps2_read_data k\n' * 4)
                self.stdin = io.StringIO()
                if ps2_flow:
                    qmp = os.path.join(os.path.dirname(self.log_path), 'qmp.log')
                    write = self.stdin.write

                    def respond(raw):
                        request = json.loads(raw)
                        line = request.get('arguments', {}).get('command-line', '') + '\n'
                        result = on_key(self.log_path, line) if on_key else ''
                        with open(qmp, 'a', newline='\n') as f:
                            if line.startswith('i /b'):
                                # Another request's empty status must not override our busy reply.
                                f.write('{"id":-1,"return":"portb[0x0064] = 0x18"}\n')
                            f.write(json.dumps({'id': request['id'], 'return': result or ''}) + '\n')
                            if line == 'sendkey ret\n':
                                with open(os.path.join(os.path.dirname(self.log_path), 'ps2.trace'), 'ab') as trace:
                                    trace.write(b'ps2_keyboard_event k lnx 28 down 1\nps2_read_data k\n'
                                                b'pckbd_kbd_read_data 0x1c\n')
                                    trace.write(getattr(owner, 'final_bytes', b''))
                                reason = getattr(owner, 'reason', 'guest-reset')
                                f.write(json.dumps({'event': 'SHUTDOWN', 'data': {
                                    'guest': reason == 'guest-reset', 'reason': reason}}) + '\n')
                                self.exiting = True
                                if getattr(owner, 'buffered_exit', False):
                                    self.returncode = 0
                        return write(line)
                    self.stdin.write = respond
                elif on_key:   # the guest's answer to a typed key, appended to the serial log
                    write = self.stdin.write
                    self.stdin.write = lambda s: (on_key(os.path.join(cwd, log), s), write(s))[1]
                if mode == 'control-error':
                    self.stdin.write = mock.Mock(side_effect=BrokenPipeError('fixture monitor failed'))
                self.killed = False
                self.polls = 0
                owner.process = self

            def poll(self):
                return self.returncode

            def wait(self, timeout):
                if self.returncode is None:
                    self.returncode = 0

            def kill(self):
                self.killed = True
                self.returncode = -9

        with mock.patch.object(run_kernel, 'source', return_value={'head': 'fixture'}), \
                mock.patch.object(run_kernel.subprocess, 'Popen', Process):
            try:
                self.text = run_kernel.run(replay=rec)
            finally:
                name = next(n for n in os.listdir(self.runs) if n not in ('rec', '.lock'))
                self.record = self.manifest(name)
                self.log = os.path.join(self.runs, name, 'serial.log')
        return self.record['guest_events']

    def assert_raw_result(self, data, exit_code=0, timed_out=False):
        self.assertEqual(self.text, data.decode('latin-1'))
        with open(self.log, 'rb') as f:
            self.assertEqual(f.read(), data)
        result = self.record['result']
        self.assertEqual(result['qemu_exit'], exit_code)
        self.assertEqual(result['timed_out'], timed_out)
        self.assertEqual(result['serial_bytes'], len(data))
        self.assertEqual(result['serial_sha256'], run_kernel.sha256(self.log))

    def test_actual_key_injection_prefers_structured_readiness(self):
        prompt = b'\n@TOS-EVENT\t1\tready\tprompt\r\n'
        cases = [(b'prompt\nprompt\n', True),
                 (b'prompt\nprompt\n' + prompt, False),
                 (prompt * 2, True),
                 (b'prompt\nprompt\n@TOS-EVENT\t2\tready\tprompt\n', False),
                 (b'prompt\nprompt\n@TOS-EVENT\t1\tready\tprompt', False)]
        for data, expected in cases:
            with self.subTest(data=data):
                self.assertEqual(self.keys_run(data, 'x'), ['sendkey x'] if expected else [])
                self.assertEqual(self.record['result']['keys_typed'], expected)
                shutil.rmtree(self.runs)

    def test_frame_requires_order_complete_line_and_input(self):
        frame = b'win screen hash 0123456789abcdef\r\n'
        data = b'prompt\nprompt\n' + frame + b'done\r\n'
        self.assertFalse(run_kernel.final_frame(data.decode(), 'done'))
        self.assertFalse(run_kernel.final_frame((data + frame[:-1]).decode(), 'done'))
        self.assertFalse(run_kernel.final_frame('done later\n' + frame.decode(), 'done'))
        self.assertEqual(self.keys_run(data, 'x', later=[(0.5, frame)], finish_after='done'), ['sendkey x'])
        self.assertFalse(self.record['result']['timed_out'])
        self.assertIn('quit', self.process.stdin.getvalue())
        shutil.rmtree(self.runs)
        with self.assertRaisesRegex(SystemExit, 'no final frame'):
            self.keys_run(data, 'x', finish_after='done')
        self.assertEqual(self.record['result']['failed_stage'], 'result')

    def test_matrix_requires_reset_after_result(self):
        log = '\n'.join(test_kernel.BRING_UP + test_kernel.TASKS) + '\ntick: 100 jiffies in 100 ms\nsleep: 50 ms took 50 jiffies\n'
        reset = 'reset: keyboard controller\n'
        with mock.patch.dict(os.environ), mock.patch.object(sys, 'stdout', io.StringIO()), \
                mock.patch.object(run_kernel, 'run') as run:
            run.return_value = log + reset
            test_kernel.boot('matrix', '-m 256', '')
            self.assertTrue(run.call_args.kwargs['ps2_flow'])
            for bad in (log, '392\n' + reset + log, log + 'reset: no ACPI reset register\n', log + reset.rstrip(),
                        log.replace('\n42\n', '\n142\n') + reset, log.replace('392', '1392') + reset,
                        log.replace('\n42\n', '\n') + reset, log.replace('392', '39') + reset,
                        log.replace('42\n392', '392\n42') + reset):
                run.return_value = bad
                with self.assertRaisesRegex(SystemExit, 'missing or incomplete line'):
                    test_kernel.boot('matrix', '-m 256', '')

    def test_matrix_requires_clean_guest_reset(self):
        def answer(log, line):
            return 'portb[0x0064] = 0x18' if line.startswith('i /b') else ''
        for self.reason, self.exit_status in (('guest-reset', None), ('guest-reset', 17),
                                              ('host-qmp-quit', 0), ('guest-shutdown', 0)):
            with self.assertRaisesRegex(SystemExit, 'no clean QEMU guest reset'):
                self.keys_run(self.prompt(1) + self.prompt(2) + b'42\n392\nreset: keyboard controller\n',
                              '\n', on_key=answer, ps2_flow=True)
            self.assertEqual(self.record['result']['failed_stage'], 'result')
            shutil.rmtree(self.runs)

    def test_ps2_command_cannot_supply_shift_release(self):
        path = os.path.join(self.root, 'ps2.trace')
        shift = (b'ps2_keyboard_event k lnx 42 down 1\nps2_read_data k\npckbd_kbd_read_data 0x2a\n'
                 b'ps2_keyboard_event k lnx 42 down 0\n')
        for event in (b'ps2_kbd_reset k', b'ps2_reset_keyboard k', b'ps2_write_keyboard k val 255',
                      b'pckbd_kbd_write_command 0xd2'):
            put(path, shift + event + b'\nps2_read_data k\npckbd_kbd_read_data 0xaa\n')
            with self.assertRaisesRegex(SystemExit, 'command or reset'):
                run_kernel.ps2_drained(path, 0, 1)

    def test_ps2_status_boundary(self):
        path = os.path.join(self.root, 'ps2.trace')
        chord = (b'ps2_keyboard_event k lnx 33 down 1\nps2_read_data k\npckbd_kbd_read_data 0x21\n'
                 b'ps2_keyboard_event k lnx 33 down 0\nps2_read_data k\npckbd_kbd_read_data 0xa1\n')
        reset = (b'ps2_write_keyboard k val 255\nps2_read_data k\npckbd_kbd_read_data 0xfa\n'
                 b'ps2_read_data k\npckbd_kbd_read_data 0xaa\n')
        parse = run_kernel.ps2_drained
        for split in (0, 8, len(reset)):
            put(path, chord)
            monitor = mock.Mock()
            monitor.process.poll.return_value = None

            def after_eof(*args):
                result = parse(*args)
                if args[1] == 0:
                    with open(path, 'ab') as f:
                        f.write(reset[:split])
                return result

            def status(command):
                with open(path, 'ab') as f:
                    f.write(reset[split:])
                return 'portb[0x0064] = 0x18'

            monitor.command.side_effect = status
            with mock.patch.object(run_kernel, 'ps2_drained', after_eof), \
                    self.assertRaisesRegex(SystemExit, 'command or reset'):
                run_kernel.ps2_wait(monitor, path, (0, 1), run_kernel.time.monotonic() + 1)

    def test_matrix_final_return(self):
        def answer(log, line):
            return 'portb[0x0064] = 0x18' if line.startswith('i /b') else ''

        def finish():
            return self.keys_run(self.prompt(1) + self.prompt(2), '\n', on_key=answer, ps2_flow=True)

        self.buffered_exit = True
        self.final_bytes = b'pckbd_kbd_write_command 0xfe\n'
        self.assertEqual(finish(), ['sendkey ret'])
        for self.final_bytes in (b'ps2_kbd_reset k\n', b'ps2_write_key'):
            shutil.rmtree(self.runs)
            with self.assertRaisesRegex(SystemExit, 'PS/2 trace'):
                finish()

    def test_matrix_late_exit(self):
        self.exit_at = 1.15
        with self.assertRaisesRegex(SystemExit, 'no clean QEMU guest reset'):
            self.keys_run(self.prompt(1) + self.prompt(2), '\n', ps2_flow=True,
                          on_key=lambda log, line: 'portb[0x0064] = 0x18' if line.startswith('i /b') else '')
        self.assertLessEqual(self.elapsed, 1.0)

    def test_ps2_read_order(self):
        path = os.path.join(self.root, 'ps2.trace')
        make = b'ps2_keyboard_event k lnx 33 down 1\n'
        release = b'ps2_keyboard_event k lnx 33 down 0\n'
        read = b'ps2_read_data k\npckbd_kbd_read_data 0x21\n'
        up = b'ps2_read_data k\npckbd_kbd_read_data 0xa1\n'
        for extra in (read, up, b'ps2_read_data k\npckbd_kbd_read_data 0xfa\n'):
            # An extra read before break cannot consume the break or stall a later valid read.
            data = make + read + extra + release
            for suffix in (b'', up[:-1], up.replace(b'data k', b'data mouse')):
                put(path, data + suffix)
                self.assertFalse(run_kernel.ps2_drained(path, 0, 1))
            put(path, data + up)
            self.assertTrue(run_kernel.ps2_drained(path, 0, 1))
        put(path, make + release + up)
        self.assertFalse(run_kernel.ps2_drained(path, 0, 1))

    def test_ps2_trace_unavailable(self):
        with self.assertRaisesRegex(SystemExit, 'did not create the PS/2 trace'):
            self.run_record(ps2_flow=True, on_key=None, mode='missing-trace')
        self.assertEqual(self.record['result']['failed_stage'], 'keys')
        shutil.rmtree(self.runs)
        for when in ('ready', 'mid-chord'):
            def remove_trace(log, line):
                path = os.path.join(os.path.dirname(log), 'ps2.trace')
                if (line.startswith('trace-event') and when == 'ready') or line.startswith('sendkey'):
                    os.remove(path)
                elif line.startswith('i /b'):
                    return 'portb[0x0064] = 0x18'
            with self.assertRaisesRegex(SystemExit, 'PS/2 trace unavailable'):
                self.keys_run(self.prompt(1) + self.prompt(2), 'Fx', on_key=remove_trace, ps2_flow=True)
            self.assertEqual(self.record['result']['failed_stage'], 'keys')
            shutil.rmtree(self.runs)

    def test_ps2_flow(self):
        start = self.prompt(1) + self.prompt(2)
        sent = ['sendkey shift-f', 'sendkey ret']

        def answer(log, line):
            with open(os.path.join(os.path.dirname(log), 'ps2.trace'), 'ab') as f:
                if line == 'i /b 0x64\n':
                    f.write(b'pckbd_kbd_read_status 0x18\n')
                    return 'portb[0x0064] = 0x19' if busy else 'portb[0x0064] = 0x18'
                elif line == 'sendkey shift-f\n':
                    for key in (42, 33, 161, 170):
                        f.write(b'ps2_keyboard_event k lnx %d down %d\n' % (key & 127, key < 128))
                        if key != 170 or drained:
                            f.write(b'ps2_read_data k\npckbd_kbd_read_data 0x%02x\n' % key)

        self.assertEqual(self.keys_run(start, 'F\n'), sent)
        self.assertNotIn('-trace', self.record['qemu']['args'])
        shutil.rmtree(self.runs)
        busy, drained = True, True
        with self.assertRaisesRegex(SystemExit, 'PS/2 trace did not drain'):
            self.keys_run(start, 'F\n', on_key=answer, ps2_flow=True)
        self.assertNotIn('sendkey', self.process.stdin.getvalue())
        shutil.rmtree(self.runs)
        busy = False
        self.assertEqual(self.keys_run(start, 'F\n', on_key=answer, ps2_flow=True), sent)
        self.assertTrue(self.record['ps2_flow'])
        shutil.rmtree(self.runs)
        drained = False
        with self.assertRaisesRegex(SystemExit, 'PS/2 trace did not drain'):
            self.keys_run(start, 'F\n', on_key=answer, ps2_flow=True)
        self.assertEqual(self.record['result']['failed_stage'], 'keys')
        self.assertAlmostEqual(self.elapsed, 1, delta=0.011)
        self.assertEqual([s for s in self.process.stdin.getvalue().splitlines() if s.startswith('sendkey')], sent[:1])

    def keys_run(self, data, keys, on_key=None, later=(), serves=True, finish_after=None, ps2_flow=False):
        """A live fake QEMU on a fake clock that only sleeping advances; the run's deadline is at 1.0. `later`
        holds (time, bytes) appended to the serial log once the clock reaches the time. Returns the sent keys."""
        clock, later = [0.0], list(later)

        def sleep(seconds):
            clock[0] += seconds
            self.elapsed = clock[0]
            if getattr(self.process, 'exiting', False) and clock[0] >= getattr(self, 'exit_at', 0):
                self.process.returncode = getattr(self, 'exit_status', 0)
            while later and clock[0] >= later[0][0]:
                with open(self.process.log_path, 'ab') as f:
                    f.write(later.pop(0)[1])
        with mock.patch.object(run_kernel.time, 'sleep', sleep), \
                mock.patch.object(run_kernel.time, 'monotonic', lambda: clock[0]):
            self.run_record(self.SERVES * serves + data, mode='keys', keys=keys, on_key=on_key,
                            finish_after=finish_after, ps2_flow=ps2_flow)
        return [k for k in self.process.stdin.getvalue().splitlines() if k.startswith('sendkey')]

    @staticmethod
    def prompt(task):
        return (f'@TOS-EVENT\t1\tdiagnostic\tinfo\tprompt.task\t{task}\r\n'
                '@TOS-EVENT\t1\tready\tprompt\r\n').encode()

    @staticmethod
    def opened(task):
        return f'@TOS-EVENT\t1\tdiagnostic\tinfo\tctrlaltt.task\t{task}\r\n'.encode()

    def answer(self, *tasks, prompts=True):
        """Each <CTRL-ALT-T> names the next task number of `tasks` as the terminal it opened; with `prompts`, that
        terminal prompts at once."""
        tasks = list(tasks)

        def on_key(log, line):
            if line == 'sendkey ctrl-alt-t\n' and tasks:
                task = tasks.pop(0)
                with open(log, 'ab') as f:
                    f.write(self.opened(task) + (self.prompt(task) if prompts else b''))
        return on_key

    def test_keys_after_ctrl_alt_t_wait_for_the_new_terminal(self):
        # #184, I47: the rest of the keys go to the terminal <CTRL-ALT-T> opened, only after its own prompt.
        start = self.prompt(1) + self.prompt(2)
        both = ['sendkey ctrl-alt-t', 'sendkey x']
        self.assertEqual(self.keys_run(start, '\x14x', on_key=self.answer(3)), both)
        self.assertTrue(self.record['result']['keys_typed'])
        shutil.rmtree(self.runs)
        # The exact task prompts late, before the deadline, after a background terminal's first prompt.
        self.assertEqual(self.keys_run(start, '\x14x', on_key=self.answer(9, prompts=False),
                                       later=[(0.4, self.prompt(8)), (0.6, self.prompt(9))]), both)
        shutil.rmtree(self.runs)
        # The terminal prompts before the kernel names it.
        self.assertEqual(self.keys_run(start, '\x14x', later=[(0.4, self.prompt(9)), (0.6, self.opened(9))]),
                         both)
        shutil.rmtree(self.runs)
        # Kernels that name no terminal: one more prompt is enough.
        legacy = b'@TOS-EVENT\t1\tready\tprompt\r\n'
        self.assertEqual(self.keys_run(legacy * 2, '\x14x', later=[(0.6, legacy)]), both)
        shutil.rmtree(self.runs)

    def test_no_key_before_adam_serves(self):
        # #184: both terminals prompted, but StartOS.HC never ended: nothing is typed until the deadline.
        self.assertEqual(self.keys_run(self.prompt(1) + self.prompt(2), '\x14x', serves=False), [])
        self.assertFalse(self.record['result']['keys_typed'])
        self.assertTrue(self.record['result']['timed_out'])

    def test_typing_that_stops_half_way_fails_the_run(self):
        start = self.prompt(1) + self.prompt(2)
        cases = {'old terminal prompts again': ('\x14x', self.answer(3, prompts=False), [(0.6, self.prompt(1))]),
                 'background terminal prompts first': ('\x14x', self.answer(3, prompts=False),
                                                       [(0.6, self.prompt(9))]),
                 'unnamed terminal prompts': ('\x14x', None, [(0.6, self.prompt(9))]),
                 'new prompt after the deadline': ('\x14x', self.answer(3, prompts=False),
                                                   [(1.2, self.prompt(3))]),
                 'final terminal never prompts': ('\x14x\x14y', self.answer(3, 4, prompts=False),
                                                  [(0.4, self.prompt(3))])}
        for name, (keys, on_key, later) in cases.items():
            with self.subTest(name), self.assertRaises(SystemExit) as caught:
                self.keys_run(start, keys, on_key=on_key, later=later)
            self.assertIn('no prompt from the terminal', str(caught.exception))
            self.assertEqual(self.record['result']['failed_stage'], 'keys')
            sent = [k for k in self.process.stdin.getvalue().splitlines() if k.startswith('sendkey')]
            self.assertEqual(sent, ['sendkey ctrl-alt-t', 'sendkey x', 'sendkey ctrl-alt-t']
                             if keys == '\x14x\x14y' else ['sendkey ctrl-alt-t'])
            self.assertTrue(self.process.killed)
            shutil.rmtree(self.runs)

    def test_no_key_is_sent_after_the_deadline(self):
        # The first key waits 0.2 for readiness; a later key whose turn comes after the deadline fails the run.
        start = self.prompt(1) + self.prompt(2)
        with self.assertRaises(SystemExit) as caught:
            self.keys_run(start, 'x' * 10)
        self.assertIn('deadline', str(caught.exception))
        self.assertEqual(self.record['result']['failed_stage'], 'keys')
        sent = [k for k in self.process.stdin.getvalue().splitlines() if k.startswith('sendkey')]
        self.assertEqual(len(sent), 6)   # sent at 0.2, 0.35, ... 0.95; the seventh turn is at 1.1

    def test_a_joined_wait_takes_its_lines_in_either_order(self):
        # #693: the supervisor's install line can come before or after the build's line; the key after waits for both.
        start = self.prompt(1) + self.prompt(2)
        keys = '\x05sup start\nx\x05build built\x1fsup installed\ny\x05sup Fixed exit\nz'
        for order in (b'build built: A\r\nsup installed 0\r\n', b'sup installed 0\r\nbuild built: A\r\n'):
            with self.subTest(order):
                sent = self.keys_run(start, keys, later=[(0.4, b'sup start\r\n'), (0.6, order),
                                                         (0.8, b'sup Fixed exit 7\r\n')])
                self.assertEqual(sent, ['sendkey x', 'sendkey y', 'sendkey z'])
                shutil.rmtree(self.runs)
        # A missing line, or one before the previous wait's line, holds the keys until the deadline.
        for log in (b'sup start\r\nbuild built: A\r\n', b'sup installed 0\r\nsup start\r\nbuild built: A\r\n'):
            with self.subTest(log), self.assertRaisesRegex(SystemExit, "before 'sup installed' was seen"):
                self.keys_run(start, keys, later=[(0.4, log)])
            self.assertEqual(self.record['result']['failed_stage'], 'keys')
            self.assertEqual([k for k in self.process.stdin.getvalue().splitlines() if k.startswith('sendkey')],
                             ['sendkey x'])
            shutil.rmtree(self.runs)

    def test_ad17_local_takes_the_build_and_install_lines_in_either_order(self):
        import test_ad17_local as ad17l
        wants = ['edit bye', ('build built: ', 'sup installed Fixed 0'), 'sup Fixed exit 7']
        for lines in (['edit bye', 'build built: A', 'sup installed Fixed 0', 'sup Fixed exit 7'],
                      ['edit bye', 'sup installed Fixed 0', 'build built: A', 'sup Fixed exit 7']):
            fails = []
            ad17l.ordered(fails, lines, wants)
            self.assertEqual(fails, [])
        for lines, missing in ((['edit bye', 'build built: A', 'sup Fixed exit 7'], 'sup installed Fixed 0'),
                               (['sup installed Fixed 0', 'edit bye', 'build built: A', 'sup Fixed exit 7'],
                                'sup installed Fixed 0'),
                               (['edit bye', 'build built: A', 'sup Fixed exit 7', 'sup installed Fixed 0'],
                                'sup Fixed exit 7')):
            fails = []
            ad17l.ordered(fails, lines, wants)
            self.assertEqual(fails, [f'missing or out of order: {missing}'])

    def test_valid_fragmented_events_recorded_once_without_changing_raw_result(self):
        # The marker crosses the recorder's 4096-byte read boundary.
        data = (b'\n' * 4093 + self.READY
                + b'@TOS-EVENT\t1\tdiagnostic\terror\tboot.test\tfixture only\n'
                + b'@TOS-EVENT\t1\ttest\tmem.copy\tfail\n')
        evidence = self.run_record(data)
        self.assert_raw_result(data)
        self.assertEqual(evidence['schema'], 1)
        self.assertTrue(evidence['serial_present'])
        self.assertIsNone(evidence['error'])
        self.assertIsNone(evidence['limit'])
        self.assertEqual(evidence['events'], [
            {'version': 1, 'kind': 'ready', 'stage': 'desktop'},
            {'version': 1, 'kind': 'diagnostic', 'level': 'error', 'code': 'boot.test',
             'message': 'fixture only'},
            {'version': 1, 'kind': 'test', 'name': 'mem.copy', 'outcome': 'fail'}])
        self.assertEqual(evidence['counters'], {
            'bytes_seen': len(data), 'lines_seen': 4096, 'events_seen': 3,
            'ignored_lines': 4093, 'malformed_lines': 0, 'oversized_lines': 0, 'truncated_lines': 0})
        self.assertNotIn('accepted', self.record)
        self.assertNotIn('accepted', evidence)

    def test_legacy_no_event_and_empty_serial_runs(self):
        for data in (b'prompt\nprompt\nserial log ready\n', b''):
            with self.subTest(data=data):
                # Separate run directories allow one recorder per stream.
                evidence = self.run_record(data)
                self.assert_raw_result(data)
                self.assertEqual(evidence['events'], [])
                self.assertTrue(evidence['serial_present'])
                self.assertIsNone(evidence['error'])
                self.assertEqual(evidence['counters']['bytes_seen'], len(data))
                shutil.rmtree(self.runs)

    def test_malformed_oversized_and_truncated_evidence_is_retained(self):
        data = (b'@TOS-EVENT\t2\tready\tdesktop\n'
                + b'x' * 1025 + self.READY + self.READY
                + b'@TOS-EVENT\t1\ttest\tunfinished\tpass')
        evidence = self.run_record(data)
        self.assert_raw_result(data)
        self.assertEqual(len(evidence['events']), 1)
        for counter in ('malformed_lines', 'oversized_lines', 'truncated_lines'):
            self.assertEqual(evidence['counters'][counter], 1)
        self.assertEqual(evidence['counters']['events_seen'], 1)
        self.assertIsNone(evidence['limit'])

    def test_each_budget_is_recorded_without_changing_runner_outcome(self):
        ge = run_kernel.guest_events
        cases = [('events', self.READY * (ge.MAX_EVENTS + 1), ge.MAX_EVENTS),
                 ('lines', b'\n' * (ge.MAX_LINES + 1) + self.READY, 0),
                 ('bytes', b'x' * (ge.MAX_SERIAL_BYTES + 1) + self.READY, 0)]
        for reason, data, count in cases:
            with self.subTest(reason=reason):
                evidence = self.run_record(data)
                self.assert_raw_result(data)
                self.assertEqual(evidence['limit'], reason)
                self.assertEqual(len(evidence['events']), count)
                self.assertLessEqual(evidence['counters']['bytes_seen'], ge.MAX_SERIAL_BYTES)
                self.assertIsNone(evidence['error'])
                shutil.rmtree(self.runs)

    def test_failed_launch_has_missing_serial_evidence_and_original_error(self):
        with self.assertRaisesRegex(FileNotFoundError, 'fixture launch failed'):
            self.run_record(mode='launch-error')
        self.assertEqual(self.record['result']['failed_stage'], 'launch')
        evidence = self.record['guest_events']
        self.assertFalse(evidence['serial_present'])
        self.assertEqual(evidence['events'], [])
        self.assertEqual(evidence['counters']['bytes_seen'], 0)
        self.assertIsNone(evidence['error'])

    def test_timeout_still_quits_and_records_events(self):
        evidence = self.run_record(self.READY, mode='timeout')
        self.assert_raw_result(self.READY, timed_out=True)
        self.assertEqual(self.process.stdin.getvalue(), 'quit\n')
        self.assertEqual(len(evidence['events']), 1)

    def test_pool_stop_kills_the_running_boot_and_records_it(self):
        run_kernel.STOP.set()
        self.addCleanup(run_kernel.STOP.clear)
        with self.assertRaisesRegex(KeyboardInterrupt, 'stopped by the boot pool'):
            self.run_record(b'boot\n', mode='keys')
        self.assertTrue(self.process.killed)
        self.assertEqual(self.record['result']['failed_stage'], 'run')

    def test_control_error_still_kills_and_preserves_original_error(self):
        with self.assertRaisesRegex(BrokenPipeError, 'fixture monitor failed'):
            self.run_record(self.READY, mode='control-error')
        self.assertTrue(self.process.killed)
        self.assertEqual(self.record['result']['failed_stage'], 'run')
        self.assertEqual(len(self.record['guest_events']['events']), 1)

    def test_nonzero_exit_and_missing_log_semantics_are_preserved(self):
        evidence = self.run_record(self.READY, exit_code=7)
        self.assert_raw_result(self.READY, exit_code=7)
        self.assertEqual(len(evidence['events']), 1)
        shutil.rmtree(self.runs)
        with self.assertRaisesRegex(SystemExit, 'QEMU wrote no serial log'):
            self.run_record(data=None)
        self.assertEqual(self.record['result']['failed_stage'], 'result')
        self.assertFalse(self.record['guest_events']['serial_present'])

    def test_decoder_failure_never_masks_exit_timeout_or_original_failure(self):
        for mode in ('exit', 'timeout', 'launch-error', 'control-error'):
            with self.subTest(mode=mode), mock.patch.object(
                    run_kernel.guest_events, 'Decoder', side_effect=RuntimeError('recording broken')):
                if mode in ('exit', 'timeout'):
                    evidence = self.run_record(self.READY, mode=mode)
                    self.assert_raw_result(self.READY, timed_out=(mode == 'timeout'))
                else:
                    error = FileNotFoundError if mode == 'launch-error' else BrokenPipeError
                    with self.assertRaises(error):
                        self.run_record(self.READY, mode=mode)
                    evidence = self.record['guest_events']
                self.assertEqual(evidence['error'], 'RuntimeError: recording broken')
                self.assertIsNone(evidence['counters'])
                shutil.rmtree(self.runs)

    def test_decoding_interrupt_still_writes_the_original_result(self):
        for mode in ('exit', 'launch-error'):
            with self.subTest(mode=mode), mock.patch.object(
                    run_kernel.guest_events, 'Decoder', side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    self.run_record(self.READY, mode=mode)
                result = self.record['result']
                if mode == 'exit':
                    self.assertEqual(result['qemu_exit'], 0)
                else:
                    self.assertEqual(result['failed_stage'], 'launch')
                    self.assertEqual(result['error'], 'FileNotFoundError: fixture launch failed')
                shutil.rmtree(self.runs)

    def test_feed_and_finish_failures_are_diagnostics_not_runner_failures(self):
        for method in ('feed', 'finish'):
            with self.subTest(method=method), mock.patch.object(
                    run_kernel.guest_events.Decoder, method, side_effect=ValueError('x' * 2000)):
                evidence = self.run_record(self.READY)
                self.assert_raw_result(self.READY)
                self.assertEqual(len(evidence['error']), 512)
                self.assertTrue(evidence['error'].startswith('ValueError: '))
                shutil.rmtree(self.runs)

    def test_recording_reads_are_bounded_and_read_errors_preserve_partial_evidence(self):
        original = run_kernel.record_guest_events
        real_open = open
        ge = run_kernel.guest_events
        data = self.READY + b'x' * (2 * ge.MAX_SERIAL_BYTES)
        for fail_read in (False, True):
            requests, received = [], []

            @contextmanager
            def tracked_open(path, mode):
                with real_open(path, mode) as serial:
                    class Reader:
                        def read(inner, size):
                            self.assertGreater(size, 0)
                            self.assertLessEqual(size, 4096)
                            requests.append(size)
                            if fail_read and len(requests) == 2:
                                raise OSError('fixture serial read failed')
                            chunk = serial.read(size)
                            received.append(len(chunk))
                            return chunk
                    yield Reader()

            def instrument(run_dir, manifest):
                with mock.patch('builtins.open', side_effect=tracked_open):
                    original(run_dir, manifest)

            with self.subTest(fail_read=fail_read), mock.patch.object(
                    run_kernel, 'record_guest_events', side_effect=instrument):
                evidence = self.run_record(data)
                self.assert_raw_result(data)
                self.assertEqual(len(evidence['events']), 1, evidence)
                self.assertLessEqual(sum(received), ge.MAX_SERIAL_BYTES)
                if fail_read:
                    self.assertEqual(evidence['error'], 'OSError: fixture serial read failed')
                    self.assertEqual(evidence['counters']['bytes_seen'], 4096)
                    self.assertEqual(evidence['counters']['truncated_lines'], 1)
                else:
                    self.assertIsNone(evidence['error'])
                    self.assertEqual(evidence['limit'], 'bytes')
                    self.assertEqual(sum(received), ge.MAX_SERIAL_BYTES)
                shutil.rmtree(self.runs)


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
