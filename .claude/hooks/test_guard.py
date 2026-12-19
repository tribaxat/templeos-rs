"""Run guard.py as Claude Code does and check exit codes and output: py -I .claude/hooks/test_guard.py"""
import ast
import json
from pathlib import Path
import re
import subprocess
import sys

GUARD = Path(__file__).with_name("guard.py")
# Fake credentials are built from parts so this file itself never matches the scan.
FAKE = {
    "Anthropic API key": "sk-" + "ant-" + "a1" * 15,
    "GitHub token": "gh" + "p_" + "B2" * 18,
    "OpenAI API key": "sk-" + "proj-" + "Q9" * 12,
    "AWS access key": "AK" + "IA" + "C3D4" * 4,
    "private key": "-----BEGIN " + "RSA PRIVATE" + " KEY-----",
}
PGP = "-----BEGIN " + "PGP PRIVATE" + " KEY BLOCK-----"


def run(mode, data):
    r = subprocess.run([sys.executable, "-I", str(GUARD), mode], input=json.dumps(data),
                       capture_output=True, text=True, timeout=30)
    return r.returncode, r.stdout


def tool(name, **args):
    return {"tool_name": name, "tool_input": args}


def check(failed, label, got, want):
    if got != want:
        failed.append(f"{label}: got {got!r}, want {want!r}")


def main():
    failed = []
    blocked = [
        tool("Read", file_path="C:/x/.env"),
        tool("Read", file_path="C:\\x\\.ENV.local"),
        tool("Grep", path=".", pattern="KEY", glob=".env*"),
        tool("Bash", command="cat .env"),
        tool("Edit", file_path="klib/src/hc.rs"),
        tool("Write", file_path="extracted/TempleOS/Kernel/KMain.HC"),
        tool("Bash", command="git push --force origin t3/x"),
        tool("Bash", command="git -C . push -f"),
        tool("Bash", command="git push origin main"),
        tool("PowerShell", command="git reset --hard HEAD~1"),
        tool("Bash", command="git commit --no-verify -m x"),
        tool("Bash", command="git clean -fdx"),
        tool("Bash", command="cat <<EOF > a.rs\nlet s = \"\\n\";\nEOF"),
        tool("Bash", command="py -c \"print('\\n')\""),
    ]
    allowed = [
        tool("Read", file_path="C:/x/.env.example"),
        tool("Read", file_path="kernel/src/env.rs"),
        tool("Bash", command="git push origin t3/x"),
        tool("Bash", command="git push --dry-run --force origin t3/x"),
        tool("Bash", command="git clean -n"),
        tool("Bash", command="git commit -m 'reset --hard notes'"),
        tool("Bash", command="cat <<EOF > a.txt\nplain\nEOF"),
        tool("Bash", command="grep -n 'a\\|b' file.rs"),
        tool("Edit", file_path="klib/src/lib.rs"),
    ]
    for data in blocked:
        check(failed, f"block {data['tool_input']}", run("bash", data)[0], 2)
    for data in allowed:
        check(failed, f"allow {data['tool_input']}", run("bash", data)[0], 0)

    for kind, value in FAKE.items():
        for response in ("prefix " + value + " suffix", {"stdout": value, "stderr": ""}):
            code, out = run("scan", {"tool_name": "Bash", "tool_response": response})
            check(failed, f"scan {kind} exit", code, 0)
            check(failed, f"scan {kind} named", kind in out, True)
            check(failed, f"scan {kind} not echoed", value in out, False)
    code, out = run("scan", {"tool_name": "Read", "tool_response": PGP})
    check(failed, "scan PGP", (code, "private key" in out), (0, True))
    https_server =(GUARD.parents[2] / "tools/scripts/https_server.py").read_text(encoding="utf-8")
    for label, response in (("empty", ""), ("label only", https_server), ("own source", GUARD.read_text(encoding="utf-8")),
                            ("short", "sk-" + "ant-x"), ("non-string", {"file": {"content": None}}),
                            ("fixture key", "sk-" + "fixture-ad14-0f3c9a27d1e84b56")):
        check(failed, f"scan quiet {label}", run("scan", {"tool_name": "Read", "tool_response": response}), (0, ""))
    code, out = run("scan", {"tool_name": "Read", "tool_response": "x" * (1 << 20) + FAKE["AWS access key"]})
    check(failed, "scan cap", (code, out), (0, ""))

    hooks = json.loads(GUARD.with_name("..").joinpath("settings.json").read_text(encoding="utf-8"))["hooks"]
    for event, mode, tools in (("PreToolUse", "bash", ("Bash", "PowerShell", "Read", "Grep", "Write", "Edit")),
                               ("PostToolUse", "scan", ("Bash", "PowerShell", "Read", "Grep", "WebFetch"))):
        wired = [e["matcher"] for e in hooks[event] for h in e["hooks"] if h["command"].endswith("guard.py " + mode)]
        for name in tools:
            check(failed, f"{event} wires {mode} for {name}", any(re.fullmatch(m, name) for m in wired), True)

    tree = ast.parse(GUARD.read_text(encoding="utf-8"))
    imports = {a.name.split(".")[0] for n in ast.walk(tree) if isinstance(n, ast.Import) for a in n.names}
    imports |= {n.module.split(".")[0] for n in ast.walk(tree) if isinstance(n, ast.ImportFrom) and n.module}
    check(failed, "standard library only", sorted(imports - set(sys.stdlib_module_names)), [])

    print("\n".join(failed) or "ok: guard.py")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
