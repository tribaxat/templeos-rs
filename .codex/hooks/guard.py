"""Codex counterpart of .claude/hooks/guard.py; receives PreToolUse JSON."""

import json
from pathlib import Path
import re
import subprocess
import sys


WRITES_TEXT = re.compile(r"<<|\bsed\s+(-\w*\s+)*-i|\b(py|python3?)\s+(-\w+\s+)*-c\b")


def main():
    args = json.load(sys.stdin).get("tool_input", {})
    command = args.get("command", args.get("cmd", ""))
    if isinstance(command, list):
        command = " ".join(command)
    if "\\" in command and WRITES_TEXT.search(command):
        sys.stderr.write(
            "Blocked: shell-written text with backslashes can be corrupted here. "
            "Use apply_patch to write the file or a script, then run the script.\n"
        )
        return 2
    if re.search(r"(?:^|[;&|(\n])\s*gh\s+pr\s+merge\b", command):
        # The documentation check of a merge is the Claude guard's; it prints its own reason.
        shared = Path(__file__).parents[2] / ".claude/hooks/guard.py"
        return subprocess.run(
            [sys.executable, "-I", str(shared), "merge"],
            input=json.dumps({"tool_input": {"command": command}}),
            text=True,
        ).returncode
    return 0


if __name__ == "__main__":
    sys.exit(main())
