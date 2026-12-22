"""Installed Eve ChatGPT plan checks. Offline by default. See docs/AD15-Agent.md.

--live requires the user's browser consent and allows at most two short
plan requests against the disposable Demo workspace. Never part of a gate.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PROTO = ROOT / 'tools/prototypes/siwc'
sys.path[:0] = [str(HERE), str(PROTO)]
import chatgpt_signin as helper
import run_kernel
import test_ad13_net as net
import test_ad15_ui as ui

OUT = ROOT / 'target/chatgpt-panel'
ad = ui.ad15
PROJECT = ui.AGENT_BUTTON + 'Demo\n' + ui.wait('panel agent agent model unavailable: locked')
LOCK = ui.key('ctrl-k') + ui.wait('panel agent agent native locked OpenAI')
CHOOSE = '4' + ui.wait('panel chatgpt accounts')
READY = ui.wait('panel chatgpt ready')
SIGNED_OUT = ui.wait('panel agent agent native chatgpt signed out')
RESUME = 'panel agent agent request resume'
RETIRED = 'panel agent agent work incomplete model unavailable: ChatGPT session ended locally; use Ctrl+K'
REVOCATION_WARNING = 'panel Remote revocation unconfirmed. Disconnect in ChatGPT settings.'
TASK = 'Use the workspace function once with command list. Reply EVE_OK and mark done. Never read files.\n'
MODEL = 'gpt-6.3-astra'


def configure(folder):
    ui.OUT = ad.OUT = str(folder)
    ui.DISK = ad.DISK = folder.relative_to(ROOT).as_posix()+'/disk.img'
    ad.DRIVE = f' -drive file={ad.DISK},format=raw,if=none,id=nv0 -device nvme,serial=plan0,drive=nv0'


def qemu(server):
    backend = dict(type='user', id='ad13net', ipv6=False, restrict=not server.live)
    if not server.live:
        route = f'tcp:10.0.2.4:8244-tcp:127.0.0.1:{server.port},reconnect-ms=1000'
        backend['guestfwd'] = [dict(str=route)]
    args = ('-machine pc-i440fx-11.1 -accel whpx -cpu host -nic none -netdev '
            + json.dumps(backend, separators=(',', ':')) + ' -device ' + net.DEVICE.format(legacy='on'))
    return args+ad.DRIVE


def scenario(mode, server):
    shot = lambda name: '\x01' + ui.shot('chatgpt-'+name) if mode=='offline' else ''
    keys = PROJECT + LOCK + CHOOSE + shot('accounts') + '\n'
    if mode != 'returning':
        keys += ui.wait('panel chatgpt pair') + server.pin + '\n'
    keys += ui.wait('panel chatgpt pending')
    if mode == 'cancel':
        return keys + ui.key('esc') + ui.wait('panel agent agent native locked OpenAI') + ui.key('ctrl-q')
    if mode in ('deny','signature','scope','state','expired','nonce'):
        return keys + ui.wait('panel chatgpt failed') + ui.key('ctrl-q')
    keys += READY + shot('ready') + ui.key('esc')
    if mode != 'returning':
        status = 'panel agent agent work incomplete model error' if mode == 'cut-refresh' else 'panel agent agent work '
        keys += TASK + ui.wait(status) + shot('reply')
    if mode == 'cut-refresh':
        return keys + 'resume\n' + ui.wait(RESUME) + ui.wait(RETIRED) + ui.key('ctrl-q')
    return keys + LOCK + SIGNED_OUT + ui.key('ctrl-q')


def judge(mode, server, log, record):
    lines = ad.text(log)
    bad = ad.common(log, lines)
    ad.need(bad, lines,'net: pass case=https', 'sup AgentPanel exit 0', 'panel chatgpt accounts')
    calls = [s for s in lines if s.startswith('panel agent agent exchange ')]
    tools = [s for s in lines if s.startswith('panel agent agent tool ')]
    if any('at api.openai.com:443 using ChatGPT plan' not in s for s in calls):
        bad.append('unexpected endpoint or billing')
    refusal = mode in ('deny','signature','scope','state','cancel','expired','nonce')
    if refusal:
        if calls or tools or 'panel chatgpt ready' in lines:
            bad.append('refused login reached an active account')
        if mode != 'cancel':
            ad.need(bad, lines, 'panel chatgpt failed')
    elif mode == 'cut-refresh':
        ad.need(bad,lines,'panel chatgpt ready','panel ChatGPT session ended locally.',
                'panel agent agent work incomplete model error')
        expected = (REVOCATION_WARNING, 'panel agent agent native revocation unconfirmed', RESUME, RETIRED)
        if tuple(line for line in lines if line in expected) != expected:
            bad.append('expected the panel warning and revocation outcome before the resume refusal')
        if (tools or len(calls)!=1 or 'panel agent agent native chatgpt signed out' in lines
                or 'panel Signed out of ChatGPT.' in lines
                or any('ChatGPT signed out' in line for line in lines)):
            bad.append('uncertain credential rotation reported success')
    else:
        ad.need(bad, lines, 'panel chatgpt ready', 'panel agent agent native chatgpt signed out')
        if mode == 'returning':
            if calls or tools or 'panel chatgpt pair' in lines:
                bad.append('unexpected call or another pairing on restart')
        elif mode in ('mismatch','limit'):
            if len(calls)!=1 or tools:
                bad.append('uncommitted call ran')
            ad.need(bad, lines, 'panel agent agent work incomplete model error')
        else:
            if len(calls)!=2 or len(tools)!=1:
                bad.append('expected two exchanges and exactly one workspace call')
            ui.ordered(bad,lines,['panel chatgpt ready','panel agent agent exchange 1 ',
                'panel agent agent tool 1 list location guest', 'panel agent agent result 1 success',
                'panel agent agent exchange 2 ', 'panel agent agent say EVE_OK',
                'panel agent agent native chatgpt signed out'])
    if not server.live:
        f = server.fixture
        if server.failed:
            bad.append('local TLS fixture failed')
        if f.turns!=(0 if mode=='cut-refresh' else len(calls)) or f.revokes!=f.exchanges:
            bad.append('wrong provider or revocation count')
        if not refusal and (f.exchanges!=1 or f.renewals!=int(mode in ('offline','cut-refresh'))):
            bad.append('wrong token exchange or refresh count')
        f.check_artifacts(Path(ui.OUT))
        f.check_artifacts(ROOT / record['run'])
    for line in lines:
        if line.startswith(('panel chatgpt ','panel agent agent exchange ',
                            'panel agent agent native chatgpt ','panel agent agent work ',
                            'panel agent agent result ','sup AgentPanel exit ')):
            print(line[:140], flush=True)
    if bad:
        raise SystemExit('Panel validation failed: '+', '.join(bad))
    print('ChatGPT panel passed', mode, record['run'], flush=True)


def run(mode, folder, sizes, identity):
    record = {}
    phase = 'plan' if mode=='returning' else 'first'
    with helper.serve(mode, record, ROOT, panel=True, folder=identity, smoke=True) as server:
        keys = scenario(mode,server)
        path = ui.image(phase,sizes,'00'*32)
        print('Starting installed Eve panel', mode, folder, flush=True)
        log=run_kernel.run(timeout=1100 if server.live else 525, keys=keys, ready=('ad15ui',1), image=path,
                           boot_profile=b'modern', record=record, qemu_args=qemu(server),
                           build_env={'KERNEL_NET':'qemu','KERNEL_NET_CASE':'https','KERNEL_NVME':'qemu'})
        judge(mode, server, log, record)
        if not server.live and server.used:
            return server.fixture.auth


def main():
    parser=argparse.ArgumentParser(description=__doc__,allow_abbrev=False)
    group=parser.add_mutually_exclusive_group()
    group.add_argument('--host',action='store_true')
    group.add_argument('--live',action='store_true')
    group.add_argument('--case',default='offline',choices=('offline','deny','signature','scope','state',
                                                          'cancel','expired','nonce','mismatch','limit','cut-refresh'))
    args=parser.parse_args()
    os.chdir(ROOT)
    if args.host:
        subprocess.run([sys.executable,'-I',str(PROTO/'run.py'),'--host'],check=True)
        return
    mode='live' if args.live else args.case
    OUT.mkdir(parents=True,exist_ok=True)
    folder=Path(tempfile.mkdtemp(dir=OUT,prefix='sample-'))
    configure(folder)
    sizes=ui.build('siwc_smoke' if args.live else 'siwc_fixture')
    ad.install('-accel whpx -cpu host -nic none',f'model dns 443 api.openai.com {MODEL}\n',key='')
    with tempfile.TemporaryDirectory(prefix='eve-test-login-') as tmp:
        first=run(mode, folder, sizes, Path(tmp))
        if mode=='offline':
            second=run('returning', folder, sizes, Path(tmp))
            if (first['ext_agent_host_id']!=second['ext_agent_host_id'] or
                    second['client_id']!='oaiapp_offline' or 'agent_name_hint' in second or
                    any(first[k]==second[k] for k in ('nonce','state','code_challenge'))):
                raise SystemExit('Incorrect registration reuse')


if __name__ == '__main__':
    main()
