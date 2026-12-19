"""AD20, issue #65: the product scenario of the modern profile in QEMU, with a scripted model
(docs/AD20-Product.md). WHPX; no build host.

Usage: py -I tools/scripts/test_ad20_product.py [--from STAGE] [SDK image]
       py -I tools/scripts/test_ad20_product.py --bridge [model name]

--bridge runs only the stage `create`, with the real model (default: bridge_profile.py's active profile) through an AD14
bridge on the user's subscription, as test_ad15_ui.py --bridge does: it starts the bridge that
codex_bridge.pick chooses for the model (Codex for gpt-6.2-sol, otherwise the Claude Code bridge)
from that bridge's default directory, and stores a per-run Bridge.KEY and Bridge.CA.
It judges the outcome (a local build of Find, its install, `work done`, the launcher's Find, the
package) rather than the scripted steps, keeps target/ad20/real.log and real-*.ppm, and saves no
after-create.img. It never uses an API key.

The SDK image defaults to target/sdk/sdk.img (docs/AD17-SDK.md); without it the test is "not run"
(exit 2). Every file is under target/ad20/.
1. Starts the model server (model_server.py) with an `agent` mode whose replies come from the
   scripts below, picked by the user's latest prompt. No build service runs, and Agent.CFG has
   no build line: every build is the guest's own (AD17).
2. Builds the agent, the panel, the runtime `wasi`, the local `build`, AD25's broken.rs (as
   test_ad25_repair.py does) and the supervisor tools/fixtures/ad20/sup.rs, and one RAM disk image
   holding them; the network kernel K.efi (KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https)
   and the same kernel with KERNEL_UPDATE_FAULT=halt, signed with a throwaway key as a candidate.
3. Installs onto a blank 512 MiB disk with compatibility boots and stores the credential and
   Agent.CFG (test_ad15_agent.py's install), then writes K.efi and the image into slot A.
4. Runs the stages, each from the disk the stage before left, saved as after-<stage>.img, so
   --from STAGE reruns the chain from that stage on its predecessor's disk (Hard-Work-Decomposition
   Q3). Every boot goes through the AD19 boot selector and the installed slot, in the modern profile
   at 1280x800, with the SDK image as NVMe namespace 2, typing through the QEMU monitor:
     create   the panel on the new workspace Find: the model lists it, writes main.rs (the diff),
              builds Find 1 locally, asks for the install (y), tests it, runs `Find needle`, opens
              main.rs, launches Find and ends done; the launcher then starts Find; the supervisor
              exports Find.XFILE, which must equal the host's export of the same disk
     reboot   the launcher starts Find; the panel resumes Find's record; a deliberately failing
              change (match only at a line's start) is built as Find 2 and installed (y), its test
              fails and the model reads the diagnostics; the user returns to Find 1 (app_previous)
              and its revision's sources (restore), and Find finds the needle again
     update   a system candidate whose kernel halts at boot is written into slot B as a trial with
              two tries: two boots halt in it
     fault    the selector has rolled back to slot A (B failed, reason 2) with drive C intact; the
              supervisor installs AD25's faulting App, which faults; the panel on Fix finds the
              fault with the log, source and procs tools, repairs main.rs, builds App 2, installs,
              tests and launches it (test_ad25_repair.py's script)
     offline  the model fails (the server cuts its first reply): the task stops incomplete; the
              launcher still starts Find; a new panel session continues, and the model changes
              Find, builds Find 3, installs, tests and launches it, done
5. Writes target/ad20/evidence.txt: the revision, the image identities (SHA-256), each stage's run
   directory and serial log, and the screen dumps target/ad20/*.ppm.
Exit 1 on failure, 2 when not run. Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, openssl,
WSL's SDK image and the x86_64-unknown-none target.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import app_export  # noqa: E402
import bridge_profile  # noqa: E402
import check_install as ci  # noqa: E402
import claude_bridge  # noqa: E402
import codex_bridge  # noqa: E402
import guest_events  # noqa: E402
import mkimage  # noqa: E402
import model_server  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad15_agent as ad15  # noqa: E402
import test_ad15_ui as ui  # noqa: E402
import test_ad19_update as ad19  # noqa: E402
import test_ad25_repair as ad25  # noqa: E402
import test_ad6_memory as mem  # noqa: E402
import test_install  # noqa: E402

ROOT = ad15.ROOT
OUT = os.path.join(ROOT, 'target', 'ad20')
DISK = 'target/ad20/disk.img'
ui.OUT = ad15.OUT = ad25.OUT = OUT
ad15.DISK = ad19.DISK = DISK
# The serial must not hold the readiness word `ad20`: before the first guest event, run_kernel counts it in the text.
ad15.DRIVE = f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=prod0,drive=nv0'
DRIVE = (f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=prod0,id=nvme0,drive=nv0'
         ' -drive file={sdk},format=raw,if=none,id=sdk,readonly=on -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
STAGES = ['create', 'reboot', 'update', 'fault', 'offline']
NET = {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
QEMU = https.QEMU.format(legacy='on')
SIGN = [sys.executable, '-I', os.path.join(HERE, 'update_sign.py')]
ELFS = ('Ad20Sup.ELF', 'Agent.ELF', 'Panel.ELF', 'Wasi.ELF', 'Build.ELF', 'Broken.ELF')

# The application the model writes. Its test fails with a diagnostic at the line the failing
# change of stage `reboot` breaks.
FIND_RS = r'''#![no_std]
#![no_main]
extern crate alloc;

#[path = "tos.rs"]
mod tos;

use alloc::format;
use alloc::vec::Vec;

/// Appends `file:line: text` for each line of the workspace's files that holds `what`; the count.
fn find(what: &[u8], out: &mut Vec<u8>) -> u32 {
    let Some(dir) = tos::cwd().and_then(|d| d.strip_prefix(b"/")).filter(|d| !d.is_empty()) else {
        return 0;
    };
    let mut list = [0u8; 4096];
    let n = tos::dir_list(dir, &mut list).max(0) as usize;
    let mut hits = 0;
    for name in list[..n].split(|&c| c == 0).filter_map(|e| e.strip_prefix(b"f")) {
        let Ok(data) = tos::read_file(&[dir, b"/", name].concat(), 1 << 20) else { continue };
        if data.contains(&0) {
            continue; // not text, such as the built App.ELF
        }
        for (i, line) in data.split(|&c| c == b'\n').enumerate() {
            if line.windows(what.len()).any(|w| w == what) {
                hits += 1;
                out.extend_from_slice(name);
                out.extend_from_slice(format!(":{}: ", i + 1).as_bytes());
                out.extend_from_slice(line);
                out.push(b'\n');
            }
        }
    }
    hits
}

fn main() -> u32 {
    let mut out = Vec::new();
    match tos::args().nth(1) {
        Some(b"test") => {
            find(b"needle", &mut out);
            let ok = out.windows(23).any(|w| w == b"notes.txt:2: the needle");
            if !ok {
                tos::stderr(b"main.rs:@LINE@:16: error: find missed notes.txt:2\n");
            }
            tos::stdout(if ok { b"test find pass\ntests 1\n" } else { b"test find fail\ntests 1\n" });
            if ok { 0 } else { 1 }
        }
        Some(what) if !what.is_empty() => {
            let n = find(what, &mut out);
            out.extend_from_slice(format!("{n} matches\n").as_bytes());
            tos::stdout(&out);
            0
        }
        _ => {
            tos::stdout(b"usage: Find <text>, in a workspace: the lines that hold the text\n");
            0
        }
    }
}'''
MATCH = '            if line.windows(what.len()).any(|w| w == what) {'
LINE = FIND_RS.split('\n').index(MATCH) + 1
FIND_RS = FIND_RS.replace('@LINE@', str(LINE))
DIAG = f'main.rs:{LINE}:16: error: find missed notes.txt:2'
BAD = '            if line.starts_with(what) {'
# The line of main.rs that calls `find(b"needle", &mut out);`, one of the two lines of main.rs that
# `Find needle` matches, which the model then opens with `read main.rs`.
NEEDLE = next(l for l in FIND_RS.split('\n') if 'find(b"needle"' in l)
COUNT, COUNT_NEW = '"{n} matches\\n"', '"{n} matching lines\\n"'

# The user's lines, typed through QEMU's sendkey: only characters run_kernel.KEYS can type.
CREATE = 'Create an application Find that searches the files of this workspace for a text.'
FAIL = 'Make Find match only at the start of a line. Build, install and test it.'
OFFLINE = 'Make Find say matching lines instead of matches.'


def version(req):
    """The version the latest read result returned."""
    m = re.search(r'version ([0-9a-f]{16})', req['messages'][-1]['content'])
    return m[1] if m else '0'


def scripts(req):
    return {
        CREATE: ['Plan: list the workspace, write main.rs, build, install, test, use and launch Find.\n'
                 '@tool list\n@end',
                 'Creating Find.\n@tool patch main.rs new\n@with\n' + FIND_RS + '\n@end',
                 '@tool build Find 1\n@end', '@tool install\n@end', '@tool test Find\n@end',
                 '@tool run Find needle\n@end',
                 'The needle is in notes.txt and main.rs. Opening the source.\n@tool read main.rs\n@end',
                 '@tool launch Find needle\n@end',
                 'Find is built here, installed, tested and launched.\n@done Find searches this workspace'],
        FAIL: ['@tool read main.rs\n@end',
               f'Matching only at the start of a line.\n@tool patch main.rs {version(req)}\n{MATCH}\n@with\n{BAD}\n@end',
               '@tool build Find 2\n@end', '@tool install\n@end', '@tool test Find\n@end',
               f'The test failed.\n@tool diagnostics {last_id(req)}\n@end',
               'Find 2 fails its test: the needle of notes.txt is inside its line, so a match only at the '
               'start of a line misses it. Return to the last working version, Find 1.'],
        OFFLINE: ['@tool read main.rs\n@end',
                  f'@tool patch main.rs {version(req)}\n{COUNT}\n@with\n{COUNT_NEW}\n@end',
                  '@tool build Find 3\n@end', '@tool install\n@end', '@tool test Find\n@end',
                  '@tool launch Find needle\n@end',
                  'Find now says matching lines.\n@done Find 3 built, installed, tested and launched'],
    }


def last_id(req):
    ids = re.findall(r'@result (\d+) ', req['messages'][-1]['content'])
    return ids[-1] if ids else '0'


NAMES = {CREATE: 'create', FAIL: 'fail', OFFLINE: 'offline'}
cut = []   # the offline task's first exchange is cut once: the model fails


def script(req):
    msgs = req['messages']
    if msgs[0]['content'].split('\n')[0] == ad25.PROMPT:
        return ad25.script(req)
    at = max(((i, line) for i, m in enumerate(msgs) if m['role'] == 'user'
              for line in m['content'].split('\n') if line in NAMES), default=None)
    if at is None:
        return 'Nothing is scripted for this task.', '?'
    i, prompt = at
    step = sum(1 for m in msgs[i:] if m['role'] == 'assistant')
    seen = re.findall(r'@result (\d+) (\S+)[^\n]*\nstatus (\S+)', msgs[-1]['content'])
    note = f'{NAMES[prompt]} {step}' + ''.join(f' r{n} {t} {s}' for n, t, s in seen)
    if prompt == OFFLINE and not cut:
        cut.append(1)
        return None, note
    steps = scripts(req)[prompt]
    return (steps[step] if step < len(steps) else 'Nothing more is scripted.'), note


def path(name):
    return os.path.join(OUT, name)


def sha(p):
    with open(p, 'rb') as f:
        return hashlib.sha256(f.read()).hexdigest()


def build():
    """The images, the RAM disk image and the two kernels."""
    sizes = ad25.build()   # Agent, RBuild, Panel, UiSup, Wasi, Build, Broken
    subprocess.run([mem.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
                    '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
                    '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
                    '-o', path('Ad20Sup.ELF'), os.path.join(ROOT, 'tools', 'fixtures', 'ad20', 'sup.rs')], check=True)
    args = []
    for elf in ELFS[1:]:
        data = open(path(elf), 'rb').read()
        args.append(f'{len(data)} {zlib.crc32(data):08x}')
    over = path('overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf in ELFS:
        shutil.copyfile(path(elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Ad20Sup.ELF {" ".join(args)}\n' + ''.join(f'/Modern/{e}\n' for e in ELFS[1:]))
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    with open(path('Slot.IMG'), 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    os.environ.update(NET)
    for fault, name in (('halt', 'K-halt.efi'), (None, 'K.efi')):
        if fault:
            os.environ['KERNEL_UPDATE_FAULT'] = fault
        mem.build_kernel()
        os.environ.pop('KERNEL_UPDATE_FAULT', None)
        shutil.copyfile(mem.KERNEL, path(name))
    shutil.rmtree(path('key'), ignore_errors=True)
    subprocess.run(SIGN + ['init', '--dir', path('key')], check=True, stdout=subprocess.DEVNULL)
    subprocess.run(SIGN + ['sign', path('K-halt.efi'), path('Slot.IMG'), 'ad20-halt', path('Halt'),
                           '--dir', path('key')], check=True, stdout=subprocess.DEVNULL)


def setup(base, cfg, files=(), *, install_profile=None, key=model_server.KEY):
    """A fresh installed disk with the credential `key` (none when empty), Agent.CFG and the
    top-level `files`, slot A holding K.efi and Slot.IMG."""
    for k in (*NET, 'KERNEL_UPDATE_FAULT'):
        os.environ.pop(k, None)
    ad15.install(base, cfg, key=key, files=files, install_profile=install_profile)
    with open(path('Slot.IMG'), 'rb') as f, open(path('K.efi'), 'rb') as k:
        man = ci.manifest(k.read(), f.read())
    with open(path('Inst.MAN'), 'wb') as f:
        f.write(man)
    open(path('Inst.SIG'), 'wb').close()
    ad19.write_slot('a', path('K.efi'), path('Slot.IMG'), path('Inst.MAN'), path('Inst.SIG'))


def smoke_runs():
    """run_kernel.new_run_dir includes the caller's PID. Ignore concurrent boots in other processes."""
    return set((Path(ROOT) / run_kernel.RUNS).glob(f'*-{os.getpid()}-*'))


def matching_events(record, serial):
    """Decode the same bytes we hash. JSON booleans and floats can compare equal to Python ints."""
    decoder = guest_events.Decoder()
    events = decoder.feed(serial)
    decoder.finish()
    counters = {key: getattr(decoder, key) for key in (
        'bytes_seen', 'lines_seen', 'events_seen', 'ignored_lines',
        'malformed_lines', 'oversized_lines', 'truncated_lines')}
    return (type(record['schema']) is int and record['schema'] == 1
            and record['serial_present'] is True and record['error'] is None
            and record['limit'] is None and decoder.limit is None
            and record['counters'] == counters and all(type(n) is int for n in record['counters'].values())
            and record['events'] == events and all(type(e['version']) is int for e in record['events']))


def successful_run(before, log):
    new = smoke_runs() - before
    if len(new) != 1:
        return None
    run = new.pop()
    try:
        manifest = json.loads((run / 'run.json').read_text(encoding='utf-8'))
        result = manifest['result']
        # This boot passes no shot to run_kernel. The kernel writes zero to isa-debug-exit,
        # so QEMU returns 1. A host error can also return 1. Require the final guest event.
        evidence = manifest['guest_events']
        serial = log.encode('latin-1')
        halt = dict(version=1, kind='diagnostic', level='info', code='termination.halt', message='halt requested')
        ending = ('\nmodern: every process has ended\n\n'
                  '@TOS-EVENT\t1\tdiagnostic\tinfo\ttermination.halt\thalt requested\n')
        if (manifest['id'] == run.name and 'failed_stage' not in result
                and manifest['qemu']['debug_exit'] is True
                and type(result['qemu_exit']) is int and result['qemu_exit'] == 1
                and result['timed_out'] is False and result['keys_typed'] is True
                and result['serial_sha256'] == hashlib.sha256(serial).hexdigest()
                and matching_events(evidence, serial) and evidence['events'][-1:] == [halt]
                and log.replace('\r\n', '\n').endswith(ending)):
            return run
    except (OSError, ValueError, KeyError, TypeError):
        pass
    return None


def boot(name, sdk, keys, timeout=900):
    os.environ.update(NET)
    os.environ['TOS_QEMU_ARGS'] = QEMU + DRIVE.format(sdk=sdk)
    if name == 'real':
        before = smoke_runs()
    log = run_kernel.run(timeout=timeout, keys=keys, ready=('ad20', 1), selector=True, boot_profile=b'modern')
    run = successful_run(before, log) if name == 'real' else test_install.last_run()
    with open(path(f'{name}.log'), 'w', newline='\n') as f:
        f.write(log)
    for l in ad15.text(log):
        if l.startswith(('sup ', 'select: ', 'update: ')) or (l.startswith('panel ') and ' | ' not in l):
            print(f'  [{name}]', l[:160])
    return log, run


def shot(name):
    return ui.mon('screendump ' + path(name + '.ppm').replace(os.sep, '/')) + '\x01'


W = ui.wait
LAUNCH_FIND = lambda downs: ui.key('alt-spc') + ui.key('down') * downs + ui.key('ret') + W('sup Find exit')  # noqa: E731
RESUME = ui.AGENT_BUTTON + 'Find\n' + W('panel agent agent resume Find') + W('panel view Status ') + '\x01'
P = 'panel agent agent '
KEYS = {
    'create': ''.join([
        ui.AGENT_BUTTON, 'Find\n', W(P + 'work waiting no task yet'), CREATE + '\n',
        W(P + 'result 2 success'), '\x01', shot('create-diff'),
        W('panel confirm? Find'), '\x01', 'y', W('panel view Status done'), '\x01', shot('create-done'),
        ui.key('ctrl-q'), W('sup AgentPanel exit'),
        LAUNCH_FIND(2),   # Agent, AgentPanel, Find, build, wasi
    ]),
    'reboot': ''.join([
        LAUNCH_FIND(2), RESUME, FAIL + '\n', W('panel confirm? Find'), '\x01', 'y',
        W(P + 'work waiting'), '\x01', shot('reboot-failed'), ui.key('ctrl-q'),
    ]),
    'fault': ''.join([
        ui.AGENT_BUTTON, 'Fix\n', W(P + 'work waiting no task yet'), ad25.PROMPT + '\n',
        W('panel confirm? Fix'), '\x01', 'y', W(P + 'work done'), '\x01', shot('fault-repaired'), ui.key('ctrl-q'),
    ]),
    'offline': ''.join([
        RESUME, OFFLINE + '\n', W(P + 'work incomplete model error'), '\x01', shot('offline-model-down'),
        ui.key('ctrl-q'), W('sup AgentPanel exit'),
        LAUNCH_FIND(3),   # Agent, AgentPanel, App, Find, build, wasi
        RESUME, 'continue\n', W('panel confirm? Find'), '\x01', 'y', W('panel view Status done'), '\x01',
        shot('offline-done'), ui.key('ctrl-q'),
    ]),
}


def served(srv, *wants):
    notes = [n for m, n in srv.log if m == 'agent']
    return [f'model server: missing {w!r}' for w in wants
            if not any(n == 'served ' + w or n.startswith('served ' + w + ' ') for n in notes)]


def common(log, lines):
    """test_ad15_agent's checks; no build host: no remote location, no adapter."""
    bad = ad15.common(log, lines)
    # The supervisor exits 1 when it could not store the next stage.
    if 'proc 1 exit 0' not in lines:
        bad.append('the supervisor did not exit 0')
    if any('location remote' in l or 'RBuild' in l or l.startswith('panel view Build Remote') for l in lines):
        bad.append('a remote build or the build adapter appears')
    return bad


def judge_create(log, srv):
    lines = ad15.text(log)
    bad = common(log, lines)
    ui.ordered(bad, lines, [
        'sup stage create', 'sup create setup ready', 'ready ad20', 'sup started AgentPanel', 'panel start Find',
        P + 'work new Find', P + 'tool 1 list', P + 'result 1 success',
        P + 'tool 2 patch main.rs new', P + '| +fn main() -> u32 {', P + 'result 2 success',
        P + 'tool 3 build Find 1 location local',
        'panel view Build Local - rustc.wasm and wild.wasm of the SDK drive L, project Find, app Find 1',
        P + '| build built: Find/App.ELF', P + 'result 3 success',
        'panel confirm? Find', 'panel confirmed Find', 'sup install 0', P + 'result 4 success',
        P + 'tool 5 test Find', P + 'result 5 success',
        P + 'tool 6 run Find needle', P + '| notes.txt:2: the needle is here', P + 'result 6 success',
        P + 'tool 7 read main.rs', P + '| ' + NEEDLE, P + 'result 7 success',
        P + 'tool 8 launch Find needle', P + 'result 8 success',
        'panel view Status done complete; the records prove it', 'panel bye', 'sup AgentPanel exit 0',
        'shell launch Find', 'sup started Find', 'sup Find said usage: Find <text>', 'sup Find exit 0',
        'sup export Find ', 'sup stage create done, next reboot',
    ])
    if not re.search(r'^sup export Find [1-9]\d*$', '\n'.join(lines), re.M):
        bad.append('the export of Find failed')
    return bad + served(srv, 'create 3 r3 build success', 'create 4 r4 install success',
                        'create 5 r5 test success', 'create 8 r8 launch success')


def check_package(disk, exact=True):
    """The guest's Find.XFILE must equal the host's export of the same disk. Unless `exact`, the
    package may hold more sources than the scripted application's."""
    host = app_export.export(os.path.join(ROOT, disk), 'Find', path('Find.XFILE'))
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(os.path.join(ROOT, disk), tmp)
        guest = open(os.path.join(tmp, 'Modern', 'Files', 'Find.XFILE'), 'rb').read()
    bad = [] if guest == host else [f'the guest package ({len(guest)} bytes) differs from the host export ({len(host)})']
    members = list(dict(app_export.unpack(guest)))
    want = ['App.TXT', 'App.ELF', 'Build.REC', 'src/main.rs', 'src/tos.rs']
    if (members != want) if exact else not set(want) <= set(members):
        bad.append(f'package members {members}, expected {want}')
    print(f'  package Find.XFILE: {len(guest)} bytes, sha256 {hashlib.sha256(guest).hexdigest()}, {members}')
    return bad


def judge_reboot(log, srv):
    lines = ad15.text(log)
    bad = common(log, lines)
    ui.ordered(bad, lines, [
        'sup stage reboot', 'ready ad20', 'shell launch Find', 'sup Find said usage: Find <text>', 'sup Find exit 0',
        'sup started AgentPanel', 'panel start Find', P + 'resume Find: 8 invocations, 9 exchanges, 0 interrupted',
        P + 'tool 9 read main.rs', P + 'result 9 success', P + 'tool 10 patch main.rs ', P + 'result 10 success',
        P + 'tool 11 build Find 2 location local', P + 'result 11 success',
        'panel confirm? Find', 'panel confirmed Find', 'sup install 0', P + 'result 12 success',
        P + 'tool 13 test Find', P + 'result 13 failed', P + 'tool 14 diagnostics 13', P + '| ' + DIAG,
        P + 'result 14 success', P + 'work waiting', 'panel bye', 'sup AgentPanel exit 0',
        'sup previous Find 1 revision Some(1) restore 0', 'sup main.rs ', 'sup Find said notes.txt:2: the needle is here',
        'sup Find needle exit Some(0)', 'sup stage reboot done, next fault',
    ])
    if 'app install: Find version 2' not in log:
        bad.append('Find 2 was not installed')
    if not any(l.startswith('sup main.rs ') and l.endswith('bad change false') for l in lines):
        bad.append('the restored main.rs still holds the failing change')
    return bad + served(srv, 'fail 2 r10 patch success', 'fail 4 r12 install success', 'fail 5 r13 test failed',
                        'fail 6 r14 diagnostics success')


def judge_halt(log):
    bad = [f'missing: {w}' for w in ('select: starting slot B as a trial', 'update: fault point halt, halting')
           if w not in log]
    return bad + (['the supervisor ran in the halting candidate'] if 'sup stage' in log else [])


def judge_fault(log, srv):
    lines = ad15.text(log)
    bad = common(log, lines)
    if not re.search(r'^proc \d+ fault 14 err \S+ rip \S+ cr2 0x1c\r?$', log[:log.find('ready ad20')], re.M):
        bad.append('the installed App did not fault with vector 14 before the agent ran')
    p = P
    ui.ordered(bad, lines, [
        'select: starting slot A', 'sup stage fault', 'sup slots booted 0 active 0 trial 255 confirmed 1 failed 1 reason 2',
        'sup fault setup ready App exit Some(-114)', 'ready ad20', 'sup started AgentPanel', 'panel start Fix',
        p + 'tool 1 log App location guest deadline 5s', p + 'result 1 success',
        p + 'tool 2 source App', p + '| App was installed from project Fix, this workspace', p + 'result 2 success',
        p + 'tool 3 doc doc/SDK.TXT 0 2048', p + 'result 3 success', p + 'tool 4 procs', p + 'result 4 success',
        p + 'result 5 success', p + 'result 6 success', p + 'tool 7 build App 2 location local', p + 'result 7 success',
        'panel confirm? Fix', 'panel confirmed Fix', 'sup install 0', p + 'result 8 success', p + 'result 9 success',
        p + 'result 10 success', p + '| ready: "the square of 7 is 49"; exited 0', p + 'result 11 success',
        'panel view Status done complete; the records prove it', 'panel bye', 'sup AgentPanel exit 0',
        'sup stage fault done, next offline',
    ])
    if not any(l.startswith(p + '| #') and ' fault App: proc ' in l and ' fault 14 ' in l for l in lines):
        bad.append('the log tool did not show App\'s fault record')
    if 'app install: App version 2' not in log:
        bad.append('App version 2 was not installed')
    return bad + served(srv, 'repair 1 r1 log success', 'repair 6 r6 patch success', 'repair 7 r7 build success',
                        'repair 9 r9 test success')


def judge_offline(log, srv):
    lines = ad15.text(log)
    bad = common(log, lines)
    ui.ordered(bad, lines, [
        'sup stage offline', 'ready ad20', 'sup started AgentPanel', 'panel start Find', P + 'resume Find: 14 invocations',
        P + 'work incomplete model error ', 'panel bye', 'sup AgentPanel exit 0',
        'shell launch Find', 'sup started Find', 'sup Find said usage: Find <text>', 'sup Find exit 0',
        'sup started AgentPanel', 'panel start Find', P + 'resume Find: 14 invocations',
        P + 'tool 15 read main.rs', P + 'result 15 success', P + 'tool 16 patch main.rs ', P + 'result 16 success',
        P + 'tool 17 build Find 3 location local', P + 'result 17 success',
        'panel confirm? Find', 'panel confirmed Find', 'sup install 0', P + 'result 18 success',
        P + 'tool 19 test Find', P + 'result 19 success', P + 'tool 20 launch Find needle',
        P + '| ready: "main.rs:', P + 'result 20 success',
        'panel view Status done complete; the records prove it', 'panel bye', 'sup AgentPanel exit 0',
        'sup stage offline done, next done',
    ])
    if 'app install: Find version 3' not in log:
        bad.append('Find 3 was not installed')
    if not any(n.startswith('dropped offline 0') for m, n in srv.log if m == 'agent'):
        bad.append('the model server did not cut the offline task\'s first reply')
    return bad + served(srv, 'offline 3 r17 build success', 'offline 5 r19 test success', 'offline 6 r20 launch success')


def real(model, sdk):
    """--bridge: the stage `create` with the real model through the AD14 bridge that
    codex_bridge.pick chooses for `model`, on the user's subscription. The model chooses its own
    steps, so the oracle is the outcome, not the scripted order."""
    if not claude_bridge.MODEL.fullmatch(model):
        raise SystemExit('invalid bridge model name')
    kind, bridge_dir, cli = codex_bridge.pick(model)
    with open(os.path.join(bridge_dir, 'guest', 'Bridge.CA')) as f:
        ca = f.read().strip()
    secret = secrets.token_hex(32)
    build()
    keys = ''.join([
        ui.AGENT_BUTTON, 'Find\n', W(P + 'work waiting no task yet'), CREATE + '\n', W(P + 'exchange 1'),
        W('panel confirm? Find'), '\x01', shot('real-confirm'), 'y', W(P + 'work '), '\x01', shot('real-done'),
        ui.key('ctrl-q'), W('sup AgentPanel exit'), LAUNCH_FIND(2),
    ])
    # Only this listener accepts the guest key, even if an interrupted install leaves a disk behind.
    bridge = kind(bridge_dir, port=0, cli=cli, deadline=110)
    bridge.token = secret.encode()
    try:
        bridge.start()
        try:
            setup(os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host'),
                  f'model 10.0.2.2 {bridge.port} {claude_bridge.NAME} {model}\n',
                  files=[('Bridge.KEY', secret), ('Bridge.CA', ca)])
        finally:
            ui.scrub(secret)
        # Let boot/key failures propagate. The latest serial file may belong to a previous run.
        log, run = boot('real', sdk, keys, timeout=2100)
    finally:
        bridge.token = secrets.token_hex(32).encode()
        stopped = bridge.stop()
    if run is None:
        print('FAIL no matching successful QEMU run for the smoke transcript')
        return 1
    at = f'{claude_bridge.NAME}:{bridge.port}'
    lines = ad15.text(log)
    for l in lines:
        if l.startswith(P) and ' | ' not in l or l.startswith(('panel confirm', 'sup Find', 'sup export')):
            print(' ', l[:200])
    print(f'  run {os.path.relpath(run, ROOT)}, log target/ad20/real.log, bridge log {bridge.log}')
    bad = common(log, lines) + (['the bridge credential appears in the serial log'] if secret in log else [])
    ui.ordered(bad, lines, [
        'sup stage create', 'sup create setup ready', 'ready ad20', 'panel start Find', P + 'work new Find',
        f'{P}exchange 1 inference remote model {model} at {at}', 'panel confirm? Find', 'panel confirmed Find',
        'sup install 0', P + 'work done', 'panel view Status done', 'sup AgentPanel exit 0', 'shell launch Find', 'sup started Find',
        'sup Find exit ', 'sup export Find ', 'sup stage create done, next reboot',
    ])
    if not any(re.match(P + r'tool \d+ build Find \S+ location local', l) for l in lines):
        bad.append('no local build of Find')
    exits = [l.removeprefix('sup Find exit ') for l in lines if l.startswith('sup Find exit ')]
    if exits != ['0'] and exits != ['2']:
        bad.append('expected one Find exit with status 0 or usage status 2')
    # The key sequence supplies exactly one answer. Reject extra prompts, including other apps.
    answers = [l for l in lines if l.startswith(('panel confirm?', 'panel confirmed ', 'sup install '))]
    if answers != ['panel confirm? Find', 'panel confirmed Find', 'sup install 0']:
        bad.append('expected one answered install prompt and a successful install')
    exchanges = [l for l in lines if l.startswith(P + 'exchange ')]
    if not exchanges or not stopped or bridge.log != ['served'] * len(exchanges):
        bad.append(f'expected {len(exchanges)} served outcomes, got {bridge.log}, stopped={stopped}')
    if not bad:
        bad += check_package(DISK, exact=False)
    for b in bad:
        print('FAIL', b)
    print('test_ad20_product real model:', 'FAIL' if bad else 'ok (judge the lines above by hand)')
    return 1 if bad else 0


def main():
    a = sys.argv[1:]
    if a[:1] == ['--bridge']:
        if len(a) > 2:
            raise SystemExit('usage: test_ad20_product.py --bridge [model name]; the SDK image is target/sdk/sdk.img')
        sdk = os.path.join('target', 'sdk', 'sdk.img')
        if not os.path.isfile(os.path.join(ROOT, sdk)):
            raise SystemExit(f'--bridge needs {sdk}')
        os.makedirs(OUT, exist_ok=True)
        return real(a[1] if len(a) > 1 else bridge_profile.model(), sdk)
    start = 'create'
    if a[:1] == ['--from']:
        if len(a) < 2 or a[1] not in STAGES:
            raise SystemExit(f'usage: test_ad20_product.py [--from {"|".join(STAGES)}] [SDK image]')
        start, a = a[1], a[2:]
    sdk = a[0] if a else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        print(f'not run: no SDK image {sdk} (docs/AD17-SDK.md, "Commands")')
        return 2
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    i = STAGES.index(start)
    # Agent.CFG on the saved disks names the model server's port, so a rerun from a stage binds it again.
    if i:
        saved = path(f'after-{STAGES[i - 1]}.img')
        if not os.path.isfile(saved) or not os.path.isfile(path('port.txt')):
            raise SystemExit(f'no {saved} or port.txt: run the stages before {start} first')
        port = int(open(path('port.txt')).read())
        try:
            srv = model_server.Server(script=script, agent_port=port)
        except OSError as e:
            print(f'FAIL port {port} of the saved Agent.CFG is busy ({e}); rerun from create')
            return 1
    else:
        srv = model_server.Server(script=script)
        with open(path('port.txt'), 'w', newline='\n') as f:
            f.write(f'{srv.ports["agent"]}\n')
    # The model profile only: no build line, no build host.
    cfg = f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad15.MODEL}\n'
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5', 'KERNEL_UPDATE_FAULT'):
        os.environ.pop(k, None)
    build()
    if i:
        ad19.copy(saved, os.path.join(ROOT, DISK))
    else:
        setup(base, cfg)
    evidence = [f'revision {git("rev-parse", "HEAD")}{" (with local changes)" if git("status", "--porcelain") else ""}',
                f'sdk {sdk} sha256 {sha(os.path.join(ROOT, sdk))}']
    evidence += [f'{n} sha256 {sha(path(n))}' for n in ('K.efi', 'K-halt.efi', 'Slot.IMG', 'Halt.MAN', *ELFS)]
    if i:
        evidence.append(f'rerun from {start}: the digests above are this build; slot A of the saved disk holds '
                        'the build of the run that made it')
    bad = []
    for stage in STAGES[i:]:
        print(f'== {stage}')
        for p in (f for f in os.listdir(OUT) if f.startswith(stage + '-') and f.endswith('.ppm')):
            os.remove(path(p))
        srv.log.clear()
        cut.clear()   # the offline stage's model failure, once per run of the stage
        if stage == 'update':
            ad19.tool('write-slot', DISK, 'b', path('K-halt.efi'), path('Slot.IMG'), path('Halt.MAN'), path('Halt.SIG'))
            _, nxt, _ = ad19.state()
            ad19.tool('write-record', DISK, str(nxt), 'trial=1', 'tries=2', 'stamp_b=slot')
            f = []
            for n in (1, 2):
                log, run = boot(f'update-{n}', sdk, None, timeout=120)
                evidence.append(f'stage update boot {n}: run {os.path.relpath(run, ROOT)}')
                f += [f'boot {n}: {x}' for x in judge_halt(log)]
        else:
            log, run = boot(stage, sdk, KEYS[stage])
            evidence.append(f'stage {stage}: run {os.path.relpath(run, ROOT)}, log target/ad20/{stage}.log')
            if 'refused: CPU lacks' in log:
                print('not run: the CPU lacks a feature the modern profile needs')
                return 2
            f = {'create': judge_create, 'reboot': judge_reboot, 'fault': judge_fault,
                 'offline': judge_offline}[stage](log, srv)
            if stage == 'create' and not f:
                f += check_package(DISK)
            if stage == 'fault' and not f:
                r, _, ok = ad19.state()
                print(f'  record {r}, slots verify {ok}')
                if not r or (r['active'], r['failed'], r['reason']) != (0, 1, 2):
                    f.append(f'the record after the rollback: {r}')
        bad += [f'{stage}: {x}' for x in f]
        if f:
            break
        ad19.copy(os.path.join(ROOT, DISK), path(f'after-{stage}.img'))
    evidence += [f'screen target/ad20/{n}' for n in sorted(os.listdir(OUT)) if n.endswith('.ppm')]
    evidence.append(f'result {"FAIL" if bad else "ok"}')
    with open(path('evidence.txt'), 'w', newline='\n') as f:
        f.write('\n'.join(evidence + [f'FAIL {b}' for b in bad]) + '\n')
    for b in bad:
        print('FAIL', b)
    print('test_ad20_product:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, capture_output=True, text=True).stdout.strip()


if __name__ == '__main__':
    sys.exit(main())
