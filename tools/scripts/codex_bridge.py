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
VERSION = '0.177.3'
PORT = 47822
DEFAULT = Path(wire.DEFAULT_DIR).with_name('codex-bridge')
# A model's catalog tool_mode takes precedence over features.code_mode=false.
# Use a single static catalog without native, code-mode or experimental tools.
CATALOG = dict(models=[dict(
    slug=MODEL, display_name=MODEL, default_reasoning_level=EFFORT,
    supported_reasoning_levels=[dict(effort=EFFORT, description='Medium')],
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
            or json.loads(catalog.read_bytes()) != CATALOG):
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
    return args, env
