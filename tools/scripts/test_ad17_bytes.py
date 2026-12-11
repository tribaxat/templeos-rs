"""AD17 offline evidence, step T9 of docs/Hard-Work-Decomposition.md, issue #326 (docs/AD17-SDK.md,
"Host and guest builds"): the same samples built in the guest and on the host by the SDK volume's own
rustc.wasm, wild.wasm and sysroot, compared byte for byte.

Usage: py -I tools/scripts/test_ad17_bytes.py [SDK image] [--reuse]

The SDK image defaults to target/sdk/sdk.img; without it, or without WSL's templeos-build and the
Wasmtime that T1's setup.sh installs in it, the test is "not run" (exit 2).
1. Guest: runs test_ad17_wasi.py, whose supervisor builds tools/fixtures/ad8/hello.rs and
   tools/apps/files.rs with the runtime directly (T6) and the project `app` with the `build` command
   (T7), and installs them as `hello`, `pwd` and `Fixed`. The images are read back from drive C,
   C:/Modern/Apps/<name>/App.ELF of target/ad17wasi/disk.img. --reuse skips the boot and reads the
   disk the last run left. The guest images embed their sources (include_bytes!) and the host builds
   read them from this checkout, so they match only when that run built this checkout: --reuse on
   a disk from older sources fails (it never passes falsely).
2. Host: extracts every file of the SDK image into target/ad17bytes/sdk, precompiles both modules
   with Wasmtime 50.0.2 in the WSL distribution templeos-build (T1's /work, docs/AD17-Route-Probe.md),
   and runs them with the guest's own arguments, read from the RUSTC and WILD constants of
   tools/fixtures/ad17/sup.rs and tools/apps/build.rs, the guest's argv[0], the same sources and
   every guest path mapped as the guest's runtime maps it (--map becomes --dir).
3. Compares each pair. Every differing range is printed with the ELF section that holds it; a range
   is accepted only with an entry of EXPLAINED, which says why it cannot change code.
Exit 0 when every pair is identical or fully explained, 1 otherwise.
Needs what test_ad17_wasi.py needs, and WSL's templeos-build with T1's Wasmtime (setup.sh).
"""
import codecs
import hashlib
import os
import re
import shutil
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import mksdk  # noqa: E402
import redsea_extract  # noqa: E402
import test_ad17_wasi as ad17w  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad17bytes')
WSL = ['wsl', '-d', 'templeos-build', '-u', 'root', '--']
WASMTIME = '/work/wasmtime-v50.0.2-x86_64-linux/wasmtime'
SUP = os.path.join(ROOT, 'tools', 'fixtures', 'ad17', 'sup.rs')
BUILD = os.path.join(ROOT, 'tools', 'apps', 'build.rs')
# sup.rs's SOURCES: what the project `ws` holds when it builds hello.rs and files.rs.
WS = ['tools/fixtures/ad8/hello.rs', 'tools/apps/files.rs', 'klib/src/shell/mod.rs', 'klib/src/shell/expand.rs']
# (installed name, file of the RUSTC and WILD constants, guest maps {guest dir: host dir name}, the
# SDK's guest dir, the crate root, the linker's output), as sup.rs's build() and build.rs launch them.
SAMPLES = [
    ('hello', SUP, {'/src/tools/fixtures/ad8': 'ws'}, '/src/tools/sdk',
     '/src/tools/fixtures/ad8/hello.rs', '/src/tools/fixtures/ad8/App.ELF'),
    ('pwd', SUP, {'/src/tools/apps': 'ws', '/src/klib/src/shell': 'ws'}, '/src/tools/sdk',
     '/src/tools/apps/files.rs', '/src/tools/apps/App.ELF'),
    ('Fixed', BUILD, {'/app': 'app'}, '/sdk', '/app/main.rs', '/app/Link.TMP'),
]
# (sample, section) -> why a difference there cannot change code. Empty: every pair is identical.
EXPLAINED = {}


def wsl_path(p):
    p = os.path.abspath(p)
    return f'/mnt/{p[0].lower()}{p[2:]}'.replace(os.sep, '/')


def rust_str(path, name):
    """The value of `const <name>: &str` (or `&[u8]`) in a Rust file, escapes and continuations decoded."""
    text = open(path, encoding='utf-8').read()
    m = re.search(rf'const {name}: &(?:str|\[u8\]) = b?"((?:[^"\\]|\\.)*)";', text, re.S)
    if not m:
        raise SystemExit(f'no const {name} in {path}')
    return codecs.escape_decode(re.sub(r'\\\n\s*', '', m.group(1)).encode())[0]


def extract_sdk(img, out):
    """Every file of the SDK volume into `out`, checked against its manifest."""
    if not mksdk.check(img, os.path.join(ROOT, 'tools', 'sdk', 'Manifest.TXT')):
        raise SystemExit(f'{img}: not the pinned SDK of tools/sdk/Manifest.TXT')
    shutil.rmtree(out, ignore_errors=True)
    with open(img, 'rb') as f:
        for path, (clus, size) in mksdk.read_volume(f).items():
            os.makedirs(os.path.join(out, os.path.dirname(path)), exist_ok=True)
            f.seek(max(clus, 0) * mksdk.BLK)   # an empty file has clus -1
            with open(os.path.join(out, path), 'wb') as o:
                o.write(f.read(size))


def wasm(*args):
    subprocess.run(WSL + [WASMTIME, *args], check=True)


def host_builds(sdk_img):
    """{name: image bytes}, built under Wasmtime with the guest's arguments and paths."""
    sdk = os.path.join(OUT, 'sdk')
    extract_sdk(sdk_img, sdk)
    for m in ('rustc', 'wild'):
        wasm('compile', wsl_path(os.path.join(sdk, m + '.wasm')), '-o', wsl_path(os.path.join(OUT, m + '.cwasm')))
    projects = {'ws': {os.path.basename(s): open(os.path.join(ROOT, s), 'rb').read() for s in WS},
                'app': {'main.rs': rust_str(SUP, 'GOOD'),
                        'tos.rs': open(os.path.join(ROOT, 'tools', 'sdk', 'tos.rs'), 'rb').read()}}
    images = {}
    for name, consts, maps, sdk_dir, src, out in SAMPLES:
        # One tree preopened as /, as the guest's runtime does: a source's `#[path = "../.."]` climbs
        # from one map into another, which Wasmtime refuses across separate preopens.
        tree = os.path.join(OUT, 'host', name)
        shutil.rmtree(tree, ignore_errors=True)
        os.makedirs(os.path.join(tree, 'tmp'))
        for g, p in maps.items():
            os.makedirs(tree + g)
            for f, data in projects[p].items():
                with open(os.path.join(tree + g, f), 'wb') as o:
                    o.write(data)
        shutil.copytree(sdk, tree + sdk_dir, copy_function=os.link)
        rustc = rust_str(consts, 'RUSTC').decode().split()
        wild = rust_str(consts, 'WILD').decode().split()
        assert rustc[0] == sdk_dir + '/rustc.wasm' and wild[:2] == ['--then', sdk_dir + '/wild.wasm'], (rustc, wild)
        for m, args in (('rustc', rustc[1:] + [src]), ('wild', wild[2:] + [out])):
            # The guest's runtime gives each module its file name without .wasm as argv[0].
            wasm('run', '--allow-precompiled', '-W', 'unknown-imports-trap=y', '--argv0', m,
                 '--dir', wsl_path(tree) + '::/', wsl_path(os.path.join(OUT, m + '.cwasm')), *args)
        images[name] = open(tree + out, 'rb').read()
    return images


def guest_images(disk):
    """{name: bytes} of every sample installed on drive C, the data partition of the AD19 layout."""
    files = os.path.join(OUT, 'guest')
    shutil.rmtree(files, ignore_errors=True)
    with open(disk, 'rb') as f:
        ds = check_install.parts_ok(f, os.path.getsize(disk) // check_install.BLK)[4][1]
        f.seek(ds * check_install.BLK)
        root, = struct.unpack_from('<q', f.read(check_install.BLK), 24)
        f.seek(root * check_install.BLK)
        size, = struct.unpack_from('<q', f.read(64), 48)
        redsea_extract.walk(f, root, size, files, {'files': 0, 'bytes': 0, 'failed': []})
    return {s[0]: open(os.path.join(files, 'Modern', 'Apps', s[0], 'App.ELF'), 'rb').read() for s in SAMPLES}


def sections(elf):
    """[(name, file offset, size)] of an ELF64 image's sections with file contents."""
    shoff, = struct.unpack_from('<Q', elf, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from('<HHH', elf, 0x3A)
    hdrs = [struct.unpack_from('<IIQQQQ', elf, shoff + i * shentsize) for i in range(shnum)]
    strtab = hdrs[shstrndx][4]
    name = lambda o: elf[strtab + o:elf.index(b'\0', strtab + o)].decode()   # noqa: E731
    return [(name(h[0]), h[4], h[5]) for h in hdrs if h[1] != 8 and h[5]]   # 8: SHT_NOBITS


def ranges(a, b):
    """Differing byte ranges [start, end) of two images, over the longer one."""
    out, start = [], None
    for i in range(max(len(a), len(b))):
        same = i < len(a) and i < len(b) and a[i] == b[i]
        if not same and start is None:
            start = i
        elif same and start is not None:
            out.append((start, i))
            start = None
    if start is not None:
        out.append((start, max(len(a), len(b))))
    return out


def compare(name, guest, host):
    """Failures of one pair; prints its verdict and every differing range."""
    print(f'{name}: guest {len(guest)} bytes sha256 {hashlib.sha256(guest).hexdigest()}')
    print(f'{name}: host  {len(host)} bytes sha256 {hashlib.sha256(host).hexdigest()}')
    if guest == host:
        print(f'{name}: identical')
        return []
    fails = []
    secs = sections(guest)
    for s, e in ranges(guest, host):
        where = next((n for n, o, z in secs if o <= s < o + z), 'headers' if s < 0x40 else 'between sections')
        why = EXPLAINED.get((name, where))
        print(f'{name}: differ 0x{s:x}..0x{e:x} ({e - s} bytes) in {where}: {why or "UNEXPLAINED"}')
        if not why:
            fails.append(f'{name}: 0x{s:x}..0x{e:x} in {where} is not explained')
    return fails


def main():
    args = [a for a in sys.argv[1:] if a != '--reuse']
    sdk = args[0] if args else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        print(f'not run: no SDK image {sdk} (docs/AD17-SDK.md, "Commands")')
        return 2
    if subprocess.run(WSL + ['test', '-x', WASMTIME], capture_output=True).returncode:
        print(f'not run: no {WASMTIME} in the WSL distribution templeos-build (tools/prototypes/ad17/setup.sh)')
        return 2
    sdk = os.path.join(ROOT, sdk)
    if '--reuse' not in sys.argv:
        sys.argv = [sys.argv[0], sdk]
        r = ad17w.main()
        if r:
            print('test_ad17_bytes: the guest builds failed (test_ad17_wasi.py)' if r == 1 else 'not run')
            return r
    os.makedirs(OUT, exist_ok=True)
    guest = guest_images(os.path.join(ROOT, ad17w.DISK))
    host = host_builds(sdk)
    fails = [f for s in SAMPLES for f in compare(s[0], guest[s[0]], host[s[0]])]
    for f in fails:
        print('FAIL', f)
    print('test_ad17_bytes:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
