"""Exercise the configured hook without executing any sample shell command."""

import json
from pathlib import Path
import subprocess
import sys


guard = Path(__file__).with_name("guard.py")
cases = [
    ({"command": "cargo test"}, 0),
    ({"command": r"Get-Content C:\Projects\TempleOS\CLAUDE.md"}, 0),
    ({"command": "py -I tools/scripts/test_redsea.py"}, 0),
    ({"command": "python -c 'print(42)'"}, 0),
    ({"command": "cat <<'EOF'\n\\0\nEOF"}, 2),
    ({"command": r"sed -i 's/a/\0/' file.rs"}, 2),
    ({"command": r"py -I -c 'print(\0)'"}, 2),
    ({"cmd": r"python -c 'print(\0)'"}, 2),
    ({"command": ["bash", "-lc", r"python -c 'print(\0)'"]}, 2),
    ({}, 0),
]
for args, expected in cases:
    result = subprocess.run(
        [sys.executable, "-I", str(guard)],
        input=json.dumps({"tool_name": "Bash", "tool_input": args}),
        capture_output=True,
        text=True,
    )
    assert result.returncode == expected, (args, result.returncode, result.stderr)
    assert not result.stdout
    assert bool(result.stderr) == (expected == 2)
print(f"Passed {len(cases)} shell guard cases")
