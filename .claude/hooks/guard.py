"""Claude Code hooks for this project.

  py -I .claude/hooks/guard.py bash   PreToolUse on Bash: refuse shell-written text with backslashes,
                                      and check the documentation of a `gh pr merge`.
  py -I .claude/hooks/guard.py merge  PreToolUse on T3's pull request merge: check the documentation.
  py -I .claude/hooks/guard.py env    SessionStart: put cargo on PATH for later Bash commands.

The Bash tool on this host loses or doubles backslashes in heredocs, `sed -i` scripts and
`-c` one-liners (NUL bytes, BEL, split string literals in kernel/holyc sources), so such
text must go through the Write or Edit tool instead.

A merge is refused when tools/scripts/check_docs.py fails on the pull request's head. The script is
read from that head, so the session's own checkout may be stale. A head without the script, and a
failure to find or fetch the head, let the merge through: only a finding of the check blocks.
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
        script = run("git", "show", sha + ":tools/scripts/check_docs.py")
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


def bash(data):
    cmd = data.get("tool_input", {}).get("command", "")
    if "\\" in cmd and WRITES_TEXT.search(cmd):
        sys.stderr.write(
            "Blocked: this command writes text holding a backslash through a heredoc, "
            "`sed -i` or `-c` one-liner, and the Bash tool mangles backslashes here. "
            "Write the file (or a script file) with the Write or Edit tool instead.\n"
        )
        sys.exit(2)
    merge(data)


def env(_):
    path = os.environ.get("CLAUDE_ENV_FILE")
    if path:
        with open(path, "a", newline="\n") as f:
            f.write('export PATH="$PATH:$HOME/.cargo/bin"\n')


if __name__ == "__main__":
    mode = sys.argv[1]
    {"bash": bash, "merge": merge, "env": env}[mode]({} if mode == "env" else json.load(sys.stdin))
