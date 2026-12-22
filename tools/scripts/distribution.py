"""Build a RedSea system image or export a standalone guest development kit."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import guest_sdk
import mkimage
import notices
import xfile

# Source name -> installed commands. Each alias gets its own AD18 manifest.
MINIMAL = {'shell': 'shell', 'term': 'Term'}
DESKTOP = {**MINIMAL, 'edit': 'Edit', 'files': 'pwd ls cp mkdir', 'text': 'cat grep',
           'logview': 'Logs', 'settings': 'Settings', 'tasks': 'Tasks', 'file_manager': 'Files'}
# The developer profile fills all 17 launcher rows. Tasks uses only its shortcut.
OPTIONAL = {'files': 'find mv rm', 'text': 'head tail wc sort uniq diff'}
DEVELOPER = {**DESKTOP, 'build': 'build', 'wasi': 'wasi', 'agent': 'Agent',
             'agentpanel': 'AgentPanel', 'rbuild': 'RBuild'}
PROFILES = {'minimal': MINIMAL, 'desktop': DESKTOP, 'developer': DEVELOPER}
MODULES = ('agent app display edit elf font gpt look model pkg prefs procs rbuild shell/mod shell/expand '
           'shell_session sys syslog term text ui').split()
# The shared modules that live in the desktop crate (D36); the others are klib's.
DESKTOP_MODULES = {'display', 'edit', 'look', 'shell_session', 'term', 'ui'}


def export(kit, apps):
    """Stage only the SDK surface and selected clients. Never ship kernel or klib archives."""
    for folder in ('sdk/shared/shell', 'lib', 'apps'):
        (kit / folder).mkdir(parents=True)
    shutil.copyfile(HERE / 'guest_sdk.py', kit / 'build.py')
    shutil.copyfile(HERE / 'xfile.py', kit / 'xfile.py')
    (kit / 'README.txt').write_text(guest_sdk.__doc__, encoding='utf-8', newline='\n')
    shutil.copyfile(ROOT / 'tools/sdk/tos.rs', kit / 'sdk/tos.rs')
    for name in ('Hello.rs', 'SDK.TXT', 'Calls.TXT'):
        shutil.copyfile(ROOT / 'tools/sdk/doc' / name, kit / 'sdk' / name)
    shutil.copyfile(notices.FILE, kit / notices.FILE.name)
    (kit / 'fonts').mkdir()
    for name in ('Sans.TTF', 'Mono.TTF', 'LICENSE-DejaVu.txt'):
        shutil.copyfile(ROOT / 'tools/fonts' / name, kit / 'fonts' / name)
    for module in MODULES:
        crate = 'desktop' if module in DESKTOP_MODULES else 'klib'
        shutil.copyfile(ROOT / f'{crate}/src/{module}.rs', kit / f'sdk/shared/{module}.rs')
    sources = [*apps, 'session', 'session_requests']
    if 'agent' in apps:
        (kit / 'apps/chatgpt').mkdir()
        sources.extend('chatgpt/' + name for name in ('mod', 'oauth', 'wire', 'account', 'response', 'panel'))
    if 'build' in apps:
        sources.append('relay')
    for app in sources:
        source = (ROOT / f'tools/apps/{app}.rs').read_text(encoding='utf-8')
        for crate in ('klib', 'desktop'):
            source = source.replace(f'#[path = "../../{crate}/src/', '#[path = "../sdk/shared/')
        (kit / f'apps/{app}.rs').write_text(source, encoding='utf-8', newline='\n')

    crates = ['klib', 'desktop']   # desktop brings fontdue and tiny-skia (D18)
    if 'agent' in apps:
        crates += ['tls', 'wasirt']
    cmd = ['cargo', 'build', '--locked', '--release', '--target', guest_sdk.TARGET,
           '--message-format=json', *[arg for c in crates for arg in ('-p', c)]]
    env = dict(os.environ, CARGO_PROFILE_RELEASE_OPT_LEVEL='z')
    env.setdefault('CARGO_TARGET_DIR', str(ROOT / 'target/dist-cargo'))
    output = subprocess.check_output(cmd, text=True, cwd=ROOT, env=env)
    extern = {}
    for msg in map(json.loads, output.splitlines()):
        if msg['reason'] != 'compiler-artifact':
            continue
        name = msg['target']['name']
        for file in map(Path, msg['filenames']):
            if name in ('klib', 'desktop') or file.suffix not in ('.rlib', '.dll', '.so', '.dylib'):
                continue
            shutil.copyfile(file, kit / 'lib' / file.name)
            if name in ('tiny_skia', 'fontdue', 'tls', 'wasirt'):
                extern[name] = file.name
    config = {'abi': 1, 'rustc': subprocess.check_output(['rustc', '-vV'], text=True), 'extern': extern}
    (kit / 'sdk.json').write_text(json.dumps(config, indent=2), encoding='utf-8')


def overlay(kit, apps, dest, *, live=False, look=False):
    """`look` builds the live supervisor without its Install application."""
    over = dest / 'overlay'
    (over / 'Modern').mkdir(parents=True)
    packages = dest / 'packages'
    packages.mkdir()
    entries = []
    live_entries = []
    for source, names in apps.items():
        elf = dest / (source + '.ELF')
        cfg = {'agent': 'session_agent', 'agentpanel': 'session_panel'}.get(source)
        guest_sdk.build(kit, kit / f'apps/{source}.rs', elf, cfg=cfg)
        if source in ('agent', 'agentpanel', 'wasi', 'build', 'settings'):
            shutil.copyfile(elf, over / 'Modern' / (names + '.ELF'))
        image = elf.read_bytes()
        bundled = names.split()
        for name in bundled + OPTIONAL.get(source, '').split():
            path = packages / (name + '.XFILE')
            endings = ('rs', 'txt', 'md') if name == 'Edit' else ()
            icon = None
            if name in ('Edit', 'Files', 'Term', 'AgentPanel'):
                icon = (ROOT / 'desktop/src/win' / f'{name}.raw').read_bytes()
            # The kernel provisions the runtime at the same version (app_install); 1 ran no packages.
            version, memory = (2, 1024) if name == 'wasi' else (1, 16)
            path.write_bytes(xfile.binary(name, version, image, memory, opens=endings, icon=icon))
            if name in bundled:
                entries.append(f'(b"{name}", include_bytes!("{path.name}"))')
                if source in DESKTOP:
                    live_entries.append(entries[-1])
    table = packages / 'packages.rs'
    table.write_text('&[\n' + ',\n'.join(entries) + '\n]', encoding='ascii', newline='\n')
    guest_sdk.build(kit, kit / 'apps/session.rs', over / 'Modern/Session.ELF', packages=table,
                    cfg='session_product' if 'agentpanel' in apps else 'session_live' if look or 'install' in apps else None)
    if live:
        # The installed supervisor and its sidecars must never register Install.
        elf = dest / 'install.ELF'
        guest_sdk.build(kit, kit / 'apps/install.rs', elf)
        (dest / 'Install.XFILE').write_bytes(xfile.binary('Install', 1, elf.read_bytes(), 16))
        live_entries.append('(b"Install", include_bytes!("../Install.XFILE"))')
        table = packages / 'live.rs'
        table.write_text('&[\n' + ',\n'.join(live_entries) + '\n]', encoding='ascii', newline='\n')
        guest_sdk.build(kit, kit / 'apps/session.rs', over / 'Modern/Live.ELF', packages=table, cfg='session_live')
    return over


def produce(profile, dest, tree=None):
    if profile == 'sdk':
        export(dest, DEVELOPER)
        return
    apps = PROFILES[profile]
    with tempfile.TemporaryDirectory() as tmp:
        kit = Path(tmp)
        export(kit, dict(apps, install='Install'))
        over = overlay(kit, apps, dest, live=True)
    # The licences ask for their notices with every copy: inside the image, and beside it for the loose packages.
    shutil.copyfile(notices.FILE, over / 'Licenses.TXT')
    shutil.copyfile(notices.FILE, dest / notices.FILE.name)
    image = mkimage.build_image([str(ROOT / 'patches'), str(over)])
    (dest / 'TempleOS.IMG').write_bytes(image)
    print(f'{profile}: {len(image)} bytes')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('profile', choices=[*PROFILES, 'sdk'])
    parser.add_argument('output', help='new directory name under target/distributions')
    parser.add_argument('--boot', action='store_true', help='also build AD27 QEMU boot and install media')
    args = parser.parse_args()
    if args.boot and args.profile == 'sdk':
        parser.error('choose an OS image for --boot')
    if (not xfile.name_ok(args.output) or args.output.endswith('.')
            or (hasattr(os.path, 'isreserved') and os.path.isreserved(args.output))):
        parser.error('use a single short directory name')
    notices.check()
    root = ROOT / 'target/distributions'
    if root.resolve() != root:
        parser.error('refused redirected output directory')
    root.mkdir(parents=True, exist_ok=True)
    dest = root / args.output
    if dest.exists():
        parser.error(f'{dest} exists, choose a fresh name')
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        stage = Path(tmp) / 'out'
        stage.mkdir()
        os.environ.setdefault('SOURCE_DATE_EPOCH', '1767225600')
        produce(args.profile, stage)
        if args.boot:
            import mkrelease
            mkrelease.build(bundle=stage)
        stage.rename(dest)
    print(dest)


if __name__ == '__main__':
    main()
