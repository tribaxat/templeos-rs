"""Offline app-server peer for test_ad14_codex.py. No network or credentials."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

root = Path.cwd().parent


def emit(**msg):
    print(json.dumps(msg), flush=True)


def ticks(name):
    for _ in range(250):
        with (root / name).open('ab') as f:
            f.write(b'.')
        time.sleep(0.05)


def main():
    if sys.argv[1:] == ['child']:
        return ticks('child')
    assert sys.argv[1:4] == ['app-server', '--stdio', '--strict-config']
    assert Path.cwd().name == 'workspace' and Path(os.environ['CODEX_HOME']) == root / 'codex'
    assert not any(k.startswith(('OPENAI_', 'ANTHROPIC_', 'CODEX_API')) for k in os.environ)
    features = {v: False for i, v in enumerate(sys.argv) if sys.argv[i-1] == '--disable'}
    assert all(features[k] is False for k in ('shell_tool', 'hooks', 'apps', 'plugins', 'multi_agent'))
    cfg = dict(features=features, forced_login_method='chatgpt', web_search='disabled',
               model_provider='openai', model_catalog_json=str(root / 'models.json'))
    mode = (root / 'mode').read_text() if (root / 'mode').exists() else ''
    model = 'gpt-6.3-astra'
    replies = {
        'initialize': dict(userAgent='templeos/0.177.3 (test)' if mode != 'version' else 'templeos/0.177.4'),
        'model/list': dict(data=[dict(model=model, inputModalities=['text'],
                                      supportedReasoningEfforts=[dict(reasoningEffort='medium')],
                                      serviceTiers=[dict(id='default' if mode == 'tier' else 'priority')])]),
        'account/read': dict(account=dict(type='apiKey' if mode == 'api' else 'chatgpt', email='secret-account')),
        'config/read': dict(layers=[dict(name=dict(type='sessionFlags'), config=cfg)]),
        'configRequirements/read': dict(requirements=dict(allowedLoginMethods=['chatgpt'], allowLocal=True)),
        'mcpServerStatus/list': dict(data=[{}] if mode == 'mcp' else []),
        'hooks/list': dict(data=[dict(hooks=[{}] if mode == 'hooks' else [], errors=[], warnings=[])]),
        'skills/list': dict(data=[dict(skills=[dict(enabled=mode == 'skills')], errors=[])]),
        'thread/start': dict(model='other' if mode == 'model' else model, modelProvider='openai',
                             reasoningEffort='low' if mode == 'effort' else 'medium',
                             serviceTier=None if mode == 'speed' else 'priority',
                             approvalPolicy='never', sandbox=dict(type='readOnly'),
                             instructionSources=['file'] if mode == 'instructions' else [],
                             thread=dict(id='private-thread', ephemeral=True,
                                         environments=[{}] if mode == 'env' else [])),
        'turn/start': dict(turn=dict(id='turn'))}
    for raw in sys.stdin.buffer:
        req = json.loads(raw)
        method, p = req['method'], req['params']
        if method == 'initialized':
            continue
        if method == 'thread/start':
            assert p['allowProviderModelFallback'] is False and p['config']['model_reasoning_effort'] == 'medium'
            assert p['ephemeral'] and p['approvalPolicy'] == 'never' and p['sandbox'] == 'read-only'
        if method in ('thread/start', 'turn/start'):
            assert p['environments'] == [] and p['model'] == model and p['serviceTier'] == 'priority'
        if method == 'turn/start':
            text = p['input'][0]['text']
            if text == 'early-reroute':
                emit(method='model/rerouted', params={})
            if text == 'rpc-flood':
                sys.stdout.buffer.write(b'{"method":"notice"}\n' * 65536)
        emit(id=req['id'], result=replies[method])
        if method == 'turn/start':
            assert p['effort'] == 'medium' and p['threadId'] == 'private-thread'
            (root / 'sent').touch()
            break
    else:
        return
    if text == 'late-reroute':
        emit(method='model/rerouted', params={})
    print('secret-stderr', file=sys.stderr)
    ids = dict(threadId='private-thread', turnId='turn')
    item = dict(type='agentMessage', id='a', phase='final_answer')
    emit(method='item/started', params=dict(**ids, item=item))
    if text == 'empty-flood':
        empty = dict(method='item/agentMessage/delta', params=dict(**ids, itemId='a', delta=''))
        sys.stdout.buffer.write((json.dumps(empty).encode() + b'\n') * 65536)
    if 'List this workspace.' in text:
        parts = ['Listed in ', 'TempleOS.\n@done'] if '@result 1 list' in text else ['@tool li', 'st\n@end']
    elif text == 'burst':
        parts = ['x'] * 256
    else:
        parts = ['pong ', '', 'é']
    if text in ('cancel', 'timeout'):
        subprocess.Popen([sys.executable, '-I', __file__, 'child'])
        while not (root / 'child').exists():
            time.sleep(.01)
        (root / 'parent').write_bytes(b'.')
    for part in parts:
        emit(method='item/agentMessage/delta', params=dict(**ids, itemId='a', delta=part))
        if text == 'crash':
            sys.exit(3)
        if text in ('cancel', 'timeout'):
            return ticks('parent')
    emit(method='item/completed', params=dict(**ids, item=dict(**item, text=''.join(parts))))
    if text == 'duplicate':
        emit(method='item/completed', params=dict(**ids, item=dict(**item, text=''.join(parts))))
    emit(method='turn/completed', params=dict(threadId='private-thread', turn=dict(
        id='turn', status='failed' if text == 'fail' else 'completed')))
    sys.stdin.buffer.read()


if __name__ == '__main__':
    main()
