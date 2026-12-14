"""Run the shared shell policy with the Codex PreToolUse payload."""
from pathlib import Path
import runpy
import sys

if __name__ == "__main__":
    sys.argv[1:] = ["bash"]
    runpy.run_path(str(Path(__file__).resolve().parents[2] / ".claude/hooks/guard.py"), run_name="__main__")
