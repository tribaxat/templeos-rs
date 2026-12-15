"""Host-only AD20 smoke harness checks. No QEMU, network, Claude CLI or user credentials."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_ad20_product as product  # noqa: E402


P = product.P
EXCHANGE = ' inference remote model fixture at claude-bridge.internal:1234'
HALT = '@TOS-EVENT\t1\tdiagnostic\tinfo\ttermination.halt\thalt requested'
PASS = '\n'.join([
    '@TOS-EVENT\t1\tready\tad20',
    'modern counts start: files 0 handles 0 channels 0 queued 0',
    'sup stage create', 'sup create setup ready', 'ready ad20', 'panel start Find', P + 'work new Find',
    P + 'exchange 1' + EXCHANGE, P + 'tool 1 build Find 1 location local',
    'panel confirm? Find', 'panel confirmed Find', 'sup install 0', P + 'exchange 2' + EXCHANGE,
    P + 'work done complete', 'panel view Status done', 'sup AgentPanel exit 0', 'shell launch Find',
    'sup started Find', 'sup Find said usage: Find <text>', 'sup Find exit 2',
    'sup export Find 123', 'sup stage create done, next reboot',
    'proc 1 exit 0', 'modern counts end: files 0 handles 0 channels 0 queued 0',
    '@TOS-EVENT\t1\tdiagnostic\tinfo\tproc.end\t1',
    'modern: every process has ended', '', HALT, '',
])


class Smoke(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch('builtins.print'))
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / 'guest').mkdir()
        (self.root / 'guest/Bridge.CA').write_bytes(b'ca')
        self.enterContext(patch.dict(os.environ))
        self.enterContext(patch.object(product, 'OUT', str(self.root)))
        self.enterContext(patch.object(product.claude_bridge, 'DEFAULT_DIR', str(self.root)))
        self.enterContext(patch.object(product.run_kernel, 'RUNS', str(self.root)))
        self.build = self.enterContext(patch.object(product, 'build'))
        self.setup = self.enterContext(patch.object(product, 'setup'))
        self.scrub = self.enterContext(patch.object(product.ui, 'scrub'))
        self.log = PASS
        self.debug_exit = True
        self.result = dict(qemu_exit=1, timed_out=False, keys_typed=True)
        self.boot = self.enterContext(patch.object(product.run_kernel, 'run', side_effect=self.record))
        self.package = self.enterContext(patch.object(product, 'check_package', return_value=[]))
        self.listener = self.enterContext(patch.object(product.claude_bridge, 'Bridge')).return_value
        self.listener.port = 1234
        self.listener.log = ['served', 'served']
        self.listener.stop.return_value = True
        self.listener.start.side_effect = lambda: setattr(self, 'active', self.listener.token)

    def record(self, **kwargs):
        run = self.root / f'20261212-100000-{os.getpid()}-{self.boot.call_count}'
        run.mkdir()
        result = dict(serial_sha256=hashlib.sha256(self.log.encode('latin-1')).hexdigest())
        result.update(self.result)
        (run / 'serial.log').write_bytes(self.log.encode('latin-1'))
        manifest = dict(id=run.name, result=result, qemu=dict(debug_exit=self.debug_exit))
        product.run_kernel.record_guest_events(str(run), manifest)
        (run / 'run.json').write_bytes(json.dumps(manifest).encode())
        return self.log

    def test_default_bridge_follows_profile(self):
        cb = product.codex_bridge
        bp = product.bridge_profile
        cli = self.root / 'codex.exe'
        cli.write_bytes(b'')
        os.environ['CODEX_CLI'] = str(cli)
        self.assertEqual(cb.pick(cb.MODEL), (cb.Bridge, str(cb.DEFAULT), str(cli.resolve())))
        self.assertEqual(cb.pick('claude-sonnet-5-5'), (product.claude_bridge.Bridge, str(self.root), None))
        for name, want in ((None, 'claude-sonnet-5-5'), ('codex', cb.MODEL), ('claude', 'claude-sonnet-5-5')):
            with patch.object(bp, 'STATE', self.root / 'bridge-profile'):
                if name:
                    bp.use(name)
                with patch.object(sys, 'argv', ['x', '--bridge']), patch.object(product, 'real') as real, \
                        patch.object(product.os.path, 'isfile', return_value=True):
                    product.main()
            self.assertEqual(real.call_args.args[0], want)
        os.environ['CODEX_CLI'] = str(self.root / 'missing.exe')
        with self.assertRaises(SystemExit):
            cb.pick(cb.MODEL)

    def smoke(self):
        try:
            return product.real('fixture', 'sdk')
        finally:
            self.listener.stop.assert_called_once()
            key = dict(self.setup.call_args.kwargs['files'])['Bridge.KEY']
            self.assertEqual(key.encode(), self.active)
            self.assertNotEqual(key.encode(), self.listener.token)
            self.scrub.assert_called_once_with(key)

    def test_success(self):
        self.assertEqual(self.smoke(), 0)
        self.package.assert_called_once_with(product.DISK, exact=False)

    def test_launcher_zero_exit(self):
        self.log = PASS.replace('sup Find exit 2', 'sup Find exit 0')
        self.assertEqual(self.smoke(), 0)

    def test_launcher_failure(self):
        for status in ('-114', '-1', '1', '20', '0 cancelled', '2x'):
            with self.subTest(status=status):
                self.log = PASS.replace('sup Find exit 2', 'sup Find exit ' + status)
                self.assertEqual(product.real('fixture', 'sdk'), 1)
        self.package.assert_not_called()

    def test_failed_run_with_complete_text(self):
        self.record()  # old successful run with identical text
        for change in (dict(timed_out=True), dict(qemu_exit=0), dict(qemu_exit=3), dict(keys_typed=False),
                       dict(failed_stage='keys'), dict(serial_sha256='wrong')):
            with self.subTest(change=change):
                self.result = dict(qemu_exit=1, timed_out=False, keys_typed=True)
                self.result.update(change)
                self.assertEqual(product.real('fixture', 'sdk'), 1)
        self.package.assert_not_called()

    def test_wrong_runner_mode(self):
        self.debug_exit = False
        self.assertEqual(self.smoke(), 1)
        self.package.assert_not_called()

    def test_missing_or_untrusted_halt(self):
        for marker in ('', 'proc 1: ' + HALT, HALT.replace('halt requested', 'other'), HALT + '\nmore output'):
            with self.subTest(marker=marker):
                self.log = PASS.replace(HALT, marker)
                self.assertEqual(product.real('fixture', 'sdk'), 1)
        self.package.assert_not_called()

    def test_missing_recorded_event(self):
        with patch.object(product.run_kernel, 'record_guest_events'):
            self.assertEqual(self.smoke(), 1)
        self.package.assert_not_called()

    def test_event_record_must_match_serial(self):
        self.record()
        path = next(self.root.glob('*/run.json'))
        original = path.read_bytes()
        self.assertEqual(product.successful_run(set(), PASS), path.parent)
        for name, alter in (
                ('missing schema', lambda r: r.pop('schema')),
                ('missing counters', lambda r: r.pop('counters')),
                ('missing counter', lambda r: r['counters'].pop('bytes_seen')),
                ('wrong count', lambda r: r['counters'].update(events_seen=2)),
                ('halt only', lambda r: r.update(events=r['events'][-1:])),
                ('missing middle', lambda r: r['events'].pop(1)),
                ('reordered', lambda r: r.update(events=r['events'][1::-1] + r['events'][2:])),
                ('bool schema', lambda r: r.update(schema=True)),
                ('float schema', lambda r: r.update(schema=1.0)),
                ('bool count', lambda r: r['counters'].update(truncated_lines=False)),
                ('float count', lambda r: r['counters'].update(events_seen=3.0)),
                ('bool version', lambda r: r['events'][0].update(version=True)),
                ('float version', lambda r: r['events'][-1].update(version=1.0))):
            with self.subTest(name=name):
                manifest = json.loads(original)
                alter(manifest['guest_events'])
                path.write_bytes(json.dumps(manifest).encode())
                self.assertIsNone(product.successful_run(set(), PASS))

    def test_partial_start(self):
        def fail():
            self.active = self.listener.token
            raise OSError('listener started then failed')

        self.listener.start.side_effect = fail
        with self.assertRaisesRegex(OSError, 'listener started then failed'):
            product.real('fixture', 'sdk')
        self.listener.stop.assert_called_once()
        self.assertNotEqual(self.active, self.listener.token)
        self.setup.assert_not_called()

    def test_stale_manifest(self):
        self.record()
        self.boot.side_effect = None
        self.boot.return_value = PASS
        self.assertEqual(self.smoke(), 1)
        self.package.assert_not_called()

    def test_package_mismatch(self):
        self.package.return_value = ['different exports']
        self.assertEqual(self.smoke(), 1)

    def test_outcomes(self):
        for outcomes in ([], ['served'], ['served'] * 3, ['served', 'cancelled']):
            with self.subTest(outcomes=outcomes):
                self.listener.log = outcomes
                self.listener.stop.reset_mock()
                self.scrub.reset_mock()
                self.assertEqual(self.smoke(), 1)
        self.package.assert_not_called()

    def test_unanswered(self):
        self.log = PASS.replace('sup install 0', 'sup install 0\npanel confirm? Find')
        self.assertEqual(self.smoke(), 1)

    def test_stale_success(self):
        with patch.object(product.ui, 'last_serial', return_value=PASS), \
                patch.object(product.test_install, 'last_run', return_value=product.ROOT):
            for step in (self.setup, self.boot):
                self.listener.stop.reset_mock()
                self.scrub.reset_mock()
                step.side_effect = SystemExit('setup or keys failed')
                with self.assertRaisesRegex(SystemExit, 'setup or keys failed'):
                    self.smoke()
                step.side_effect = None
        self.package.assert_not_called()

    def test_cancel(self):
        self.boot.side_effect = KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            self.smoke()

    def test_stop(self):
        self.listener.stop.return_value = False
        self.assertEqual(self.smoke(), 1)
        self.listener.stop.reset_mock()
        self.scrub.reset_mock()
        self.listener.stop.side_effect = OSError('stop failed')
        with self.assertRaisesRegex(OSError, 'stop failed'):
            self.smoke()

    def test_invalid_model(self):
        with self.assertRaisesRegex(SystemExit, 'invalid bridge model'):
            product.real('bad\nmodel', 'sdk')
        self.build.assert_not_called()
        self.setup.assert_not_called()
        self.listener.start.assert_not_called()


if __name__ == '__main__':
    unittest.main()
