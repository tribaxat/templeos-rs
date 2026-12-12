"""Host-only AD20 smoke harness checks. No QEMU, network, Claude CLI or user credentials."""
import os
import sys
import unittest
from unittest.mock import patch, mock_open

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import test_ad20_product as product  # noqa: E402


P = product.P
EXCHANGE = ' inference remote model fixture at claude-bridge.internal:1234'
PASS = '\n'.join([
    'modern counts start: files 0 handles 0 channels 0 queued 0',
    'sup stage create', 'sup create setup ready', 'ready ad20', 'panel start Find', P + 'work new Find',
    P + 'exchange 1' + EXCHANGE, P + 'tool 1 build Find 1 location local',
    'panel confirm? Find', 'panel confirmed Find', 'sup install 0', P + 'exchange 2' + EXCHANGE,
    P + 'work done complete', 'panel view Status done', 'sup AgentPanel exit 0', 'shell launch Find',
    'sup started Find', 'sup Find exit 2', 'sup export Find 123', 'sup stage create done, next reboot',
    'proc 1 exit 0', 'modern: every process has ended', 'modern counts end: files 0 handles 0 channels 0 queued 0',
])


class Smoke(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch('builtins.print'))
        self.enterContext(patch('builtins.open', mock_open(read_data='ca')))
        self.build = self.enterContext(patch.object(product, 'build'))
        self.setup = self.enterContext(patch.object(product, 'setup'))
        self.scrub = self.enterContext(patch.object(product.ui, 'scrub'))
        self.boot = self.enterContext(patch.object(product, 'boot', return_value=(PASS, product.ROOT)))
        self.package = self.enterContext(patch.object(product, 'check_package', return_value=[]))
        self.listener = self.enterContext(patch.object(product.claude_bridge, 'Bridge')).return_value
        self.listener.port = 1234
        self.listener.log = ['served', 'served']
        self.listener.stop.return_value = True
        self.listener.start.side_effect = lambda: setattr(self, 'active', self.listener.token)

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
        self.boot.return_value = PASS + '\npanel confirm? Find', product.ROOT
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
