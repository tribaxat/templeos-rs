"""Configure the existing Windows Rust toolchain for Codex.

Run: py -I .codex/setup_local.py
This does not install software or change permissions.
"""

import json
import os
from pathlib import Path
import tomllib


root = Path(__file__).resolve().parent
config = root / "config.toml"
if not config.exists():
    # Use persistent Windows PATH entries rather than T3's temporary process PATH.
    import winreg

    entries = [str(Path.home() / ".cargo/bin")]
    for hive, key in [
        (winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        (winreg.HKEY_CURRENT_USER, "Environment"),
    ]:
        with winreg.OpenKey(hive, key) as handle:
            entries.extend(os.path.expandvars(winreg.QueryValueEx(handle, "Path")[0]).split(";"))
    path = ";".join(dict.fromkeys(entry for entry in entries if entry))
    text = (
        "# Local Windows tool paths. Regenerate after persistent PATH changes.\n"
        "[features]\nhooks = true\n\n"
        "[shell_environment_policy.set]\nPATH = " + json.dumps(path) + "\n"
    )
    tomllib.loads(text)
    config.write_text(text, encoding="utf-8", newline="\n")

settings = tomllib.loads(config.read_text(encoding="utf-8"))
assert settings["features"]["hooks"]
assert (Path.home() / ".cargo/bin/cargo.exe").is_file()
print("Project config valid; Rust toolchain present")
