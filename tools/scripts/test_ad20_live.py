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
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as t  # noqa: E402

P = t.P
# Synthetic keys, built from parts so no file holds a key-shaped literal.
KEY = 'sk-' + 'ant-' + 'Zq7_' * 12
OPENAI = 'sk-' + 'proj-' + 'Rt5-' * 12
LEGACY = 'sk-' + 'Ab3' * 16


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
        self.assertEqual(t.read_key(self.write(KEY.encode() + b'\r\n'), 'anthropic'), KEY)
        self.assertEqual(t.read_key(self.write(b'\xef\xbb\xbf' + KEY.encode()), 'anthropic'), KEY)
        self.assertEqual(t.read_key(self.write(OPENAI.encode() + b'\n'), 'openai'), OPENAI)
        self.assertEqual(t.read_key(self.write(LEGACY.encode()), 'openai'), LEGACY)

    def test_refused_forms_leave_the_file(self):
        for data, provider in [(KEY.encode('utf-16'), 'anthropic'), (KEY.encode(), 'openai'),
                               (OPENAI.encode(), 'anthropic'), (LEGACY.encode(), 'anthropic'),
                               (b'sk-ant-short', 'anthropic'), (KEY.encode() + b'!', 'anthropic'), (b'', 'openai'),
                               (KEY.encode() + b'\nsecond line\n', 'anthropic'),
                               (b'sk-ant-' + b'a' * 506, 'anthropic'), (b'sk-' + b'a-b' * 20, 'openai')]:
            path = self.write(data)
            with self.subTest(data=data[:12], provider=provider), self.assertRaises(SystemExit) as e:
                t.read_key(path, provider)
            self.assertEqual(str(e.exception), 'key file invalid')
            self.assertTrue(path.exists())

    def test_missing_file_is_refused(self):
        with self.assertRaises(SystemExit):
            t.read_key(t.OUT / 'absent', 'openai')

    def test_wipe_removes_the_file(self):
        path = self.write(b'\xef\xbb\xbf' + KEY.encode() + b'\r\n')
        t.wipe(path, KEY)
        self.assertFalse(path.exists())

    def test_wipe_keeps_a_replaced_file(self):
        path = self.write(b'someone else\'s notes\n')
        t.wipe(path, KEY)
        self.assertEqual(path.read_bytes(), b'someone else\'s notes\n')

    def test_wipe_keeps_a_symbolic_link_and_its_target(self):
        target = self.write(KEY.encode())
        link = t.OUT / 'link.txt'
        try:
            link.symlink_to(target)
        except OSError:
            self.skipTest('symbolic links need privilege here')
        t.wipe(link, KEY)
        self.assertTrue(link.is_symlink())
        self.assertEqual(target.read_bytes(), KEY.encode())

    def test_stop_level_is_the_users(self):
        self.assertEqual(t.STOP_USD, 4.5)


class LiveOrder(Out):
    """live() reads the key before its try, keeps a refused or never-typed key file, wipes a typed one."""

    def setUp(self):
        super().setUp()
        self.keys = tempfile.TemporaryDirectory()   # the key file lives outside the scanned outputs
        self.addCleanup(self.keys.cleanup)

    def run_live(self, data, body):
        path = Path(self.keys.name) / 'k.txt'
        path.write_bytes(data)
        quiet = ([], [], set())
        with mock.patch.object(t, 'host_services', return_value=quiet), \
                mock.patch.object(t, 'run_live', side_effect=body), \
                mock.patch.object(t.ad, 'smoke_runs', return_value=set()):
            try:
                t.live(['anthropic', str(path)])
            except SystemExit as e:
                return path, str(e)
        return path, None

    def test_refused_key_file_survives(self):
        path, err = self.run_live(b'sk-' + b'proj-' + b'x' * 50, lambda *a, **k: self.fail('ran'))
        self.assertEqual(err, 'key file invalid')
        self.assertTrue(path.exists())

    def test_failure_before_typing_keeps_the_file(self):
        def body(*a, **k):
            raise SystemExit('cargo build failed')
        path, err = self.run_live(KEY.encode(), body)
        self.assertEqual(err, 'cargo build failed')
        self.assertTrue(path.exists())
        self.assertEqual(t.ad.run_kernel.SECRETS, {})

    def test_typed_key_is_wiped_even_on_failure(self):
        def body(*a, **k):
            t.ad.run_kernel.secret_keys('key')
            raise SystemExit('stage failed')
        path, err = self.run_live(KEY.encode(), body)
        self.assertEqual(err, 'stage failed')
        self.assertFalse(path.exists())
        self.assertEqual(t.ad.run_kernel.SECRETS, {})

    def test_keep_key_keeps_a_typed_key_file(self):
        def body(*a, **k):
            t.ad.run_kernel.secret_keys('key')
        path = Path(self.keys.name) / 'k.txt'
        path.write_bytes(KEY.encode())
        quiet = ([], [], set())
        with mock.patch.object(t, 'host_services', return_value=quiet), \
                mock.patch.object(t, 'run_live', side_effect=body), \
                mock.patch.object(t.ad, 'smoke_runs', return_value=set()):
            t.live(['anthropic', str(path), '--keep-key'])
            self.assertTrue(path.exists())
            self.assertIn('key file kept on user instruction', (t.OUT / 'evidence.txt').read_text())
            t.live(['anthropic', str(path)])
            self.assertFalse(path.exists())

    def test_services_refusal_keeps_the_file(self):
        path = Path(self.keys.name) / 'k.txt'
        path.write_bytes(KEY.encode())
        with mock.patch.object(t, 'host_services', return_value=(['9 py codex_bridge.py'], [], set())), \
                mock.patch.object(t.ad, 'smoke_runs', return_value=set()), self.assertRaises(SystemExit):
            t.live(['anthropic', str(path)])
        self.assertTrue(path.exists())


class Resume(Out):
    H = 'api.anthropic.com'

    def evidence(self, *lines, rev=None, state='clean', host=None):
        rev = rev or t.ad.git('rev-parse', 'HEAD')
        ok = lambda s: f'{s} 3 exchanges to {host or self.H} (post-hoc: from the announced host) ok'  # noqa: E731
        for name in ('K.efi', 'Slot.IMG', 'last.img'):
            (t.OUT / name).write_bytes(name.encode())
        for s in ('create', 'fault'):
            (t.OUT / f'{s}.log').write_text(log(exchange(1), f'{P}| {s} ' + 'y' * 100), newline='\n')
        text = [f'revision {rev} {state}', f"K.efi {t.ad.sha(t.OUT / 'K.efi')}",
                f"Slot.IMG {t.ad.sha(t.OUT / 'Slot.IMG')}"] + [ok(l) if ' ' not in l else l for l in lines]
        (t.OUT / 'evidence.txt').write_text('\n'.join(text) + '\n', newline='\n')

    def test_state_host_files_and_extra_stages(self):
        parent = t.ad.git('rev-parse', 'HEAD~1')
        self.evidence('create', 'fault', rev=parent, state='untracked')
        t.resume_check('repair', self.H)                 # untracked-only from an ancestor
        self.evidence('create', 'fault', state='dirty')
        t.resume_check('repair', self.H)                 # dirty, same head
        self.evidence('create', 'fault', rev=parent, state='dirty')
        self.refused()                                   # dirty from another head
        self.evidence('create', 'fault', host='tls.test')
        self.refused()                                   # judged against another host
        self.evidence('create', 'fault', 'ping 1 exchanges to api.openai.com (post-hoc: from the announced host) ok')
        self.refused()                                   # another stage may have written last.img
        self.evidence('create', 'fault')
        (t.OUT / 'K.efi').write_bytes(b'other')
        self.refused()                                   # kernel replaced
        self.evidence('create', 'fault')
        (t.OUT / 'fault.log').unlink()
        self.refused()                                   # history for the ledger missing

    def test_resumed_ledger_carries_the_earlier_stages(self):
        self.evidence('create', 'fault')
        history = t.resume_check('repair', self.H)
        nxt = log(exchange(30), f'{P}| repair ' + 'z' * 50)
        full = t.Ledger('dry', reset=True)
        for s, text in zip(('create', 'fault'), history):
            full.close(s, text)
        resumed = t.Ledger('dry').seed(history)
        self.assertEqual(resumed.carry, full.carry)
        self.assertEqual(resumed.estimate(nxt, resumed.carry)[0], full.estimate(nxt, full.carry)[0])
        cold = t.Ledger('dry')
        self.assertNotEqual(cold.estimate(nxt, cold.carry)[0], full.estimate(nxt, full.carry)[0])

    def test_billed_resume_skips_rebuild_and_earlier_stages(self):
        self.evidence('create', 'fault')
        keys = tempfile.TemporaryDirectory()
        self.addCleanup(keys.cleanup)
        path = Path(keys.name) / 'k.txt'
        path.write_bytes(KEY.encode())
        listen = {('127.0.0.1:1', 1)}
        seen = {}

        def body(cfg, test_root, credential, stages, ledger, secret, runs_before, **kw):
            seen.update(kw, stages=[s[0] for s in stages], carry=ledger.carry)
        with mock.patch.object(t, 'host_services', return_value=([], [], listen)), \
                mock.patch.object(t, 'run_live', side_effect=body), \
                mock.patch.object(t.ad, 'smoke_runs', return_value=set()):
            t.live(['anthropic', str(path), '--resume', 'repair'])
        self.assertEqual(seen['stages'], ['repair', 'offline', 'reboot'])
        self.assertFalse(seen['fresh'])
        self.assertIs(seen['services'], listen)
        self.assertGreater(seen['carry'], 0)
        self.assertTrue(path.exists())                   # never typed: kept

    def refused(self, stage='repair'):
        with self.assertRaises(SystemExit):
            t.resume_check(stage, self.H)

    def test_after_create_and_fault_passes(self):
        self.evidence('create', 'fault')
        t.resume_check('repair', self.H)
        self.evidence('create', 'fault', 'saved last.img after fault ' + t.ad.sha(t.OUT / 'last.img'))
        t.resume_check('repair', self.H)

    def test_refusals(self):
        self.refused()                                   # no previous run
        self.evidence('create', 'fault')
        self.refused('offline')                          # not a resumable stage
        (t.OUT / 'last.img').unlink()
        self.refused()                                   # no saved disk
        self.evidence('create')
        self.refused()                                   # fault not judged ok
        self.evidence('create', 'fault', 'repair')
        self.refused()                                   # a later stage already passed
        self.evidence('create', 'fault', rev='0' * 40)
        self.refused()                                   # not from this head's ancestry
        self.evidence('create', 'fault', 'saved last.img after fault ' + '0' * 64)
        self.refused()                                   # last.img replaced since
        self.evidence('create', 'fault', 'saved last.img after repair ' + t.ad.sha(t.OUT / 'last.img'))
        self.refused()                                   # saved after another stage

    def test_only_the_last_run_counts(self):
        head = t.ad.git('rev-parse', 'HEAD')
        old = f'create 3 exchanges to {self.H} (post-hoc: from the announced host) ok'
        self.evidence(old.replace('create', 'fault'))
        text = f'revision {head} clean\n{old}\n' + (t.OUT / 'evidence.txt').read_text()
        (t.OUT / 'evidence.txt').write_text(text, newline='\n')
        self.refused()                                   # the newer run judged only fault

    def test_usage_refuses_resume_for_openai_and_unknown_stages(self):
        for argv in (['openai', 'k', 'gpt-4.1-mini', '--resume', 'repair'], ['anthropic', 'k', '--resume', 'fault'],
                     ['dry', '--resume', 'offline']):
            with self.subTest(argv=argv), self.assertRaises(SystemExit) as e:
                t.live(argv)
            self.assertIn('usage', str(e.exception))

    def test_resume_refusal_keeps_the_key_file(self):
        keys = tempfile.TemporaryDirectory()
        self.addCleanup(keys.cleanup)
        path = Path(keys.name) / 'k.txt'
        path.write_bytes(KEY.encode())
        with mock.patch.object(t, 'host_services', return_value=([], [], set())), \
                mock.patch.object(t.ad, 'smoke_runs', return_value=set()), self.assertRaises(SystemExit) as e:
            t.live(['anthropic', str(path), '--resume', 'repair'])
        self.assertIn('resume', str(e.exception))
        self.assertTrue(path.exists())


class StopOrder(Out):
    def test_halt_sets_stop_before_writing(self):
        seen = []
        stop = mock.Mock()
        stop.set.side_effect = lambda: seen.append((t.OUT / 'ledger.txt').exists())
        with mock.patch.object(t.ad.run_kernel, 'STOP', stop):
            t.halt_qemu('s', 'why')
        self.assertEqual(seen, [False])
        self.assertIn('s stopped: why', (t.OUT / 'ledger.txt').read_text())

    def test_save_replaces_atomically(self):
        with mock.patch.object(t.os, 'replace', wraps=os.replace) as rep:
            t.Ledger('dry', reset=True)
        rep.assert_called_once()
        self.assertEqual(rep.call_args[0][1], t.OUT / 'spend.json')

    def test_negative_total_is_refused(self):
        led = t.Ledger('dry', reset=True)
        led.total = -1.0
        with self.assertRaises(SystemExit):
            led.admit('x')


class Scrub(Out):
    def test_refusal_lines_lose_the_tail_only(self):
        path = t.OUT / 'serial.log'
        tail = KEY[-4:]
        path.write_text(f'proc 1: a {tail}\nproc 1: Incorrect API key provided: sk-...{tail}\n', newline='\n')
        t.scrub(KEY, [path, t.OUT / 'absent.log'])
        self.assertEqual(path.read_text(), f'proc 1: a {tail}\nproc 1: Incorrect API key provided: sk-...****\n')

    def test_wrapped_refusal_line_is_masked(self):
        tail = KEY[-4:]
        text = f'x {tail}\nIncorrect API key provided: sk-...\n{tail}. You can find\ny {tail}'
        self.assertEqual(t.scrubbed(KEY, text), f'x {tail}\nIncorrect API key provided: sk-...\n****. You can find\n'
                                                f'y {tail}')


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
