# TempleOS development with Codex

Read the shared [CLAUDE.md](CLAUDE.md) in full before work. All its rules apply.
If missing, use `C:/Projects/TempleOS/CLAUDE.md` in the main checkout,
which holds reference sources and VM images.

## Find the rules for a task

Run `py -I tools/scripts/check_docs.py --rules PATH...` from the root before edits or review and on scope changes. Read matching rules.
Use the [index](docs/README.md), [decisions](docs/Decision-Index.md) and [commands](docs/Commands.md).
Read applicable guides and parents even from root, including cross-directory rules.

[holyc](holyc/CLAUDE.md), [klib](klib/CLAUDE.md),
[probes](tools/scripts/probes/CLAUDE.md),
[kernel](kernel/CLAUDE.md), [kernel/src/api](kernel/src/api/CLAUDE.md), [hcbindgen](hcbindgen/CLAUDE.md), [patches](patches/CLAUDE.md), [tools/apps](tools/apps/CLAUDE.md), [tools/scripts](tools/scripts/CLAUDE.md), and [docs](docs/CLAUDE.md).

Follow [focused search](CLAUDE.md#code-search). Incidental matches alone do not trigger guides.

| Area | Codex skills (prefix each with `$templeos-`) |
|---|---|
| Status | [progress](.agents/skills/templeos-progress/SKILL.md), [fleet](.agents/skills/templeos-fleet/SKILL.md), [blockers](.agents/skills/templeos-blockers/SKILL.md), [next](.agents/skills/templeos-next/SKILL.md) |
| Delivery | [investigate](.agents/skills/templeos-investigate/SKILL.md), [implement](.agents/skills/templeos-implement/SKILL.md), [ship](.agents/skills/templeos-ship/SKILL.md), [review-change](.agents/skills/templeos-review-change/SKILL.md), [issues](.agents/skills/templeos-issues/SKILL.md) |
| Project | [roadmap-audit](.agents/skills/templeos-roadmap-audit/SKILL.md), [agent-doctor](.agents/skills/templeos-agent-doctor/SKILL.md), [cleanup](.agents/skills/templeos-cleanup/SKILL.md), [screenshots](.agents/skills/templeos-screenshots/SKILL.md) |
| Support | [kernel-gates](.agents/skills/templeos-kernel-gates/SKILL.md), [debug-hung-kernel](.agents/skills/templeos-debug-hung-kernel/SKILL.md), [ref-check](.agents/skills/templeos-ref-check/SKILL.md), [delegate-brief](.agents/skills/templeos-delegate-brief/SKILL.md), [coordinator](.agents/skills/templeos-coordinator/SKILL.md), [guide-maintenance](.agents/skills/templeos-guide-maintenance/SKILL.md) |

See [examples](docs/Commands.md#agent-commands). If unavailable use [shared skills](CLAUDE.md#skills-to-use) directly. Add both entries and links together.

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
