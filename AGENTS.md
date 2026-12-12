# TempleOS development with Codex

Read [CLAUDE.md](CLAUDE.md) in full before working. It is the shared project guide for both
Claude and Codex: architecture, source-of-truth rules, HolyC boundaries, commands,
testing, documentation, delegation and shipping requirements all apply.
If it is absent in a worktree, read `C:/Projects/TempleOS/CLAUDE.md`. Reference
sources and VM images live in that main checkout; follow its worktree guidance.
Do not treat a missing local guide as permission to skip it.

## Find the rules for a task

For changes to applications, SDK exports, packages or system images, read
[the distribution guide](docs/Distribution.md) and its
[build and test commands](docs/Commands.md#distributions-and-the-host-sdk).
Check edits in the source checkout. Generated kits and images are disposable outputs.

Start with the [documentation index](docs/README.md), then use the
[decision index](docs/Decision-Index.md) and [commands](docs/Commands.md)
for the area. Even when starting at the root, read the local rules
before editing or reviewing [holyc](holyc/CLAUDE.md), [klib](klib/CLAUDE.md),
[probes](tools/scripts/probes/CLAUDE.md),
[kernel](kernel/CLAUDE.md), [kernel/src/api](kernel/src/api/CLAUDE.md), [hcbindgen](hcbindgen/CLAUDE.md), [patches](patches/CLAUDE.md), [tools/apps](tools/apps/CLAUDE.md), [tools/scripts](tools/scripts/CLAUDE.md), and [docs](docs/CLAUDE.md).
Read applicable parent guides and follow cross-directory rules. Use [focused CodeGraph queries](CLAUDE.md#code-search). Incidental matches alone do not require loading local guides.

| When | Codex skill |
|---|---|
| Choose gates, investigate failures or rebase | [$templeos-kernel-gates](.agents/skills/templeos-kernel-gates/SKILL.md) |
| Diagnose a hang, reset or memory corruption | [$templeos-debug-hung-kernel](.agents/skills/templeos-debug-hung-kernel/SKILL.md) |
| Check original HolyC behaviour | [$templeos-ref-check](.agents/skills/templeos-ref-check/SKILL.md) |
| Prepare an authorized delegation or review | [$templeos-delegate-brief](.agents/skills/templeos-delegate-brief/SKILL.md) |
| Coordinate backlog work or participate as owner or reviewer | [$templeos-coordinator](.agents/skills/templeos-coordinator/SKILL.md) |
| Split or trim guides, including coordinator rollover | [$templeos-guide-maintenance](.agents/skills/templeos-guide-maintenance/SKILL.md) |
| Check completion and report, or ship when asked | [$templeos-ship](.agents/skills/templeos-ship/SKILL.md) |

Each entry links to the shared procedure. If a host omits repository skills,
open the matching file from [Skills to use](CLAUDE.md#skills-to-use) directly.
When adding a shared procedure, add its Codex entry and table row together.

## Codex equivalents

- Use `apply_patch` for the guide's Write/Edit operations. Preserve LF endings.
- `.codex/hooks.json` runs the Codex shell guard. It carries over the Claude
  backslash rule for shell commands, including calls made through code mode, and
  runs the [shared merge check](.claude/hooks/guard.py) for `gh pr merge`
  and T3's `pull_request_merge`. If the host does not run hooks, check the
  proposed head with `py -I tools/scripts/check_docs.py --rev <sha>` before merging.
  This is a guardrail, not a complete security boundary; the written rules apply
  even when hooks are unavailable in a host or worktree.
- `.codex/config.toml` adds the installed Rust toolchain to the shell PATH for
  this Windows checkout; `py -I .codex/setup_local.py` writes it. If a host
  overrides it, invoke `C:/Users/AIITACO/.cargo/bin/cargo.exe` directly. Bash
  environment assignments in the guide need PowerShell's `$env:NAME = 'value'`
  syntax in PowerShell.
- Caveman and Ponytail are profile skills. Use the named skill
  when available. For Claude-only `code-review`, `security-review`, `simplify`
  and `Explore`, use the available Codex review/search tools or perform the
  equivalent review directly. Do not claim an unavailable command ran.
  Security review covers unsafe boundaries, untrusted disk/firmware data and
  JIT memory; simplification preserves behavior and removes needless complexity.
- T3 Code does not execute Claude slash commands. Carry out their documented
  workflow with the available tools. Delegation still needs authorization under
  the current host's instructions; the project's two-delegate limit is a ceiling.
- Coordinated backlog work follows the [coordination policy](docs/Coordination-Policy.md).
  Its "Fast path" section overrides older policy text, scheduled prompts and
  handoffs. The `t3-task-coordinator` skill of the user's profile holds the
  scripts and templates it names.

Keep project facts in the applicable `CLAUDE.md`; keep only Codex-specific differences here.
For AI configuration changes, validate configuration and hook behavior; Rust and
QEMU gates apply when Rust/kernel behavior changes. Report checks actually run.
