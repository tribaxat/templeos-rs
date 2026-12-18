"""Host-only self-tests of the AD34.6 live harness in test_ad20_release.py (#627): the stage judge,
the spend ledger, the secret scan, the key file check and the host service check. Boots nothing and
calls no provider.

Usage: py -I tools/scripts/test_ad20_live.py
"""
import base64
import math
import os
from pathlib import Path
import re
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as t  # noqa: E402

P = t.P
KEY = 'sk-ant-' + 'Zq7_' * 12


def log(*lines):
    return '\n'.join('proc 1: ' + l for l in lines) + '\n'


def exchange(n, host='api.anthropic.com', model='claude-sonnet-5-5'):
    return f'{P}exchange {n} inference remote model {model} at {host}:443'


class Out(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.old = t.OUT
        t.OUT = Path(self.tmp.name)

    def tearDown(self):
        t.OUT = self.old
        self.tmp.cleanup()


class Judge(Out):
    H = 'api.anthropic.com'
    GOOD = {
        'create': [exchange(1), f'{P}tool 1 patch notes.txt new', f'{P}result 1 success', f'{P}tool 2 build Find 1',
                   f'{P}result 2 success', f'{P}tool 3 test Find', f'{P}result 3 success', 'app install: Find version 1',
                   f'{P}tool 4 launch Find needle', f'{P}result 4 success', f'{P}| notes.txt:1: the needle is here'],
        'fault': [exchange(5), f'{P}tool 5 patch main.rs 0123', f'{P}result 5 success', f'{P}tool 6 build Find 2',
                  f'{P}result 6 success'],
        'repair': [exchange(7), f'{P}tool 7 run Find needle', f'{P}result 7 success', f'{P}tool 8 patch main.rs 4567',
                   f'{P}result 8 success', f'{P}tool 9 build Find 3', f'{P}result 9 success', f'{P}tool 10 test Find',
                   f'{P}result 10 success', 'app install: Find version 2', f'{P}tool 11 launch Find needle',
                   f'{P}result 11 success', f'{P}| notes.txt:1: the needle is here'],
        'offline': [exchange(12), f'{P}work incomplete model error Transport("dns -10")', exchange(13),
                    f'{P}| notes.txt:2: offline check'],
        'ping': [exchange(1, 'api.openai.com', 'gpt-x'), f'{P}say pong'],
        'reboot': [f'{P}model unavailable: locked: Ctrl+K in AgentPanel', f'{P}work incomplete model unavailable'],
    }

    def judge(self, stage, lines, host=H, model=None):
        t.judge_live(stage, log(*lines), host, *([model] if model else []))

    def test_good_stages_pass(self):
        for stage, lines in self.GOOD.items():
            host = 'api.openai.com' if stage == 'ping' else self.H
            self.judge(stage, lines, host, 'gpt-x' if stage == 'ping' else None)

    def test_mutations_fail(self):
        g = self.GOOD
        bad = [
            ('create', [l for l in g['create'] if 'needle is here' not in l], self.H, None),
            ('create', [l.replace('result 3 success', 'result 3 failed') for l in g['create']], self.H, None),
            ('create', g['create'] + [exchange(9, 'evil.example')], self.H, None),
            ('create', g['create'] + [f'{P}tool 9 build Find 1 location remote x'], self.H, None),
            ('fault', g['fault'] + ['app install: Find version 2'], self.H, None),
            ('repair', [l for l in g['repair'] if 'run Find' not in l], self.H, None),
            ('offline', g['offline'] + [f'{P}| notes.txt:3: offline check'], self.H, None),
            ('offline', [l for l in g['offline'] if 'incomplete' not in l], self.H, None),
            ('ping', g['ping'][:1] + [f'{P}say pong pong'], 'api.openai.com', 'gpt-x'),
            ('ping', g['ping'], 'api.openai.com', 'gpt-y'),
            ('ping', g['ping'] + [exchange(2, 'api.openai.com', 'gpt-x')], 'api.openai.com', 'gpt-x'),
            ('reboot', g['reboot'] + [exchange(1)], self.H, None),
            ('reboot', g['reboot'] + [f'{P}native session ready'], self.H, None),
            ('create', g['create'] + [f'{P}model error Failed("Incorrect API key provided: sk-...abcd")'],
             self.H, None),
        ]
        for i, (stage, lines, host, model) in enumerate(bad):
            with self.subTest(i=i, stage=stage), self.assertRaises(SystemExit):
                self.judge(stage, lines, host, model)


class LedgerTest(Out):
    def test_estimate_counts_truncated_lines_as_output_max(self):
        led = t.Ledger('dry', reset=True)
        rows, size = led.estimate(log(exchange(1), f'{P}| ' + 'x' * 300), 0)
        self.assertEqual(rows, [(t.FIRST // 3, t.TOKENS)])
        self.assertEqual(size, len('proc 1: ' + exchange(1)) + t.OUTPUT_MAX)

    def test_totals_persist_and_admit_refuses_past_the_stop(self):
        led = t.Ledger('dry', reset=True)
        led.close('a', log(exchange(1)))
        again = t.Ledger('dry')
        self.assertAlmostEqual(again.total, led.total)
        again.total = t.STOP_USD
        with self.assertRaises(SystemExit):
            again.admit('b')
        again.total = math.nan
        with self.assertRaises(SystemExit):
            again.admit('c')

    def test_admit_reserves_on_disk_and_reset_is_per_provider(self):
        t.Ledger('anthropic', reset=True).close('x', log(exchange(1)))
        led = t.Ledger('dry', reset=True)
        led.admit('a')
        data = led.load()
        self.assertGreater(data['dry'], 0)
        self.assertGreater(data['anthropic'], 0)
        t.Ledger('dry', reset=True)
        self.assertEqual(t.Ledger('anthropic').total, data['anthropic'])
        self.assertFalse((t.OUT / 'spend.tmp').exists())

    def test_corrupt_file_is_refused(self):
        (t.OUT / 'spend.json').write_text('{', newline='\n')
        with self.assertRaises(ValueError):
            t.Ledger('dry')


class Scan(Out):
    def test_every_form_and_alignment_is_found(self):
        raw = KEY.encode()
        forms = [raw, raw.hex().encode(), raw.hex().upper().encode(), KEY.encode('utf-16-le')]
        for k in range(3):
            for enc in (base64.b64encode, base64.urlsafe_b64encode):
                forms.append(enc(b'p' * k + raw))
        for i, data in enumerate(forms):
            path = t.OUT / f'f{i}.bin'
            path.write_bytes(b'head ' + data + b' tail')
            with self.subTest(i=i):
                self.assertEqual(t.scan(KEY, []), [path.name])
            path.unlink()

    def test_clean_outputs_and_other_keys_pass(self):
        (t.OUT / 'a.log').write_text('sk-ant-' + 'other' * 10, newline='\n')
        self.assertEqual(t.scan(KEY, []), [])


class KeyFile(Out):
    def write(self, data):
        path = t.OUT / 'k.txt'
        path.write_bytes(data)
        return path

    def test_accepted_forms(self):
        self.assertEqual(t.read_key(self.write(KEY.encode() + b'\r\n'), 'sk-ant-'), KEY)
        self.assertEqual(t.read_key(self.write(b'\xef\xbb\xbf' + KEY.encode()), 'sk-ant-'), KEY)

    def test_refused_forms_leave_the_file(self):
        for data, prefix in [(KEY.encode('utf-16'), 'sk-ant-'), (KEY.encode(), 'sk-proj-'),
                             (b'sk-ant-short', 'sk-ant-'), (KEY.encode() + b'!', 'sk-ant-'), (b'', 'sk-')]:
            path = self.write(data)
            with self.subTest(data=data[:12]), self.assertRaises(SystemExit) as e:
                t.read_key(path, prefix)
            self.assertEqual(str(e.exception), 'key file invalid')
            self.assertTrue(path.exists())

    def test_wipe_removes_the_file(self):
        path = self.write(KEY.encode())
        t.wipe(path)
        self.assertFalse(path.exists())


class Services(unittest.TestCase):
    def test_pattern_flags_fixtures_in_every_form(self):
        s = t.service_pattern()
        for cmd in ['py tools/scripts/codex_bridge.py serve', 'python -m codex_bridge', 'python -mclaude_bridge',
                    'python -c "import model_server; model_server.Server()"', 'python -c "from build_server import x"',
                    'py -I tools\\scripts\\test_ad20_release.py live dry', 'py tools/scripts/test_ad15_ui.py',
                    'py tools/scripts/https_server.py', 'mitmdump -p 8080']:
            with self.subTest(cmd=cmd):
                self.assertTrue(s.search(cmd))
        for cmd in ['py tools/scripts/test_ad12_shell.py', 'ollama serve', 'headroom proxy', 'RazerAppEngine.exe']:
            with self.subTest(cmd=cmd):
                self.assertFalse(s.search(cmd))

    def test_flag_skips_only_this_process_tree(self):
        s = t.service_pattern()
        procs = [{'ProcessId': 1, 'ParentProcessId': 0, 'Name': 'bash', 'CommandLine': 'bash'},
                 {'ProcessId': 2, 'ParentProcessId': 1, 'Name': 'py', 'CommandLine': 'py test_ad20_release.py live x'},
                 {'ProcessId': 3, 'ParentProcessId': 2, 'Name': 'python', 'CommandLine': 'test_ad20_release.py live x'},
                 {'ProcessId': 4, 'ParentProcessId': 1, 'Name': 'python', 'CommandLine': 'test_ad20_release.py live dry'},
                 {'ProcessId': 5, 'ParentProcessId': 0, 'Name': 'py', 'CommandLine': 'codex_bridge.py serve'},
                 {'ProcessId': 6, 'ParentProcessId': 0, 'Name': 'x', 'CommandLine': None}]
        self.assertEqual([h.split()[0] for h in t.flag(procs, 3, s)], ['4', '5'])


class Prompts(unittest.TestCase):
    def test_prompts_fit_the_task_bound(self):
        for p in (t.L_CREATE, t.L_FAULT, t.L_REPAIR, t.L_OFFLINE, t.L_PING):
            self.assertLess(len(p.encode()), 256)
            self.assertTrue(re.fullmatch(r'[ -~]+', p))


if __name__ == '__main__':
    os.chdir(t.ROOT)
    unittest.main()
