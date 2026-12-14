"""Report tracked instruction files above review targets without editing them."""

import argparse
from pathlib import Path
import subprocess


GUIDES = ("CLAUDE.md", "AGENTS.md")


def target(path):
    if path.startswith(".claude/rules/"):
        return 1024
    if path == "AGENTS.md":
        return 12000
    if path in ("CLAUDE.md", "docs/AGENTS.md"):
        return 5000
    return 3000 if path.endswith("/AGENTS.md") else 512


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worktree", action="store_true",
                        help="measure files on disk, including staged additions")
    args = parser.parse_args()
    if subprocess.check_output(["git", "rev-parse", "--show-prefix"]).strip():
        parser.error("run from the repository root")
    if args.worktree:
        files = subprocess.check_output(["git", "ls-files", "-z", "--", *GUIDES, "*/CLAUDE.md",
                                         "*/AGENTS.md", ".claude/rules/*.md"])
        rows = [(p, Path(p).stat().st_size, "worktree")
                for p in files.decode().split("\0") if p]
    else:
        tree = subprocess.check_output(["git", "ls-tree", "-rlz", "HEAD"])
        rows = []
        for entry in tree.decode().split("\0"):
            if not entry:
                continue
            info, path = entry.split("\t", 1)
            if path.split("/")[-1] in GUIDES or path.startswith(".claude/rules/") and path.endswith(".md"):
                _, _, blob, size = info.split()
                rows.append((path, int(size), blob))
    if not set(GUIDES).issubset(p for p, _, _ in rows):
        parser.error("missing root guides")
    flagged = 0
    for path, size, blob in rows:
        if size > target(path):
            print(f"review {path} {size}/{target(path)} bytes {blob}")
            flagged += 1
    print(f"{len(rows)} guides, {sum(r[1] for r in rows)} bytes, {flagged} to review")


if __name__ == "__main__":
    main()
