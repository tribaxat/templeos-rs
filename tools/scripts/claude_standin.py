"""A stand-in for the Claude Code CLI in print mode (`claude -p --output-format=stream-json
--verbose --include-partial-messages`), so the AD14 bridge tests (#292, docs/AD14-Bridge.md) use
no subscription. claude_bridge.py starts it in place of `claude`; it is never run by hand.

It checks its command line, environment and working directory as the bridge must set them (ARGS
present, FORBIDDEN absent, one --effort=medium, no ANTHROPIC_* or CLAUDE_CODE_USE_* variable, the working directory named
`workspace`, inside no git repository and without .claude, .mcp.json or CLAUDE.md), reads the
prompt from standard input and records `<case> ok|bad <session>` in standin.log of its working
directory. A failed check answers with a result of subtype error_standin_check. The case is the
word after "(case " in the prompt:
  good   a session init line; a turn with text, a tool call and a subagent's text (which the
         bridge must drop), whole-message lines; a second turn with text; result success end_turn
  fail   one delta, then result error_during_execution
  crash  one delta, then exit status 3 without a result
  timeout  one delta, then sleeps until killed
  cancel up to 400 deltas 50 ms apart, each also appended to ticks.log, then result success;
         it first starts a grandchild (this script with --grandchild) that appends to grand.log
         every 50 ms, so the test sees whether the bridge ended the whole tree
"""
import json
import os
import re
import secrets
import subprocess
import sys
import time

ARGS = ['-p', '--output-format=stream-json', '--verbose', '--include-partial-messages',
        '--tools=',
        '--permission-mode=dontAsk', '--permission-prompts=none', '--restricted', '--safe-mode',
        '--strict-mcp-config', '--disable-slash-commands', '--no-session-persistence']
FORBIDDEN = ('--dangerously-skip-permissions', '--allow-dangerously-skip-permissions', '--add-dir', '--mcp-config',
             '--settings', '--resume', '--continue', '-c', '-r')
# The guest's text for the good case: both turns' text, the subagent's dropped.
GOOD = 'Hello é\U0001f600 from the stand-in.\n\nDone.'


def emit(obj):
    sys.stdout.write(json.dumps(obj) + '\n')
    sys.stdout.flush()


def stream(session, event, parent=None):
    emit({'type': 'stream_event', 'event': event, 'session_id': session, 'parent_tool_use_id': parent,
          'uuid': secrets.token_hex(8)})


def text(session, t, index=0):
    stream(session, {'type': 'content_block_delta', 'index': index, 'delta': {'type': 'text_delta', 'text': t}})


def turn_start(session):
    stream(session, {'type': 'message_start', 'message': {'id': 'msg_standin', 'type': 'message',
                                                          'role': 'assistant', 'content': []}})


def result(session, subtype='success', stop='end_turn'):
    emit({'type': 'result', 'subtype': subtype, 'is_error': subtype != 'success', 'stop_reason': stop,
          'result': 'standin result', 'session_id': session, 'total_cost_usd': 0})


def checked():
    args = sys.argv[1:]
    cwd = os.path.realpath(os.getcwd())
    d, git = cwd, False
    while os.path.dirname(d) != d:
        git = git or os.path.exists(os.path.join(d, '.git'))
        d = os.path.dirname(d)
    return (all(a in args for a in ARGS) and not any(a in FORBIDDEN or a.startswith(('--add-dir', '--settings'))
                                                     for a in args)
            and any(a.startswith('--model=') for a in args)
            and [a for a in args if a.startswith('--effort')] == ['--effort=medium'] and os.path.basename(cwd) == 'workspace' and not git
            and not any(k.upper().startswith(('ANTHROPIC_', 'CLAUDE_CODE_USE_', 'CLAUDE_CODE_EFFORT')) for k in os.environ)
            and not any(os.path.exists(n) for n in ('.claude', '.mcp.json', 'CLAUDE.md')))


def grandchild():
    for i in range(400):
        with open('grand.log', 'a', newline='\n') as f:
            f.write(f'{i}\n')
        time.sleep(0.05)


def main():
    if sys.argv[1:] == ['--grandchild']:
        return grandchild()
    prompt = sys.stdin.buffer.read().decode('utf-8')
    m = re.search(r'\(case (\w+)\)', prompt)
    case = m.group(1) if m else 'good'
    session = 'standin-session-' + secrets.token_hex(8)
    ok = checked()
    with open('standin.log', 'a', newline='\n') as f:
        f.write(f'{case} {"ok" if ok else "bad"} {session}\n')
    emit({'type': 'system', 'subtype': 'init', 'session_id': session, 'cwd': os.getcwd(), 'apiKeySource': 'none',
          'tools': [], 'model': 'standin'})
    if not ok:
        return result(session, 'error_standin_check')
    turn_start(session)
    if case == 'good':
        stream(session, {'type': 'content_block_start', 'index': 0, 'content_block': {'type': 'text', 'text': ''}})
        text(session, 'Hello é\U0001f600 ')
        text(session, 'from the stand-in.')
        stream(session, {'type': 'content_block_start', 'index': 1,
                         'content_block': {'type': 'tool_use', 'id': 'toolu_1', 'name': 'Read', 'input': {}}})
        stream(session, {'type': 'content_block_delta', 'index': 1,
                         'delta': {'type': 'input_json_delta', 'partial_json': '{"file_path":"a.txt"}'}})
        stream(session, {'type': 'content_block_delta', 'index': 0,
                         'delta': {'type': 'text_delta', 'text': 'SUBAGENT'}}, parent='toolu_1')
        stream(session, {'type': 'message_delta', 'delta': {'stop_reason': 'tool_use'}})
        stream(session, {'type': 'message_stop'})
        emit({'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': 'Hello whole'}]},
              'session_id': session})
        emit({'type': 'user', 'message': {'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_1'}]},
              'session_id': session})
        turn_start(session)
        text(session, 'Done.')
        stream(session, {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn'}})
        stream(session, {'type': 'message_stop'})
        return result(session)
    text(session, 'partial ')
    if case == 'fail':
        return result(session, 'error_during_execution')
    if case == 'crash':
        sys.exit(3)
    if case == 'timeout':
        time.sleep(3600)
    subprocess.Popen([sys.executable, '-I', os.path.abspath(__file__), '--grandchild'],
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for i in range(400):
        text(session, f'tick {i} ')
        with open('ticks.log', 'a', newline='\n') as f:
            f.write(f'{i}\n')
        time.sleep(0.05)
    result(session)


def lines(ws, name):
    try:
        with open(os.path.join(ws, name)) as f:
            return f.read().split()
    except FileNotFoundError:
        return []


def ticks(ws):
    """Ticks the cancel case and its grandchild wrote so far in the workspace `ws`."""
    return len(lines(ws, 'ticks.log')), len(lines(ws, 'grand.log'))


def runs(ws):
    """(case, ok or bad) of each run in `ws`, in order."""
    w = lines(ws, 'standin.log')
    return list(zip(w[0::3], w[1::3]))


def sessions(ws):
    """The session ids the runs in `ws` made up."""
    return lines(ws, 'standin.log')[2::3]


if __name__ == '__main__':
    main()
