"""Cheap checks on the Git index only. Never inspect private file contents."""
import re
import subprocess
import sys


def check():
    names = subprocess.check_output(["git", "diff", "--cached", "--no-renames",
                                     "--name-only", "--diff-filter=ACMT", "-z"])
    for name in names.decode("utf-8", "surrogateescape").lower().split("\0"):
        base = name.rsplit("/", 1)[-1].rstrip(" .")
        if (base != ".env.example" and re.fullmatch(r"\.env(?:\..*)?", base)
                or name.startswith("extracted/templeos/") or base == "templeos_v5-03.iso"
                or name.endswith(".claude/settings.local.json") or base == "claude.local.md"):
            sys.exit("Protected or private path staged. Check the index before committing.")
    return subprocess.call(["git", "diff", "--cached", "--check"])


if __name__ == "__main__":
    sys.exit(check())
