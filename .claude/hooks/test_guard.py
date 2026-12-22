"""Run guard.py as Claude Code does and check exit codes and output: py -I .claude/hooks/test_guard.py"""
import ast
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile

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
        # Shell writes to protected paths, and paths that need normalising.
        tool("Write", file_path="./klib/src/../src/hc.rs"),
        tool("Edit", file_path="C:\\Projects\\TempleOS\\tools\\ree\\src\\lib.rs"),
        tool("NotebookEdit", notebook_path="extracted/TempleOS/a.ipynb"),
        tool("Bash", command="echo x > klib/src/hc.rs"),
        tool("Bash", command="hcbindgen 2>/dev/null >>./kernel/src/exports.rs"),
        tool("Bash", command="cargo run | tee kernel/src/exports.rs"),
        tool("Bash", command="cp a.rs klib/src/hc.rs 2>/dev/null"),
        tool("Bash", command="cp -t extracted/TempleOS/Kernel a.HC"),
        tool("Bash", command="mv TempleOS_v5-03.ISO x"),
        tool("Bash", command="cd /c/x && rm -rf extracted/TempleOS"),
        tool("Bash", command="rm -rf \"extracted\""),
        tool("Bash", command="rm extracted/TempleOS/Kernel/KMain.HC"),
        tool("Bash", command="cp a.HC extracted/TempleOS"),
        tool("PowerShell", command="New-Item -ItemType File -Force klib/src/hc.rs"),
        tool("Bash", command="sed -i s/a/b/ klib/src/hc.rs"),
        tool("Bash", command="bash -c 'rm -rf tools/ree'"),
        tool("PowerShell", command="Set-Content klib\\src\\hc.rs 'x'"),
        tool("PowerShell", command="$x | Out-File -FilePath extracted\\TempleOS\\a.HC"),
        tool("PowerShell", command="if ($y) { Remove-Item -Recurse -Force extracted/TempleOS }"),
        tool("PowerShell", command="Copy-Item -Destination klib/src/hc.rs -Path a.rs"),
        # Physical disks.
        tool("Bash", command="dd if=x.img of=/dev/sda bs=1M"),
        tool("Bash", command="sudo dd if=x.img of=//./PhysicalDrive1"),
        tool("Bash", command="cat x.img > /dev/nvme0n1"),
        tool("Bash", command="qemu-system-x86_64 -drive file=//./PhysicalDrive1,format=raw"),
        tool("PowerShell", command="Set-Content \\\\.\\PhysicalDrive1 $bytes"),
        tool("PowerShell", command="Get-Disk 1 | Clear-Disk -RemoveData"),
        tool("PowerShell", command="diskpart /s a.txt"),
        tool("PowerShell", command="mountvol S: /S"),
        tool("PowerShell", command="Format-Volume -DriveLetter E"),
        tool("PowerShell", command="format E: /q"),
        # Git options before the verb, wrappers and working tree discards.
        tool("Bash", command="git --no-pager push -f"),
        tool("Bash", command="git --git-dir .git push -f"),
        tool("Bash", command="env X=1 git push -f"),
        tool("Bash", command="sh -c 'git push -f'"),
        tool("Bash", command="echo \"$(git push -f)\""),
        tool("Bash", command="git checkout -- ."),
        tool("Bash", command="git checkout HEAD ."),
        tool("PowerShell", command="git restore ."),
        # Private files stay blocked beside the text that may name them.
        tool("Bash", command="ls .env"),
        tool("Bash", command="grep -rn KEY .env"),
        tool("Bash", command="grep -m 1 KEY .env"),
        tool("Bash", command="grep -e KEY .env"),
        tool("Bash", command="rg -g .env KEY ."),
        tool("Bash", command="git commit -m x && cat .env"),
        tool("Bash", command="git commit -m \"$(cat .env)\""),
        tool("Bash", command="wc -l < .env"),
        tool("Bash", command="py -c \"print(open('.env').read())\""),
        tool("Bash", command="py - <<'EOF'\nprint(open('.env').read())\nEOF"),
        tool("Bash", command="bash <<'EOF'\nrm -rf extracted/TempleOS\nEOF"),
        tool("PowerShell", command="Select-String -Pattern KEY -Path .env"),
        # A shell fed by a heredoc, nested substitutions and commands over several lines.
        tool("Bash", command="cat <<'EOF' | bash\ngit reset --hard\nEOF"),
        tool("Bash", command="cat <<'EOF' | sh -s\ncat .env\nEOF"),
        tool("Bash", command="echo \"$(git reset --hard $(pwd))\""),
        tool("Bash", command="git push \\\n  --force origin t3/x"),
        tool("PowerShell", command="git reset `\n  --hard"),
        tool("Bash", command="git restore -s HEAD ."),
        tool("Bash", command="git restore --staged --worktree ."),
        tool("Bash", command="git commit -n -m x"),
        tool("Bash", command="rm -rf extracted/*"),
        tool("Bash", command="rm extracted/TempleOS/*"),
        tool("PowerShell", command="Remove-Item -Recurse -Force C:\\w\\extracted"),
        tool("Bash", command="cp extracted/TempleOS/a.HC klib/src/hc.rs"),
        tool("Bash", command="cp -r extracted/TempleOS klib/src/hc.rs"),
        # The backslash rule still sees the text it protects.
        tool("Bash", command="py -c \"print(1) \\\n + 2\""),
        tool("Bash", command="ls && py -I -c \"import re; print(re.sub('a', '\\\\', 'b'))\""),
        tool("Bash", command="cat <<EOF > a.rs\nlet s = \"\\n\";"),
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
        # Reading protected paths, and copying out of them, stays possible.
        tool("Read", file_path="extracted/TempleOS/Kernel/KMain.HC"),
        tool("Bash", command="cat klib/src/hc.rs | head"),
        tool("Bash", command="grep -n '> klib/src/hc.rs' docs/Layout.md"),
        tool("Bash", command="cp -r extracted/TempleOS /tmp/copy"),
        tool("PowerShell", command="Copy-Item extracted/TempleOS C:/tmp/copy -Recurse"),
        tool("Bash", command="sh tools/scripts/gen.sh"),
        tool("Bash", command="git add klib/src/hc.rs kernel/src/exports.rs"),
        tool("Bash", command="ls extracted/TempleOS 2>/dev/null > list.txt"),
        tool("PowerShell", command="Set-Content docs/x.md -Value 'klib/src/hc.rs'"),
        tool("PowerShell", command="cmd /c rmdir C:/wt/extracted"),
        tool("Bash", command="rm -rf target/lane/extracted-old"),
        # A fresh worktree links or copies the original tree, and drops the link later.
        tool("PowerShell", command="New-Item -ItemType Junction -Path extracted -Target C:\\x\\extracted | Out-Null"),
        tool("PowerShell", command="New-Item -ItemType Directory -Force extracted"),
        tool("Bash", command="mkdir -p wt/extracted && cp -r /c/x/extracted/TempleOS wt/extracted/"),
        tool("PowerShell", command="Remove-Item extracted -ErrorAction SilentlyContinue"),
        tool("PowerShell", command="New-Item -ItemType HardLink -Path TempleOS_v5-03.ISO -Target C:/x/TempleOS_v5-03.ISO"),
        tool("Bash", command="rm -f vm extracted 2>/dev/null"),
        tool("PowerShell", command="Remove-Item -Force C:\\w\\extracted"),
        tool("Bash", command="cp -a extracted/. ../w/extracted/"),
        tool("PowerShell", command="Copy-Item extracted\\TempleOS\\* C:\\w\\extracted\\TempleOS"),
        tool("Bash", command="git restore -S ."),
        tool("Bash", command="git add a.rs \\\n  b.rs && git commit -m 'fix -n handling'"),
        tool("Bash", command="cat <<'EOF' | grep x\nnever git reset --hard\nEOF"),
        # Image files and disk listings are no physical disk.
        tool("Bash", command="dd if=/dev/zero of=disk.img bs=1M count=8"),
        tool("Bash", command="qemu-system-x86_64 -drive file=out/disk.img,format=raw"),
        tool("PowerShell", command="Get-Disk; Get-Volume"),
        tool("Bash", command="cargo fmt --all && git log --format=%h"),
        # Recoverable Git operations the cleanup and rebase procedures need.
        tool("Bash", command="git push --force-with-lease origin t3/x"),
        tool("Bash", command="git branch -D t3/x && git worktree remove --force ../wt"),
        tool("Bash", command="git restore --staged ."),
        tool("Bash", command="git checkout -b t3/x"),
        tool("Bash", command="git checkout -- docs/a.md"),
        # Text that only mentions a private file or a forbidden command.
        tool("Bash", command="git commit -m \"note about .env handling\" -- docs/a.md"),
        tool("Bash", command="git commit --message='keep .env private'"),
        tool("Bash", command="gh pr create --title 'about .env' --body \"mentions .env and git push -f\""),
        tool("Bash", command="grep -rn 'load .env' docs | head"),
        tool("Bash", command="git grep -nE '(^|/).env' -- docs"),
        tool("PowerShell", command="Select-String -Pattern '.env' -Path docs/a.md"),
        tool("Bash", command="git commit -m \"$(cat <<'EOF'\nfix: \"quote\" the .env rule; rm -rf extracted/TempleOS\nEOF\n)\""),
        tool("PowerShell", command="git commit -m @'\nfix: the .env rule; git push -f\n'@"),
        tool("Bash", command="cat > a.md <<'EOF'\nNever run rm -rf extracted/TempleOS or read .env\nEOF"),
        # A backslash elsewhere in the command does not reach the written text.
        tool("Bash", command="py - <<'EOF'\nprint(1)\nEOF\ngrep -n 'a\\|b' file.rs"),
        tool("PowerShell", command="cd C:\\x; py -c \"print(1)\""),
        tool("Bash", command="grep -n 'sed -i\\|py -c' AGENTS.md"),
    ]
    for data in blocked:
        check(failed, f"block {data['tool_input']}", run("bash", data)[0], 2)
    for data in allowed:
        check(failed, f"allow {data['tool_input']}", run("bash", data)[0], 0)

    # A guard that cannot judge says so and lets the action continue (user decision 2026-12-22).
    for text in ("", "not json", "null", "[1]", '{"tool_input": {"command": 5}}'):
        r = subprocess.run([sys.executable, "-I", str(GUARD), "bash"], input=text, capture_output=True, text=True, timeout=30)
        check(failed, f"warn on {text!r}", (r.returncode, "guard did not run" in r.stderr, "Traceback" in r.stderr),
              (1, True, False))
    for config, event in (("settings.json", "PreToolUse"), ("../.codex/hooks.json", "PreToolUse")):
        text = GUARD.parents[1].joinpath(config).read_text(encoding="utf-8")
        for rule in json.loads(text)["hooks"][event]:
            command = shlex.split(rule["hooks"][0]["command"])
            danger = json.dumps(tool("Bash", command="git push -f"))
            with tempfile.TemporaryDirectory(prefix="no repo ") as away:
                for where, root, want in ((away, "", 1), (away, str(GUARD.parents[2]), 2)):
                    if "merge" in command[-1]:   # judges another payload; only its lookup matters here
                        want = want if want == 1 else 0
                    r = subprocess.run([sys.executable, *command[1:]], cwd=where, input=danger, capture_output=True,
                                       text=True, timeout=30, env={**os.environ, "CLAUDE_PROJECT_DIR": root})
                    check(failed, f"{config} from {'project dir' if root else 'nowhere'}", r.returncode, want)
                    check(failed, f"{config} warns", "guard did not run" in r.stderr, want == 1)
                # A nested clone inside the checkout, such as tools/ree, finds the guard above it.
                nested = Path(away, "tools/ree")
                nested.mkdir(parents=True)
                for folder in (".claude/hooks", ".codex/hooks"):
                    shutil.copytree(GUARD.parents[2] / folder, Path(away, folder))
                subprocess.run(["git", "init", "-q", str(nested)], check=True)
                r = subprocess.run([sys.executable, *command[1:]], cwd=nested, input=danger, capture_output=True,
                                   text=True, timeout=30, env={**os.environ, "CLAUDE_PROJECT_DIR": ""})
                check(failed, f"{config} in a nested clone", r.returncode, 0 if "merge" in command[-1] else 2)

    deny = json.loads(GUARD.parents[1].joinpath("settings.json").read_text(encoding="utf-8"))["permissions"]["deny"]
    for rule in ("Read(.env*)", "Read(!.env.example)", "Edit(/klib/src/hc.rs)", "Edit(/kernel/src/exports.rs)",
                 "Edit(/extracted/**)", "Edit(/tools/ree/**)", "Bash(git push --force *)", "PowerShell(git reset --hard *)"):
        check(failed, f"deny list holds {rule}", rule in deny, True)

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
