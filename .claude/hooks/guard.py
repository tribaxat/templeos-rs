"""Claude Code hooks for this project.

  py -I .claude/hooks/guard.py bash   PreToolUse on shell, Read, Grep and edit tools: refuse
                                      private .env files, writes to protected paths and physical disks,
                                      destructive Git (force push, push to main, reset --hard, clean -f,
                                      --no-verify, checkout or restore of "."), shell-written text with
                                      backslashes, and check a `gh pr merge`.
  py -I .claude/hooks/guard.py merge  PreToolUse on T3's pull request merge: check the documentation.
  py -I .claude/hooks/guard.py scan   PostToolUse: warn when tool output looks like a credential,
                                      naming only its kind. Never blocks and never echoes the value.
  py -I .claude/hooks/guard.py env    SessionStart: put cargo on PATH for later Bash commands.

Tests: py -I .claude/hooks/test_guard.py

The Bash tool on this host loses or doubles backslashes in heredocs, `sed -i` scripts and
`-c` one-liners (NUL bytes, BEL, split string literals in kernel/holyc sources), so such
text must go through the Write or Edit tool instead.

A guard that cannot run warns with exit status 1 and the action continues. The deny list in
.claude/settings.json covers the worst cases without this script.

A merge is refused when the checker from origin/main finds problems in the pull request's head.
The local checkout may be stale. Never run code from a proposed merge in a hook.
Only a finding of the check blocks.
"""

import json
import os
import posixpath
import re
import shlex
import subprocess
import sys

WRITES_TEXT = re.compile(r"\bsed\s+(-\w*\s+)*-i|\b(py|python3?)\s+(-\w+\s+)*-c\b")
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
PROTECTED = re.compile(r"(?:^|/)(?:extracted(?:$|/(?:TempleOS|\*)(?:/|$))|tools/ree(?:/|$)|TempleOS_v5-03\.ISO$"
                       r"|klib/src/hc\.rs$|kernel/src/exports\.rs$)", re.I)
ORIGINAL = re.compile(r"(?:^|/)extracted(?:/TempleOS)?/?$", re.I)   # the tree itself, not a file in it
RECURSIVE = re.compile(r"-(?=[rfvid]*r)[rfvid]+|-rec[a-z]*|--recursive|/s")
DEVICE = re.compile(r"PhysicalDrive[\d$]|(?:^|=)/dev/(?:[sh]d[a-z]|nvme\d|disk\d|mmcblk\d)", re.I)
DISK_TOOLS = {"diskpart", "clear-disk", "initialize-disk", "format-volume", "new-partition", "set-partition",
              "remove-partition", "mountvol", "bcdedit"}

# A small shell reader, enough to tell what a command does from what its text mentions. It is best effort:
# a script, a variable or an unusual quoting can still hide an operation.
HEREDOC = re.compile(r"<<-?[ \t]*(?P<q>['\"]?)(?P<tag>\w+)(?P=q)(?P<head>[^\n]*)\n"
                     r"(?P<body>(?:.*?\n)??)[ \t]*(?P=tag)[ \t]*(?=\n|\)|\Z)", re.S)
PIPED = re.compile(r"\|\s*(?:\S*/)?(?:ba|z)?sh\b|\|\s*(?:pwsh|powershell)\b", re.I)   # a heredoc fed to a shell
OWNER = re.compile(r"(?:^|[;&|(\n])[ \t]*([\w./-]+)[^;&|(\n]*\Z")
TOKEN = re.compile(r"""(?P<redirect>&>>?|\d?[<>]+[|&]?)|(?P<end>[;&|()\n]+|[{}](?=\s|[;|)]|\Z))"""
                   r"""|(?P<word>@'.*?\n'@|@".*?\n"@|(?:"[^"]*"|'[^']*'|[^\s;&|<>()"'])+)""", re.S)
QUOTED = re.compile(r'"([^"]*)"|\'([^\']*)\'')
WRAPPERS = {"sudo", "env", "command", "exec", "time", "nohup", "xargs", "wsl", "if", "while", "then", "do", "else", "!"}
SHELLS = {"sh", "bash", "zsh", "pwsh", "powershell", "cmd"}
SEARCH = {"grep", "egrep", "fgrep", "rg", "findstr", "select-string", "sls"}
CHANGES = {"rm", "mv", "tee", "truncate", "del", "erase", "move", "mi", "ri", "ni", "tee-object", "move-item",
           "remove-item", "new-item", "set-content", "add-content", "clear-content", "out-file"}
MESSAGE = {"git": (r"-[a-z]*m|--message", r"-m.|--message="),
           "gh": (r"-[btn]|--body|--title|--notes|--subject", r"--(?:body|title|notes|subject)=")}


def private(value):
    return any(m[0].lower() != ".env.example" for m in PRIVATE.finditer(value))


def protected(path):
    return bool(PROTECTED.search(posixpath.normpath(path.replace("\\", "/"))))


def commands(text):
    """Each simple command: its words without quotes, the files it redirects to and from, where it starts and ends."""
    words, out, source, start, stop, target = [], [], [], None, None, None
    for m in [*TOKEN.finditer(text), None]:
        if m is None or m.lastgroup == "end":
            if start is not None:
                yield words, out, source, start, stop
            words, out, source, start, target = [], [], [], None, None
            continue
        start, stop = m.start() if start is None else start, m.end()
        if m.lastgroup == "redirect":
            target = out if ">" in m[0] else source
            continue
        raw = m[0]
        value = raw[2:-2] if raw.startswith(("@'", '@"')) else QUOTED.sub(lambda q: q[1] or q[2] or "", raw)
        (words if target is None else target).append(value)
        target = None


def lead(words):
    """The program a command runs, without its folder, and its arguments."""
    for i, w in enumerate(words):
        name = w.rsplit("/", 1)[-1].lower().removesuffix(".exe")
        if not (name in WRAPPERS or re.match(r"\w+=", w) or i and w.startswith("-")):
            return name, words[i + 1:]
    return "", []


def subcommand(args):
    """Git's verb and its arguments, past any options before it."""
    skip = False
    for i, a in enumerate(args):
        if skip or a in ("-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env"):
            skip = not skip
        elif not a.startswith("-"):
            return a.lower(), args[i + 1:]
    return "", []


def unsafe_git(words):
    action, given = subcommand(words)
    args = [a.lower() for a in given]
    options = args[:args.index("--")] if "--" in args else args
    if action in ("push", "clean") and "--no-dry-run" not in options and any(
            a == "--dry-run" or re.fullmatch(r"-[a-z]*n[a-z]*", a) for a in options):
        return False
    if action == "reset" and "--hard" in args:
        return True
    if action in ("push", "commit") and "--no-verify" in args or (
            action == "commit" and any(re.fullmatch(r"-[aqsv]*n[a-z]*", a) for a in given)):
        return True
    if action in ("push", "clean") and any(re.fullmatch(r"-[a-z]*f[a-z]*|--force", a) for a in args):
        return True
    if action == "push" and any(a.startswith("+") or a.split(":")[-1] in ("main", "refs/heads/main") for a in args):
        return True
    # A discard of every uncommitted change. Only unstaging keeps the files.
    unstages = action == "restore" and {"--staged", "-S"} & set(given) and not {"--worktree", "-W"} & set(given)
    return action in ("checkout", "restore") and not unstages and any(a in (".", "./", ":/") for a in args)


def files(program, args):
    """The words that can name a file the command opens: not commit or PR text, not a search pattern."""
    if program == "git" and subcommand(args)[0] == "grep":
        program, args = "grep", subcommand(args)[1]
    option, attached = MESSAGE.get(program, (None, None))
    explicit = r"-e|--regexp|-pattern"
    pattern = program in SEARCH and not any(re.fullmatch(explicit, a, re.I) for a in args)
    out, skip, keep = [], False, False
    for a in args:
        if skip:
            skip = False
        elif option and re.fullmatch(option, a) or program in SEARCH and re.fullmatch(explicit, a, re.I):
            skip = True
        elif attached and re.match(attached, a):
            pass
        elif pattern and not keep and not a.startswith("-"):
            pattern = False
        else:
            # Only options that take a value in every search tool: the word after them is no pattern.
            keep = bool(re.fullmatch(r"-[ABCmfgtd]|--(?:glob|type|max-count|file)|-(?:literal)?path", a, re.I if len(a) > 2 else 0))
            out.append(a)
    return out


def changed(program, args):
    """The words that name what the command writes, moves or removes."""
    low = [a.lower() for a in args]
    if program in ("cp", "copy", "copy-item", "cpi"):
        paths = [a for a in args if not a.startswith("-")]
        into = [args[i + 1] for i, a in enumerate(low[:-1]) if a in ("-t", "--target-directory", "-destination")] or paths[-1:]
        # A worktree gets its own copy of the original tree this way, whole or by its contents.
        copies = any(ORIGINAL.search(re.sub(r"/[.*]$", "", p)) for p in paths if p not in into)
        return [p for p in into if not (copies and ORIGINAL.search(p))]
    if program == "dd":
        return [a[3:] for a in args if a.startswith("of=")]
    if program in ("new-item", "ni") and {"junction", "symboliclink", "hardlink", "directory"} & set(low):
        return []   # creates a link or folder and never replaces one
    if program in ("rm", "remove-item", "ri", "del", "erase") and not any(RECURSIVE.fullmatch(a) for a in low):
        return [p for a in args for p in a.split(",") if not ORIGINAL.search(p)]   # at most removes a link to the tree
    if program in CHANGES or program == "sed" and any(re.match(r"-[a-z]*i|--in-place", a) for a in low) or (
            program in ("rmdir", "rd") and {"/s", "-recurse", "-r"} & set(low)):
        return [p for i, a in enumerate(args) if not i or low[i - 1] != "-value" for p in a.split(",")]
    return []


def substitutions(text):
    """The commands inside each outermost $(...) of a string."""
    out, i = [], text.find("$(")
    while i >= 0:
        depth, j = 1, i + 2
        while j < len(text) and depth:
            depth += {"(": 1, ")": -1}.get(text[j], 0)
            j += 1
        out.append(text[i + 2:j - 1])
        i = text.find("$(", j)
    return out


def judge(cmd, depth=0):
    """'unsafe' or 'text' when the shell text must not run, else None."""
    text, found = cmd.replace("\r\n", "\n"), None
    while m := HEREDOC.search(text):
        owner = OWNER.search(text[:m.start()])
        owner = "bash" if PIPED.search(m["head"]) else lead([owner[1]])[0] if owner else ""
        found = "text" if "\\" in m["body"] else found
        if owner in SHELLS and judge(m["body"], depth + 1) == "unsafe" or (
                owner not in SHELLS | {"cat", "tee", "git", "gh"} and private(m["body"])):
            return "unsafe"
        text = text[:m.start()] + m["head"] + text[m.end():]
    if "<<" in text and "\\" in cmd:   # not a complete heredoc: judge the whole command
        found = "text"
    # Join continued lines and turn Windows separators. The length stays, so positions hold in both.
    flat = re.sub(r"[\\`]\n", "  ", text).replace("\\", "/")
    for words, out, source, start, stop in commands(flat):
        program, args = lead(words)
        raw, written = text[start:stop], changed(program, args) + out
        if (any(private(w) for w in [*files(program, args), *words[:len(words) - len(args)], *out, *source])
                or any(protected(w) or DEVICE.search(w) for w in written)
                or program in DISK_TOOLS or program == "format" and any(re.fullmatch(r"[a-z]:", a, re.I) for a in args)
                or program.startswith("qemu") and any(DEVICE.search(a) for a in args)
                or program == "git" and unsafe_git(args)):
            return "unsafe"
        if "\\" in raw and program not in SEARCH | {"git", "gh"} and WRITES_TEXT.search(raw):
            found = "text"
        inner = [s for q in re.findall(r"'[^']*'|\"([^\"]*)\"", raw) for s in substitutions(q)]
        if program in SHELLS:
            inner += [" ".join(args[i + 1:]) for i, a in enumerate(args) if re.fullmatch(r"-\w*c|/c|-command", a, re.I)][:1]
        for part in inner if depth < 4 else ():
            verdict = judge(part, depth + 1)
            if verdict == "unsafe":
                return verdict
            found = verdict or found
    return found


def bash(data):
    args = data.setdefault("tool_input", {})
    cmd = args.get("command", args.get("cmd", ""))
    if isinstance(cmd, list):
        cmd = " ".join(cmd)
    args["command"] = cmd
    path = args.get("file_path", args.get("notebook_path", args.get("path", "")))
    verdict = judge(cmd)
    if private(path.replace("\\", "/")) or private(args.get("glob", "")) or verdict == "unsafe" or (
            data.get("tool_name") in ("Write", "Edit", "MultiEdit", "NotebookEdit") and protected(path)):
        sys.stderr.write("Blocked: private or protected file, physical disk or destructive Git operation. "
                         "Report the conflict to the user.\n")
        sys.exit(2)
    if verdict == "text":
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
    try:
        {"bash": bash, "merge": merge, "scan": scan, "env": env}[mode]({} if mode == "env" else json.load(sys.stdin))
    except Exception as e:   # warn and continue, by the user's decision of 2026-12-22 (docs/AI-Setup.md)
        sys.exit(f"guard did not run, this action was not checked: {type(e).__name__}: {e}")
