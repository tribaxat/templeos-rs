# TempleOS development with Codex

Read `CLAUDE.md` in full before working. It is the shared project guide for both
Claude and Codex: architecture, source-of-truth rules, HolyC boundaries, commands,
testing, documentation, delegation and shipping requirements all apply.
If it is absent in a worktree, read `C:/Projects/TempleOS/CLAUDE.md`. Reference
sources and VM images live in that main checkout; follow its worktree guidance.
Do not treat a missing local guide as permission to skip it.

## Codex equivalents

- Use `apply_patch` for the guide's Write/Edit operations. Preserve LF endings.
- `.codex/hooks.json` runs the Codex shell guard. It carries over the Claude
  backslash rule for shell commands, including calls made through code mode, and
  runs the documentation check of `.claude/hooks/guard.py` on a `gh pr merge`.
  This is a guardrail, not a complete security boundary; the written rules apply
  even when hooks are unavailable in a host or worktree.
- `.codex/config.toml` adds the installed Rust toolchain to the shell PATH for
  this Windows checkout; `py -I .codex/setup_local.py` writes it. If a host
  overrides it, invoke `C:/Users/AIITACO/.cargo/bin/cargo.exe` directly. Bash
  environment assignments in the guide need PowerShell's `$env:NAME = 'value'`
  syntax in PowerShell.
- The project skills are plain files, `.claude/skills/<name>/SKILL.md`. Codex
  does not load them by itself: when a row of "Skills to use" in `CLAUDE.md`
  matches the situation, read that file and follow it. They replace the copies
  of Claude's project notes that Codex used to keep.
- Caveman and Ponytail are already installed for Codex. Use the named skill
  when available. For Claude-only `code-review`, `security-review`, `simplify`
  and `Explore`, use the available Codex review/search tools or perform the
  equivalent review directly. Do not claim an unavailable command ran.
  Security review covers unsafe boundaries, untrusted disk/firmware data and
  JIT memory; simplification preserves behavior and removes needless complexity.
- T3 Code does not execute Claude slash commands. Carry out their documented
  workflow with the available tools. Delegation still needs authorization under
  the current host's instructions; the project's two-delegate limit is a ceiling.
- Coordinated backlog work, Codex included, follows `docs/Coordination-Policy.md`.
  Its "Fast path" section overrides older policy text, scheduled prompts and
  handoffs. The `t3-task-coordinator` skill of the user's profile holds the
  scripts and templates it names.

Keep project facts in `CLAUDE.md`; keep only Codex-specific differences here.
For AI configuration changes, validate configuration and hook behavior; Rust and
QEMU gates apply when Rust/kernel behavior changes. Report checks actually run.
