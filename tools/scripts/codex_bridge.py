"""AD14 over Codex app-server stdio. See docs/AD14-Bridge.md (#540)."""
import argparse
import json
import os
from pathlib import Path
import queue
import select
import subprocess
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import claude_bridge as wire  # noqa: E402

MODEL = 'gpt-6.3-astra'
EFFORT = 'medium'
# Codex's Fast speed: 2x speed at increased subscription usage.
TIER = 'priority'
VERSION = '0.177.3'
PORT = 47822
# Allow a delta per byte of AD15's 32 KiB reply plus RPCs and other notifications.
EVENT_MAX = 65536
DEFAULT = Path(wire.DEFAULT_DIR).with_name('codex-bridge')
# A model's catalog tool_mode takes precedence over features.code_mode=false.
# Use a single static catalog without native, code-mode or experimental tools.
CATALOG = dict(models=[dict(
    slug=MODEL, display_name=MODEL, default_reasoning_level=EFFORT,
    supported_reasoning_levels=[dict(effort=EFFORT, description='Medium')],
    service_tiers=[dict(id=TIER, name='Fast', description='2x speed, increased usage')],
    shell_type='disabled', visibility='list', supported_in_api=True, priority=1,
    support_verbosity=False, truncation_policy=dict(mode='tokens', limit=10000),
    experimental_supported_tools=[], input_modalities=['text'], node_repl_disabled=True,
    base_instructions='Answer the supplied conversation in text.')])
OFF = ('shell_tool hooks plugins apps multi_agent multi_agent_v2 view_image image_generation '
       'browser_use computer_use shell_snapshot tool_suggest goals sleep_tool code_mode_host '
       'code_mode code_mode_only skill_mcp_dependency_install').split()


def init(directory):
    root = Path(wire.init(str(directory)))
    (root / 'codex').mkdir()
    with (root / 'models.json').open('x', newline='\n') as f:
        json.dump(CATALOG, f)
    return root


def launch(root):
    home = root / 'codex'
    catalog = root / 'models.json'
    if (not home.is_dir() or home.is_symlink() or home.is_junction()
            or not (root / 'workspace').is_dir() or any((root / 'workspace').iterdir())
            or any((home / name).exists() for name in
                   ('config.toml', 'hooks.json', 'AGENTS.md', 'AGENTS.override.md', 'skills', 'plugins'))
            or catalog.read_bytes() != json.dumps(CATALOG).encode()):
        raise ValueError('isolation unavailable')
    # No inherited provider, auth, logging, proxy, or discovery settings.
    env = {k: v for k, v in os.environ.items()
           if k.upper() in ('SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'COMSPEC')}
    env.update(CODEX_HOME=str(home), HOME=str(home), USERPROFILE=str(home),
               LOCALAPPDATA=str(home), APPDATA=str(home))
    args = ['app-server', '--stdio', '--strict-config', '--enable', 'skip_host_skill_discovery']
    for feature in OFF:
        args.extend(['--disable', feature])
    for entry in ['forced_login_method="chatgpt"', 'model_provider="openai"',
                  'model_catalog_json=' + json.dumps(catalog.as_posix()), 'web_search="disabled"',
                  'project_doc_max_bytes=0', 'include_environment_context=false', 'agents.enabled=false',
                  'skills.include_instructions=false', 'skills.bundled.enabled=false',
                  'tools.experimental_request_user_input.enabled=false', 'tools.update_plan.enabled=false',
                  'history.persistence="none"', 'analytics.enabled=false', 'feedback.enabled=false']:
        args.extend(['-c', entry])
    # On Windows the known profile folder is independent of USERPROFILE.
    # Hiding the skills listing alone still lets $name load the file.
    skills = (Path.home() / '.agents' / 'skills').rglob('SKILL.md')
    disabled = ','.join('{path=' + json.dumps(p.as_posix()) + ',enabled=false}' for p in skills)
    args.extend(['-c', 'skills.config=[' + disabled + ']'])
    return args, env


class Failure(Exception):
    pass


ISOLATION = 'Codex inference isolation unavailable'
UNAVAILABLE = 'Codex gpt-6.3-astra medium fast unavailable or failed'


def require(ok, why=ISOLATION):
    if not ok:
        raise Failure(why)


def exchange(proc, ws, system, prompt, emit, offline=False):
    """Do not send any guest text until the host has proved the required configuration."""
    remaining = EVENT_MAX

    def read():
        nonlocal remaining
        require(remaining > 0, UNAVAILABLE)
        remaining -= 1
        line = proc.stdout.readline(wire.LINE_MAX)
        require(line.endswith(b'\n'), UNAVAILABLE)
        msg = json.loads(line)
        require(isinstance(msg, dict))
        # Notifications can precede the response to turn/start.
        require(msg.get('method') not in ('error', 'model/rerouted'), UNAVAILABLE)
        return msg

    def rpc(i, method, params, why=ISOLATION):
        request = dict(method=method, params=params)
        if i:
            request['id'] = i
        proc.stdin.write(json.dumps(request, ensure_ascii=False).encode() + b'\n')
        proc.stdin.flush()
        while i:
            msg = read()
            if 'id' in msg:
                require(msg['id'] == i and 'result' in msg, why)
                return msg['result']
            require(msg.get('method') not in ('turn/completed', 'item/started', 'item/completed',
                                              'item/agentMessage/delta'), why)

    info = rpc(1, 'initialize', dict(clientInfo=dict(name='templeos', version='1'),
                                     capabilities=dict(experimentalApi=True)))
    require(info['userAgent'].startswith('templeos/' + VERSION + ' '))
    rpc(None, 'initialized', {})
    if not offline:
        account = rpc(2, 'account/read', dict(refreshToken=False)).get('account')
        require(account and account['type'] == 'chatgpt', 'Codex requires host ChatGPT sign-in')
    settings = rpc(3, 'config/read', dict(cwd=ws, includeLayers=True))
    layers = [layer for layer in settings['layers'] if layer['config']]
    require(len(layers) == 1 and layers[0]['name']['type'] == 'sessionFlags')
    config = layers[0]['config']
    require(all(config['features'][f] is False for f in OFF))
    require(config['forced_login_method'] == 'chatgpt' and config['web_search'] == 'disabled')
    provider = 'mock' if offline else 'openai'
    require(config['model_provider'] == provider and
            Path(config['model_catalog_json']) == Path(ws).parent / 'models.json')
    limits = rpc(4, 'configRequirements/read', {})['requirements']
    require({k: v for k, v in limits.items() if v is not None} ==
            dict(allowedLoginMethods=['chatgpt'], allowLocal=True))
    mcp = rpc(5, 'mcpServerStatus/list', {})
    require(mcp['data'] == [] and not mcp.get('nextCursor'))
    hooks, = rpc(6, 'hooks/list', dict(cwds=[ws]))['data']
    require(hooks['hooks'] == [] and not hooks['errors'] and not hooks['warnings'])
    skills, = rpc(7, 'skills/list', dict(cwds=[ws], forceReload=True))['data']
    require(not skills['errors'] and all(s['enabled'] is False for s in skills['skills']))
    models = rpc(10, 'model/list', dict(includeHidden=True), UNAVAILABLE)
    require(len(models['data']) == 1 and not models.get('nextCursor'), UNAVAILABLE)
    only = models['data'][0]
    require(only['model'] == MODEL and only['inputModalities'] == ['text'] and
            [r['reasoningEffort'] for r in only['supportedReasoningEfforts']] == [EFFORT] and
            [t['id'] for t in only['serviceTiers']] == [TIER], UNAVAILABLE)
    start = rpc(8, 'thread/start', dict(
        model=MODEL, modelProvider=provider, allowProviderModelFallback=False, cwd=ws,
        config=dict(model_reasoning_effort=EFFORT), ephemeral=True, environments=[],
        serviceTier=TIER, sandbox='read-only', approvalPolicy='never'), UNAVAILABLE)
    thread = start['thread']
    require(thread['environments'] == [] and thread['ephemeral'] is True and start['instructionSources'] == []
            and start['approvalPolicy'] == 'never' and start['sandbox']['type'] == 'readOnly')
    require(start['model'] == MODEL and start['reasoningEffort'] == EFFORT and
            start['serviceTier'] == TIER and start['modelProvider'] == provider, UNAVAILABLE)
    tid = thread['id']
    text = (system + '\n\n' if system else '') + prompt
    turn = rpc(9, 'turn/start', dict(threadId=tid, model=MODEL, effort=EFFORT, serviceTier=TIER,
                                     environments=[], input=[dict(type='text', text=text)]), UNAVAILABLE)['turn']['id']
    message = None
    chunks = []
    size = 0
    complete = False
    while True:
        msg = read()
        method, params = msg.get('method'), msg.get('params', {})
        require('id' not in msg, UNAVAILABLE)
        if method == 'turn/completed':
            require(params['threadId'] == tid and params['turn']['id'] == turn and
                    params['turn']['status'] == 'completed' and complete, UNAVAILABLE)
            return
        if method not in ('item/started', 'item/completed', 'item/agentMessage/delta'):
            continue
        require(params['threadId'] == tid and params['turnId'] == turn)
        if method == 'item/agentMessage/delta':
            require(message and not complete and params['itemId'] == message)
            part = params['delta']
            require(isinstance(part, str))
            if not part:
                continue
            size += len(part.encode())
            require(size <= wire.LINE_MAX, UNAVAILABLE)
            chunks.append(part)
            emit(wire.delta(part))
        else:
            item = params['item']
            if item['type'] in ('userMessage', 'reasoning'):
                continue
            require(item['type'] == 'agentMessage' and item.get('phase') in (None, 'final_answer'))
            if method == 'item/started':
                require(message is None)
                message = item['id']
            else:
                require(not complete and message == item['id'] and item['text']
                        and ''.join(chunks) == item['text'], UNAVAILABLE)
                complete = True


class Bridge(wire.Bridge):
    def run(self, s, model, system, prompt):
        if model != MODEL:
            raise wire.Refusal(400, 'invalid_request_error', 'Codex requires ' + MODEL)
        group = ({'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt'
                 else {'start_new_session': True})
        try:
            args, env = launch(Path(self.ws).parent)
            proc = subprocess.Popen([*self.cli, *args], cwd=self.ws, env=env, stdin=subprocess.PIPE,
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, **group)
        except (OSError, ValueError, RuntimeError):
            raise wire.Refusal(500, 'api_error', ISOLATION) from None
        events = queue.Queue(maxsize=64)
        stopped = threading.Event()

        def enqueue(event):
            # A disconnected guest must also release a producer waiting on a full queue.
            while not stopped.is_set():
                try:
                    events.put(event, timeout=0.05)
                    return
                except queue.Full:
                    pass

        def worker():
            try:
                exchange(proc, self.ws, system, prompt, enqueue)
                enqueue(None)
            except Failure as e:
                enqueue(e)
            except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError):
                enqueue(Failure(ISOLATION))

        pump = threading.Thread(target=worker, daemon=True)
        end = time.monotonic() + self.deadline
        try:
            s.sendall(wire.STREAM_HEAD + wire.START)
            pump.start()
            while True:
                if select.select([s], [], [], 0)[0]:
                    return 'cancelled'
                if time.monotonic() >= end:
                    s.sendall(wire.error_event('timeout_error', 'the bridge deadline passed'))
                    return 'deadline'
                try:
                    event = events.get(timeout=0.05)
                except queue.Empty:
                    continue
                if isinstance(event, Failure):
                    s.sendall(wire.error_event('api_error', str(event)))
                    return 'cli failed'
                if event is None:
                    s.sendall(wire.sse(dict(type='content_block_stop', index=0)) +
                              wire.sse(dict(type='message_delta', delta=dict(stop_reason='end_turn',
                                                                             stop_sequence=None),
                                            usage=dict(output_tokens=0))) +
                              wire.sse(dict(type='message_stop')))
                    return 'served'
                s.sendall(event)
        except OSError:
            return 'cancelled'
        finally:
            stopped.set()
            wire.kill(proc)
            if pump.ident is not None:
                pump.join(2)
            proc.stdout.close()
            try:
                proc.stdin.close()
            except OSError:
                pass


def native_cli():
    """CODEX_CLI, else the native binary inside npm's global @openai/codex package."""
    # shortcut: knows only the Windows x64 npm layout; set CODEX_CLI elsewhere.
    npm = Path(os.environ.get('APPDATA', '')) / 'npm/node_modules/@openai/codex/node_modules'
    path = Path(os.environ.get('CODEX_CLI') or
                npm / '@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe')
    if not path.is_file():
        raise SystemExit('bridge: native Codex not found; set CODEX_CLI to codex.exe')
    return str(path.resolve())


def pick(model):
    """(bridge class, directory, CLI) serving `model`: Codex for MODEL, else the Claude Code bridge."""
    if model == MODEL:
        return Bridge, str(DEFAULT), native_cli()
    return wire.Bridge, wire.DEFAULT_DIR, None


def smoke(root, port):
    """One explicit, fixed request to an already running listener."""
    key = (root / 'guest/Bridge.KEY').read_text().strip()
    ca = bytes.fromhex((root / 'guest/Bridge.CA').read_text())
    body = json.dumps(dict(model=MODEL, stream=True, max_tokens=32,
                           messages=[dict(role='user', content='Reply with the single word pong.')])).encode()
    reply, _ = wire.client(port, key, ca, req=wire.http(key, body), timeout=120)
    if b'event: message_stop' not in reply or wire.said(reply).strip().lower() != 'pong':
        raise SystemExit('Codex smoke failed')
    print('Codex smoke passed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['init', 'serve', 'smoke'])
    parser.add_argument('--dir', type=Path, default=DEFAULT)
    parser.add_argument('--cli', type=Path)
    parser.add_argument('--port', type=int, default=PORT)
    parser.add_argument('--deadline', type=int, default=110)
    opts = parser.parse_args()
    if opts.action == 'init':
        print(init(opts.dir))
    elif opts.action == 'smoke':
        smoke(opts.dir, opts.port)
    else:
        opts.cli = opts.cli or Path(native_cli())
        if not opts.cli.is_file() or opts.cli.suffix.lower() in ('.py', '.bat', '.cmd'):
            parser.error('pass --cli pointing to the native Codex executable')
        if not 1 <= opts.deadline <= 600:
            parser.error('deadline must be 1 to 600 seconds')
        server = Bridge(str(opts.dir.resolve()), opts.port, str(opts.cli.resolve()), opts.deadline)
        server.serve()
