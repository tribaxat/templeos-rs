"""Cheap checks on the Git index only: private paths, added credentials and whitespace. Never print a value."""
from pathlib import Path
import re
import runpy
import subprocess
import sys

GUARD = Path(__file__).resolve().parents[1] / ".claude/hooks/guard.py"


def credentials(diff, secrets):
    """(path, kind) of every added line of a -U0 diff that matches a credential pattern of the agent guard."""
    found, path, header = set(), "", True
    for line in diff.decode("utf-8", "replace").split("\n"):
        if line.startswith("diff --git "):
            header = True
        elif line.startswith("@@"):
            header = False
        elif header and line.startswith("+++ "):
            path = line[4:].strip().strip('"').removeprefix("b/")
        elif not header and line.startswith("+"):
            found.update((path, kind) for kind, pattern in secrets.items() if pattern.search(line))
    return sorted(found)


def check():
    names = subprocess.check_output(["git", "diff", "--cached", "--no-renames",
                                     "--name-only", "--diff-filter=ACMT", "-z"])
    for name in names.decode("utf-8", "surrogateescape").lower().split("\0"):
        base = name.rsplit("/", 1)[-1].rstrip(" .")
        if (base != ".env.example" and re.fullmatch(r"\.env(?:\..*)?", base)
                or name.startswith("extracted/templeos/") or base == "templeos_v5-03.iso"
                or name.endswith(".claude/settings.local.json") or base == "claude.local.md"):
            sys.exit("Protected or private path staged. Check the index before committing.")
    try:
        secrets = runpy.run_path(str(GUARD))["SECRETS"]
    except Exception as e:   # a broken guard warns, as it does for agents
        print(f"The staged content was not checked for credentials: {type(e).__name__}", file=sys.stderr)
        secrets = {}
    found = credentials(subprocess.check_output(
        ["git", "diff", "--cached", "-U0", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames"]), secrets)
    if found:
        sys.exit("Staged content looks like it holds a credential. Remove it, and revoke it if it is real:\n"
                 + "\n".join(f"  {path}: {kind}" for path, kind in found))
    return subprocess.call(["git", "diff", "--cached", "--check"])


if __name__ == "__main__":
    sys.exit(check())
