"""Claude Code hooks for this project.

  py -I .claude/hooks/guard.py bash   PreToolUse on shell, Read, Grep and edit tools: refuse
                                      private .env files, edits of protected paths, destructive Git
                                      (force push, push to main, reset --hard, clean -f, --no-verify),
                                      shell-written text with backslashes, and check a `gh pr merge`.
  py -I .claude/hooks/guard.py merge  PreToolUse on T3's pull request merge: check the documentation.
  py -I .claude/hooks/guard.py scan   PostToolUse: warn when tool output looks like a credential,
                                      naming only its kind. Never blocks and never echoes the value.
  py -I .claude/hooks/guard.py env    SessionStart: put cargo on PATH for later Bash commands.

Tests: py -I .claude/hooks/test_guard.py

The Bash tool on this host loses or doubles backslashes in heredocs, `sed -i` scripts and
`-c` one-liners (NUL bytes, BEL, split string literals in kernel/holyc sources), so such
text must go through the Write or Edit tool instead.

A merge is refused when the checker from origin/main finds problems in the pull request's head.
The local checkout may be stale. Never run code from a proposed merge in a hook.
Only a finding of the check blocks.
"""

import json
import os
import re
import shlex
import subprocess
import sys

WRITES_TEXT = re.compile(r"<<|\bsed\s+(-\w*\s+)*-i|\b(py|python3?)\s+(-\w+\s+)*-c\b")
GH_MERGE = re.compile(r"(?:^|[;&|(\n])\s*gh\s+pr\s+merge\b([^;&|\n]*)")   # as a command, not inside a message
TAKES_VALUE = {"-R", "--repo", "-b", "--body", "-F", "--body-file", "-t", "--subject", "-A", "--author-email"}


def run(*cmd, **kw):
    return subprocess.run(cmd, capture_output=True, **kw)


def gh_head(words):
    """The head commit that `gh pr merge <words>` would merge."""
    if "--match-head-commit" in words[:-1]:
        return words[words.index("--match-head-commit") + 1]
    target, skip = [], False
    for w in words:
        if skip or w in TAKES_VALUE:
            skip = not skip
        elif not w.startswith("-"):
            target = [w]
            break
    return run("gh", "pr", "view", *target, "--json", "headRefOid", "-q", ".headRefOid").stdout.decode().strip()


def merge(data):
    arg = data.get("tool_input", {})
    try:
        sha = arg.get("expectedHeadSha")
        if not sha:
            found = GH_MERGE.search(arg.get("command", ""))
            sha = found and gh_head(shlex.split(found.group(1)))
        if not sha or not re.fullmatch(r"[0-9a-f]{7,40}", sha):
            return
        if run("git", "cat-file", "-e", sha + "^{commit}").returncode:
            run("git", "fetch", "-q", "origin", sha)
        script = run("git", "show", "origin/main:tools/scripts/check_docs.py")
        if script.returncode:
            return
        result = run(sys.executable, "-I", "-", "--rev", sha, input=script.stdout)
    except (OSError, ValueError):
        return
    if result.returncode == 1 and result.stdout.strip():   # a crash of the check prints no finding
        sys.stderr.write(
            "Blocked: the documentation check fails on the head of this pull request. Index the "
            "document or fix the reference in the branch, push, and merge the new head.\n"
            + result.stdout.decode("utf-8", "replace")
        )
        sys.exit(2)


PRIVATE = re.compile(r"(?<![\w.-])\.env(?:\.[\w.*?-]+)?(?![\w.-])", re.I)
PROTECTED = re.compile(r"(?:^|/)(?:extracted/TempleOS(?:/|$)|TempleOS_v5-03\.ISO$|klib/src/hc\.rs$|kernel/src/exports\.rs$)", re.I)
GIT = re.compile(r"(?:^|[;&|(\n])\s*git(?:\.exe)?\s+(?:(?:-C|-c)\s+\S+\s+)*(push|reset|clean|commit)\b([^;&|\n]*)", re.I)


def private(value):
    return any(m[0].lower() != ".env.example" for m in PRIVATE.finditer(value))


def unsafe_git(command):
    for action, tail in GIT.findall(command):
        args = tail.lower().replace('"', '').replace("'", "").split()
        action = action.lower()
        options = args[:args.index("--")] if "--" in args else args
        if action in ("push", "clean") and "--no-dry-run" not in options and any(
                a == "--dry-run" or re.fullmatch(r"-[a-z]*n[a-z]*", a) for a in options):
            continue
        if action == "reset" and "--hard" in args:
            return True
        if action in ("push", "commit") and "--no-verify" in args:
            return True
        if action in ("push", "clean") and any(re.fullmatch(r"-[a-z]*f[a-z]*|--force", a) for a in args):
            return True
        if action == "push" and any(a.startswith("+") or a.split(":")[-1] in ("main", "refs/heads/main") for a in args):
            return True
    return False


def bash(data):
    args = data.setdefault("tool_input", {})
    cmd = args.get("command", args.get("cmd", ""))
    if isinstance(cmd, list):
        cmd = " ".join(cmd)
    args["command"] = cmd
    path = args.get("file_path", args.get("path", "")).replace("\\", "/")
    if private(path) or private(cmd) or private(args.get("glob", "")) or unsafe_git(cmd) or (
            data.get("tool_name") in ("Write", "Edit", "MultiEdit", "NotebookEdit") and PROTECTED.search(path)):
        sys.stderr.write("Blocked protected file or destructive Git operation. Report the conflict to the user.\n")
        sys.exit(2)
    if "\\" in cmd and WRITES_TEXT.search(cmd):
        sys.stderr.write(
            "Blocked: this command writes text holding a backslash through a heredoc, "
            "`sed -i` or `-c` one-liner, and the Bash tool mangles backslashes here. "
            "Write the file (or a script file) with Write, Edit or apply_patch instead.\n"
        )
        sys.exit(2)
    merge(data)


SECRETS = {
    "Anthropic API key": re.compile(r"sk-ant-[A-Za-z0-9_-]{20,}"),
    # Project keys, and legacy keys of 48 alphanumerics; the repository's fixture keys hold hyphens.
    "OpenAI API key": re.compile(r"sk-(?:proj|svcacct|admin)-[A-Za-z0-9_-]{20,}|\bsk-[A-Za-z0-9]{40,}"),
    "GitHub token": re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,})"),
    "AWS access key": re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
    "private key": re.compile(r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY(?: BLOCK)?-----"),
}
SCAN_MAX = 1 << 20   # shortcut: a credential past the first MiB of output is not seen


def scan(data):
    out = data.get("tool_response", "")
    text = out if isinstance(out, str) else json.dumps(out)
    kinds = [k for k, rx in SECRETS.items() if rx.search(text[:SCAN_MAX])]
    if kinds:
        print(json.dumps({"hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": "This output looks like it holds a credential (" + ", ".join(kinds) + "). "
            "Do not repeat, log, commit or send it anywhere. Tell the user which command or file showed it.",
        }}))


def env(_):
    path = os.environ.get("CLAUDE_ENV_FILE")
    if path:
        with open(path, "a", newline="\n") as f:
            f.write('export PATH="$PATH:$HOME/.cargo/bin"\n')


if __name__ == "__main__":
    mode = sys.argv[1]
    {"bash": bash, "merge": merge, "scan": scan, "env": env}[mode]({} if mode == "env" else json.load(sys.stdin))
