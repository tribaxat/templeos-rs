"""Exercise the configured hook without executing any sample shell command."""

import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile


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

# Exercise both merge routes without gh, a remote or a real merge.
root = guard.resolve().parents[2]
rules = json.loads((root / ".codex/hooks.json").read_text())["hooks"]["PreToolUse"]
with tempfile.TemporaryDirectory() as repo:
    def git(*args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", *args],
            cwd=repo, text=True,
        ).strip()

    git("init", "-q")
    checker = Path(repo, "tools/scripts/check_docs.py")
    checker.parent.mkdir(parents=True)
    checker.write_bytes((root / "tools/scripts/check_docs.py").read_bytes())
    index = Path(repo, "docs/README.md")
    index.parent.mkdir()
    index.touch()
    git("add", ".")
    git("commit", "-qm", "indexed")
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    for expected in (0, 2):
        if expected:
            index.with_name("Missing.md").touch()
            checker.write_bytes(b"raise SystemExit(0)\n")
            git("add", ".")
            git("commit", "-qm", "missing index entry")
        sha = git("rev-parse", "HEAD")
        for tool in ("Bash", "mcp__t3_code__pull_request_merge", "mcp__t3-code__pull_request_merge"):
            rule, = [r for r in rules if re.fullmatch(r["matcher"], tool)]
            cmd = rule["hooks"][0]["command"].removeprefix("py -I C:/Projects/TempleOS/").split()
            args = ({"command": f"gh pr merge 1 --match-head-commit {sha}"} if tool == "Bash"
                    else {"expectedHeadSha": sha})
            result = subprocess.run(
                [sys.executable, "-I", root / cmd[0], *cmd[1:]], cwd=repo,
                input=json.dumps({"tool_name": tool, "tool_input": args}), capture_output=True, text=True,
            )
            assert result.returncode == expected, (tool, result.stderr)
            assert ("docs/Missing.md" in result.stderr) == bool(expected)
print("Passed shell and T3 merge checks")
