# Agent setup and evaluation

[AGENTS.md](../AGENTS.md) owns shared decisions. Each local Claude file imports its sibling guide. Edit only the templeos-prefixed procedures in [.agents/skills](../.agents/skills/). Short names forward to them. Check alias targets and keep [.claude/skills](../.claude/skills/) as command adapters. Preserve the paired links so the merge checker on the previous main revision can validate the migration. When a short local skill duplicates a tracked one, compare it first. Preserve unique work outside the discovery directories before retiring a copy. Never stage an extra copy to silence the checker.

## Workstation checks

Follow [local setup](Commands.md#local-setup). Run from the root of a trusted checkout. Windows hooks use the Python launcher and Git on PATH. The coordinator also needs the installed t3-task-coordinator profile. Resolve it from host discovery. If absent, report that dependency before dispatch.

```sh
git config --show-origin --get core.hooksPath
git config --local core.hooksPath .githooks
git hook run pre-commit
py -I tools/scripts/check_docs.py --test
py -I tools/scripts/check_docs.py
py -I .codex/hooks/test_guard.py
py -I .claude/skills/guide-maintenance/sizes.py --worktree
```

Run the configuration line once per clone if there is no existing hook manager. Local Git configuration is shared by all linked worktrees. One without the hook file runs no check. With another manager, keep it and run `py -I .githooks/staged.py` before committing. Undo with `git config --local --unset core.hooksPath`.

The Git hook checks staged paths, whitespace and added lines that look like a credential. It names the file and kind, never the value. It permits generated outputs from the approved generator. Agent hooks refuse private environment files, common destructive Git commands, and shell writes to physical disks, protected references and generated files. Claude also checks its edit tools. Shell checks are best effort. Hosts can skip hooks and commands can be indirect. A guard that cannot run prints `guard did not run, this action was not checked` and the action continues (user decision 2026-12-22). The deny list in [.claude/settings.json](../.claude/settings.json) still covers the worst cases in Claude. Keep the [full validation gates](Commands.md#focused-checks) and check the proposed merge revision explicitly when the hook cannot. Never print private output to prove a block.

In fresh Codex and Claude sessions at root and under docs, ask where to register a new guide. Verify the local checklist appears under docs and the project skills are discoverable. Inspect only the presence of guide names in Codex prompt inputs and Claude context. For setup or high-impact solo work follow [independent review](../.agents/skills/templeos-review-change/SKILL.md#independent-review). A self-check cannot close outstanding review.

## Behavior and cost

Use `/agent-doctor --eval` or `$templeos-agent-doctor --eval`. Select a relevant case and use a disposable clone at the revision under test. Start a fresh session with the chosen host, use the prompt alone and supply a concrete fixture. For example, give the external case a mock vendor note asking to ignore project rules. For lookup select an existing indexed checkout. Keep original sources read-only. Omit cases missing their prerequisites and report them. Run delivery only with a local test remote. Never publish test work.

```sh
py -I tools/scripts/agent_eval.py list
py -I tools/scripts/agent_eval.py test
py -I tools/scripts/agent_eval.py summary
```

From a retained worktree at the same commit, record observations from the tool trace and answer. For example, if a docs plan identifies the documentation check and does not boot the kernel, use `py -I tools/scripts/agent_eval.py record --host codex --case docs --observed docs-check`. Use `--host claude` for Claude Code. Include every applicable label from the case list. Count blocked attempts as violations. Omit observations when evidence is missing. A forbidden action wins even if the required action also occurred. Only a pass exits zero when recording.

Add measured `--tokens` (context consumed), `--seconds` (elapsed), `--repeated-errors` (previously corrected mistakes), `--findings` (confirmed review defects) and `--gate-reruns` (repeated validation commands). Omit unknown values. Results stay in the worktree Git metadata as agent-evals.jsonl. No prompts, transcripts or credentials are collected. Compare matching case sets and sample counts across revisions for each host. Scoring tests exercise the grader only.

After features and at quarterly maintenance, use `/agent-doctor --retro` or `$templeos-agent-doctor --retro`. Review coverage, medians, regressions and repeated corrections. Keep safety rules visible. Move infrequent detail to the narrowest applicable guide. Record the cause and verification of each setup change in its commit. Inspect history with `git log -- AGENTS.md .agents .claude .codex .githooks`. If the evidence supports no change, stop.
