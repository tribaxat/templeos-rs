"""AD26.1 (issue #596): measure WASI builds of seven third-party tools (docs/AD26-WASI-Survey.md).

Usage: py -I tools/scripts/ad26_survey.py --fetch     download the pinned files (needs the network)
       py -I tools/scripts/ad26_survey.py --build     try the unmodified upstream sources in WSL
       py -I tools/scripts/ad26_survey.py --imports   digest and imports of every module
       py -I tools/scripts/ad26_survey.py [GROUP...]  run the modules in QEMU, one boot per group
       py -I tools/scripts/ad26_survey.py --test      self-check of the module reader, no files or VM

Everything lands in target/ad26-survey. Downloads are data: archives are read by name and nothing from them
runs on the host outside the WSL build. The QEMU run needs the output of --fetch and --build, and
target/ad26/lua.wasm from test_ad26_wasi.py. A supervisor starts `wasi run` with launch(), without Term. The
script prints what each module does and exits 1 when that differs from CASES.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import zipfile

sys.path.insert(0, os.path.dirname(__file__))
import run_kernel  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_ad12_terminal as term  # noqa: E402
import test_ad17_wasi as compiler  # noqa: E402
import test_ad26_wasi as ad26  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = Path(ROOT, 'target', 'ad26-survey')
DISK = 'target/ad26-survey/disk.img'
BASE = '-accel whpx -cpu host'

# The four files that test_ad26_wasi.py pins, and the survey's own.
SOURCES = ad26.SOURCES | {
    'curl.tar.xz': ('https://curl.se/download/curl-8.24.0.tar.xz',
                    'fc2186817a3966cc99567da5d7284bcd5ed0538d654a634f666ebeeeebe4b174'),
    'git.tar.xz': ('https://www.kernel.org/pub/software/scm/git/git-2.56.1.tar.xz',
                   'f0b0bf89264b9bd2e1c640363e7529643989da76281600473c50745cd34a607f'),
    'busybox.tar.bz2': ('https://www.busybox.net/downloads/busybox-1.37.0.tar.bz2',
                        '3311dff32e746499f4df0d5df04d7eb396382d7e108bb9250e7b519b837043a4'),
    'sqlite-wasm.zip': ('https://sqlite.org/2025/sqlite-wasm-3500400.zip',
                        '36f8ad58338ddfa09080ff921a1fe3566e33e5a88b97b650495a7f4a1c1497df'),
    'lua-antonz.tgz': ('https://registry.npmjs.org/@antonz/lua-wasi/-/lua-wasi-5.4.6.tgz',
                       '2b69ee6e70c4e1ed4c7b30488a7464e11303b2f54941dc54bd5d02ff1ce54a49'),
    'sqlite-antonz.tgz': ('https://registry.npmjs.org/@antonz/sqlite-wasi/-/sqlite-wasi-3.44.2.tgz',
                          'bebbd95468fe448d8e072bc5cea065ca655b060438e4f487989bffb478ea2bed'),
    'sqlite-breeze.tgz': ('https://github.com/breeze833/sqlite-wasi/releases/download/v3.54.1/sqlite-wasi-3.54.1.tgz',
                          '9d1c4268984c54d45201d0eccb5877edd6221a9c7a5ca36773b87e09b7a398e3'),
    'jq-wasmer.tgz': ('https://cdn.wasmer.io/packages/_/jq/jq-0.1.0.tar.gz',
                      'e514ad96b54ae0fc8819ff9637f632196ec6d66e07c63b7f6b83d1f1a412a497'),
    'curl-wasmer.tgz': ('https://cdn.wasmer.io/packages/curl/curl/'
                        'curl-8.4.0build.05-f6f41130-2151-44ae-8278-6bb9139846cb.tar.gz',
                        'fdf0f2916f48a65d6e2bcf2bcdaa72e819d4027a6628b85185803f26fcdd8765'),
    'busybox-breeze.wasm': ('https://github.com/breeze833/busybox-wasi/releases/download/v1.38.0-build1/busybox.wasm',
                            '65692c9a623f5707bc72fbbc7f5ca3d46e1a87df7cab2561c49fa981790f73cc'),
}
# Published modules inside an archive: module name, archive, member.
MEMBERS = [
    ('lua-antonz', 'lua-antonz.tgz', 'package/dist/lua.wasm'),
    ('sqlite-antonz', 'sqlite-antonz.tgz', 'package/dist/sqlite.wasm'),
    ('sqlite-breeze', 'sqlite-breeze.tgz', 'package/bin/sqlite3.wasm'),
    ('sqlite-official', 'sqlite-wasm.zip', 'sqlite-wasm-3500400/jswasm/sqlite3.wasm'),
    ('jq-wasmer', 'jq-wasmer.tgz', 'jq-1.6/jq.wasm'),
    ('curl-wasmer', 'curl-wasmer.tgz', 'curl.wasm'),
]
KINDS = ['func', 'table', 'memory', 'global', 'tag']


def imports(data):
    """The (module, name, kind) imports of a core module; a component has a different version word."""
    if data[:4] != b'\0asm':
        raise ValueError('not a WebAssembly file')
    if data[4:8] != b'\1\0\0\0':
        raise ValueError('a component, not a core module')
    at = 8

    def byte():
        nonlocal at
        at += 1
        return data[at - 1]

    def leb():
        value = shift = 0
        while True:
            b = byte()
            value |= (b & 127) << shift
            if b < 128:
                return value
            shift += 7

    def name():
        nonlocal at
        n = leb()
        at += n
        return data[at - n:at].decode()

    def limits():
        flags = leb()
        leb()
        if flags & 1:
            leb()

    while at < len(data):
        section, size = byte(), leb()
        if section != 2:
            at += size
            continue
        found = []
        for _ in range(leb()):
            module, field, kind = name(), name(), byte()
            if kind == 0:
                leb()
            elif kind == 1:
                byte()
                limits()
            elif kind == 2:
                limits()
            elif kind == 3:
                byte()
                byte()
            elif kind == 4:
                byte()
                leb()
            else:
                raise ValueError(f'import kind {kind}')
            found.append((module, field, KINDS[kind]))
        return found
    return []


def recorded():
    """The Preview 1 calls that wasirt implements, read from its CALLS table."""
    text = Path(ROOT, 'wasirt', 'src', 'lib.rs').read_text(encoding='utf-8')
    table = text.split('"args_get",', 1)[1].split('];', 1)[0]
    return {'args_get'} | {x.strip().strip('"') for x in table.split(',') if x.strip()}


def verified(name):
    path = OUT / name
    if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != SOURCES[name][1]:
        raise SystemExit(f'missing or stale {path}, run --fetch')
    return path


def fetch():
    jobs = []
    for name, (url, _) in SOURCES.items():
        if not (OUT / name).exists():
            jobs.append(subprocess.Popen(['curl.exe', '-fsSL', '--remove-on-error', '-m', '120', url, '-o', OUT / name]))
    if any([job.wait() for job in jobs]):
        raise SystemExit('a download failed')
    for name in SOURCES:
        verified(name)
    for module, archive, member in MEMBERS:
        path = verified(archive)
        if archive.endswith('.zip'):
            with zipfile.ZipFile(path) as z:
                data = z.read(member)
        else:
            with tarfile.open(path) as t:
                data = t.extractfile(member).read()
        (OUT / f'{module}.wasm').write_bytes(data)


def show_imports():
    known = recorded()
    for path in [*sorted(OUT.glob('*.wasm')), *ad26.OUT.glob('lua.wasm')]:   # the adapted Lua last
        data = path.read_bytes()
        print(f'{path.stem}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}')
        try:
            found = imports(data)
        except ValueError as err:
            print('  ', err)
            continue
        inside = sorted(n for m, n, _ in found if m == 'wasi_snapshot_preview1' and n in known)
        outside = sorted(f'{m}::{n}' + ('' if k == 'func' else f' ({k})') for m, n, k in found
                         if m != 'wasi_snapshot_preview1' or n not in known)
        print(f'   {len(inside)} recorded:', ' '.join(inside))
        print(f'   {len(outside)} outside:', ' '.join(outside))


# Project files of every boot.
FILES = {
    'test.lua': "local f = io.open('out.txt', 'w') f:write('from ', _VERSION) f:close()\n"
                "for l in io.lines('out.txt') do print(l .. ' ' .. 6*7) end\n",
    'pcall.lua': "print(pcall(error, 'caught'))\n",
    'test.js': "print('QuickJS ' + 7*7)\n",
    'file.js': "let f = std.open('js.txt', 'w'); f.puts('kept'); f.close(); print(std.loadFile('js.txt'))\n",
    'mkdir.js': "print('mkdir ' + os.mkdir('dir'))\n",
    'timer.js': "os.setTimeout(() => print('timer'), 10)\n",
    'data.json': '{"answer":42,"name":"wasi"}\n',
}
NONE = ['-cmd', '.log stderr', '-vfs', 'unix-none']
WRITE = 'create table t(x); insert into t values(42);'
# group: (module, arguments, measured status, text that one line of its output or the runtime's note holds)
CASES = {
    'scripts': [
        ('lua-adapted', ['test.lua'], 0, 'out from Lua 5.4 42'),
        ('lua-adapted', ['pcall.lua'], 125, 'trap: wasm `unreachable` instruction executed'),
        ('src-lua_shim', ['test.lua'], 125, 'invalid module: exceptions proposal not enabled'),
        ('lua-antonz', ['test.lua'], 125, 'call outside the recorded set: wasi_unstable::fd_prestat_get'),
        ('quickjs', ['test.js'], 0, 'out QuickJS 49'),
        ('quickjs', ['--std', 'file.js'], 0, 'out kept'),
        ('quickjs', ['--std', 'mkdir.js'], 0, 'out mkdir -63'),
        ('quickjs', ['--std', 'timer.js'], 125, 'call outside the recorded set: wasi_snapshot_preview1::poll_oneoff'),
        ('src-jq_src', ['.answer', 'data.json'], 0, 'out 42'),
        ('src-jq_src', ['.name|test("^w.s")', 'data.json'], 0, 'out true'),
        ('src-jq_src', ['.', 'test.lua'], 5, 'err jq: parse error'),
        ('jq-wasmer', ['.answer', 'data.json'], 125, 'call outside the recorded set: wasi_unstable::fd_prestat_get'),
        ('busybox-breeze', ['echo', 'hi'], 125, 'invalid module: exceptions proposal not enabled'),
    ],
    'data': [
        ('sqlite-antonz', ['-version'], 125, 'call outside the recorded set: wasi_unstable::fd_prestat_get'),
        ('sqlite-official', [], 125, 'cannot find definition for import (env,memory)'),
        ('sqlite-breeze', [':memory:', 'select 6*7;'], 0, 'out 42'),
        ('sqlite-breeze', ['b.db', WRITE], 1, 'access permission denied (3)'),
        ('src-sqlite_nosystem', [':memory:', 'select 6*7;'], 0, 'out 42'),
        ('src-sqlite_nosystem', ['s.db', WRITE], 3, 'access permission denied (3)'),
        # Each step past the first failure: no lock directory, no journal file, no fd_sync.
        ('src-sqlite_nosystem', [*NONE, 'p.db', WRITE], 10, 'err (1802) statement aborts'),
        ('src-sqlite_nosystem', [*NONE, 'p.db', 'pragma journal_mode=memory; ' + WRITE], 125,
         'call outside the recorded set: wasi_snapshot_preview1::fd_sync'),
        ('src-sqlite_nosystem', [*NONE, 'q.db', 'pragma journal_mode=memory; pragma synchronous=off; ' + WRITE], 0,
         'out memory'),
        ('src-sqlite_nosystem', [*NONE, 'q.db', 'select x from t;'], 0, 'out 42'),
        ('src-sqlite_nosystem', [*NONE, 'q.db', 'pragma synchronous=off; insert into t values(1); '
                                 'select sum(x) from t;'], 0, 'out 43'),
        ('curl-wasmer', ['--version'], 125, 'invalid module: threads must be enabled for shared memories'),
    ],
}

SUP = r"""
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../tools/sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../tools/fixtures/session.rs"]
mod session;
use alloc::{format, vec::Vec};
use session::put;
use tos::*;

/// Runs `wasi run ARGS` in /demo without input and logs each line of its streams and its status.
fn case(index: usize, args: &[&str]) {
    let mut req = (args.len() as u32 + 2).to_le_bytes().to_vec();
    for a in ["wasi", "run"].iter().chain(args).chain(&["/demo"]) {
        req.extend_from_slice(a.as_bytes());
        req.push(0);
    }
    let mut h = [0u64; 4];
    let r = launch(&req, LAUNCH_CONFINE | SPAWN_STDERR, &mut h);
    if r != 0 {
        debug(format!("survey {index} refused {r}").as_bytes());
        return;
    }
    close(h[1]);
    let mut text = [Vec::new(), Vec::new()];
    let mut open = [true; 2];
    let mut chunk = [0u8; CHUNK];
    while open[0] || open[1] {
        let hs: Vec<u64> = (0..2).filter(|&i| open[i]).map(|i| h[2 + i]).collect();
        let i = wait_any(&hs);
        if i < 0 {
            break;
        }
        let s = usize::from(hs[i as usize] != h[2]);
        let n = recv(h[2 + s], &mut chunk);
        if n < 0 {
            open[s] = false;
        } else {
            text[s].extend_from_slice(&chunk[..n as usize]);
        }
    }
    let status = wait(h[0]);
    for x in [h[0], h[2], h[3]] {
        close(x);
    }
    for (kind, t) in ["out", "err"].iter().zip(&text) {
        for l in t.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
            debug(&[format!("survey {index} {kind} ").as_bytes(), &l[..l.len().min(200)]].concat());
        }
    }
    debug(format!("survey {index} status {status}").as_bytes());
}

fn main() -> u32 {
    let a: Vec<_> = args().collect();
    let manifest = [&b"name=wasi\nabi=1\nversion=1\nsize="[..], a[0], b"\ncrc=", a[1], b"\nmemory=1024\n"].concat();
    if project_create(b"Pkg") != 0 || project_create(b"demo") != 0 ||
        !put(b"Pkg/App.TXT", &manifest) || app_install(b"Pkg", 1) != 0 PUTS {
        debug(b"survey setup failed");
        return 1;
    }
    debug(b"counts before");
    CALLS
    debug(b"counts after");
    0
}
"""


def boot(group):
    """Run one group's cases on a fresh installed disk; returns the serial log."""
    cases = CASES[group]
    out = OUT / group
    out.mkdir(exist_ok=True)
    puts = ''.join(f' ||\n        !put(b"demo/{n}", {json.dumps(t)}.as_bytes())' for n, t in FILES.items())
    for module in dict.fromkeys(m for m, *_ in cases):
        source = ad26.OUT / 'lua.wasm' if module == 'lua-adapted' else OUT / f'{module}.wasm'
        puts += f' ||\n        !put(b"demo/{module}.wasm", include_bytes!({json.dumps(source.as_posix())}))'
    calls = '\n    '.join(f'case({i}, &{json.dumps([module + ".wasm", *args])});'
                          for i, (module, args, _, _) in enumerate(cases))
    (OUT / 'sup.rs').write_text(SUP.replace('PUTS', puts).replace('CALLS', calls), newline='\n')
    term.IMAGES = [('Sup.ELF', str(OUT / 'sup.rs'))]
    term.build()
    term.IMAGES.append(('Wasi.ELF', None))
    image = term.image()
    shutil.copyfile(OUT / 'installed.img', Path(ROOT, DISK))
    args = (f'{BASE} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
            '-device nvme,serial=ad26s,drive=nv0')
    log = run_kernel.run(timeout=180, keys=None, ready=('modern', 1), image=image, boot_profile=b'modern',
                         qemu_args=args, build_env={'KERNEL_NVME': 'qemu'})
    (out / 'serial.log').write_text(log, newline='\n')
    return log


def judge(group, log):
    fails = []
    if 'panic' in log or 'fault 0x' in log or 'halted' in log.splitlines():
        fails.append('guest failure')
    before = term.counts(log, 'before')
    if None in before or before != term.counts(log, 'after'):
        fails.append('missing or unequal resource counts')
    for i, (module, args, status, text) in enumerate(CASES[group]):
        lines = [x.split(f'survey {i} ', 1)[1] for x in log.splitlines() if f': survey {i} ' in x]
        print(f'{group} {i}: wasi run {module}.wasm {" ".join(args)}')
        for line in lines:
            print('    ' + line)
        # Program output must match a whole line, so that 420 is not 42. Notes carry offsets and times.
        found = text in lines if text.startswith('out ') else any(text in x for x in lines)
        if f'status {status}' not in lines or not found:
            fails.append(f'case {i} {module}: expected status {status} and {text!r}')
    return fails


def test():
    head = b'\0asm\1\0\0\0'
    body = (b'\3' b'\3env\1f\0\0' b'\3env\1m\2\3\1\2' b'\1w\1g\3\x7f\0')
    assert imports(head + b'\1\1\0' + b'\2' + bytes([len(body)]) + body) == [
        ('env', 'f', 'func'), ('env', 'm', 'memory'), ('w', 'g', 'global')]
    assert imports(head) == []
    for bad in (b'MZ\0\0\1\0\0\0', b'\0asm\x0d\0\1\0'):
        try:
            imports(bad)
        except ValueError:
            continue
        raise AssertionError(bad)
    assert len(recorded()) == 27 and 'path_open' in recorded()
    print('ad26_survey: self-check ok')


def main():
    if '--test' in sys.argv:
        return test()
    OUT.mkdir(parents=True, exist_ok=True)
    if '--fetch' in sys.argv:
        return fetch()
    if '--build' in sys.argv:
        for name in SOURCES:
            verified(name)
        subprocess.run(['wsl', '-d', 'templeos-build', '--', 'bash', '../../tools/fixtures/ad26/survey.sh'],
                       cwd=OUT, check=True, timeout=600)
        return
    if '--imports' in sys.argv:
        return show_imports()
    compiler.OUT = term.OUT = str(OUT)
    compiler.build()
    ad7.OUT, ad7.DISK = str(OUT), 'target/ad26-survey/installed.img'
    ad7.install(BASE)
    fails = []
    for group in sys.argv[1:] or CASES:
        fails += [f'{group}: {x}' for x in judge(group, boot(group))]
    for fail in fails:
        print('FAIL', fail)
    print('ad26_survey:', 'FAIL' if fails else 'ok')
    return bool(fails)


if __name__ == '__main__':
    sys.exit(main())
