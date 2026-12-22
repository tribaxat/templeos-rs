"""Exercise the configured hook without executing any sample shell command."""

import json
from pathlib import Path
import shlex
import shutil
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
    ({"command": "git -C . push --force origin topic"}, 2),
    ({"command": "git push origin HEAD:main"}, 2),
    ({"command": "git clean -fd"}, 2),
    ({"command": "git clean -nfd"}, 0),
    ({"command": "git clean --dry-run -df"}, 0),
    ({"command": "git clean -fd -- -n"}, 2),
    ({"command": "git push --dry-run origin HEAD:main"}, 0),
    ({"command": "git push --dry-run origin HEAD:main && git reset --hard"}, 2),
    ({"command": "git reset --hard"}, 2),
    ({"command": "git push origin topic"}, 0),
    ({"command": "Get-Content .ENV.local"}, 2),
    ({"command": "cat .env.example"}, 0),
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
    for folder in (".codex/hooks", ".claude/hooks", ".githooks"):
        shutil.copytree(root / folder, Path(repo, folder))
    checker = Path(repo, "tools/scripts/check_docs.py")
    checker.parent.mkdir(parents=True)
    checker.write_bytes((root / "tools/scripts/check_docs.py").read_bytes())
    index = Path(repo, "docs/README.md")
    index.parent.mkdir()
    index.touch()
    for config in (".claude/settings.json", ".codex/hooks.json"):
        policy = json.loads((root / config).read_text())["hooks"]["PreToolUse"]
        samples = [("PowerShell", {"command": "git clean -fd"}, 2), ("Bash", {"command": "git status"}, 0)]
        if config.startswith(".claude"):
            samples.extend([("Read", {"file_path": ".ENV"}, 2), ("Edit", {"file_path": "klib/src/hc.rs"}, 2),
                            ("Write", {"file_path": "src/file.rs"}, 0)])
        for tool, payload, status in samples:
            route, = [r for r in policy if re.fullmatch(r["matcher"], tool)]
            command = shlex.split(route["hooks"][0]["command"])
            result = subprocess.run([sys.executable, *command[1:]], cwd=index.parent,
                                    input=json.dumps({"tool_name": tool, "tool_input": payload}),
                                    capture_output=True, text=True)
            assert result.returncode == status, (tool, result.stderr)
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
            cmd = shlex.split(rule["hooks"][0]["command"])
            args = ({"command": f"gh pr merge 1 --match-head-commit {sha}"} if tool == "Bash"
                    else {"expectedHeadSha": sha})
            result = subprocess.run(
                [sys.executable, *cmd[1:]], cwd=repo,
                input=json.dumps({"tool_name": tool, "tool_input": args}), capture_output=True, text=True,
            )
            assert result.returncode == expected, (tool, result.stderr)
            assert ("docs/Missing.md" in result.stderr) == bool(expected)
    for name, status in ((".env.example", 0), (".ENV.local", 1), ("TempleOS_v5-03.ISO", 1)):
        sample = Path(repo, name)
        sample.touch()
        git("add", "-f", name)
        sample.unlink()  # Staged state must win over a clean-looking working tree.
        result = subprocess.run([sys.executable, "-I", ".githooks/staged.py"], cwd=repo, capture_output=True)
        assert result.returncode == status, (name, result.stderr)
        git("restore", "--staged", name)
    # A credential on an added line is refused by kind and path, never by value. The fake is built at run time.
    fake = "AK" + "IA" + "C3D4" * 4
    sample = Path(repo, "docs/a key.txt")
    for text, status in (("plain\n", 0), (f"++ {fake}\n", 1), ("plain\n", 0)):
        sample.write_text(text, newline="\n")
        git("add", "-f", ".")
        result = subprocess.run([sys.executable, "-I", ".githooks/staged.py"], cwd=repo, capture_output=True, text=True)
        assert result.returncode == status, (text, result.stderr)
        assert ("docs/a key.txt: AWS access key" in result.stderr) == bool(status), result.stderr
        assert fake not in result.stdout + result.stderr
    # Removing a credential must stay possible.
    sample.write_text(f"{fake}\n", newline="\n")
    git("add", "-f", ".")
    git("commit", "-qm", "synthetic credential")
    sample.write_text("plain\n", newline="\n")
    git("add", "-f", ".")
    result = subprocess.run([sys.executable, "-I", ".githooks/staged.py"], cwd=repo, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    # Without a usable guard the check says so and the commit goes on.
    Path(repo, ".claude/hooks/guard.py").write_text("raise ValueError\n")
    result = subprocess.run([sys.executable, "-I", ".githooks/staged.py"], cwd=repo, capture_output=True, text=True)
    assert result.returncode == 0 and "not checked for credentials" in result.stderr, result.stderr
print("Passed configured hooks, staged checks and T3 merge checks")
