---
name: templeos-guide-maintenance
description: Split or shrink TempleOS CLAUDE.md and AGENTS.md files, repair local guide discovery, and audit guide size once on coordinator rollover.
---

# Guide maintenance

### Command discovery

Once per coordinator rollover, compare the [command examples](../../../docs/Commands.md#agent-commands) with paired skill names, descriptions and supported options. Use `py -I tools/scripts/check_docs.py` for links and pairing. Review only changed procedures and at most the last ten user requests already available in the handoff or current conversation. Skip history analysis when none are available. Never scan old threads for this check.

Flag repeated multi-step requests lacking a workflow, overlapping or obsolete commands, verbose descriptions and missing Claude or Codex entries. Prefer an option on an existing skill. Check that examples preserve explicit consent for publication and deletion. Route concrete findings like size flags below. Never install, dispatch or publish as part of this audit.

### Guide size and scope

On rollover and direct audits also run `py -I tools/scripts/check_docs.py --audit-rules` once. Check flagged overlaps and broad patterns for duplicate guidance or unnecessary context. Check changed rules against local guides and [path discovery](../../../docs/Commands.md#path-specific-rules). Prefer a directory guide for one subtree. Keep shared cross-directory rules under 1,024 bytes when practical. Treat these findings like size flags below.

Run `py -I .claude/skills/guide-maintenance/sizes.py` from the repository root. It measures committed UTF-8 file sizes in bytes. Targets are review signals. Never truncate rules to meet them.

On a [coordinator rollover](../../../docs/Coordination-Policy.md), run once after consuming the handoff, outside the dispatch lock. Also check the search instructions below, even when all sizes pass. If no check finds a problem, stop. For flagged paths check for an active maintenance task and reuse it. Otherwise inspect just those files. If a safe reduction exists, route one scoped guide change through the normal owner and review workflow. Keep dispatch moving. If the excess is necessary, record the reason and blob ID in the existing ledger and skip unchanged exceptions on later rollovers. Report a failed scan separately from a clean result. Never edit the shared main checkout.

For rollover and direct audits, use `git grep -inE 'codegraph|max.files|search hit' HEAD -- '*AGENTS.md' '*CLAUDE.md' .agents/skills/templeos-delegate-brief/SKILL.md` to inspect instruction text only. For uncommitted edits omit HEAD. Compare matches with [Code search](../../../AGENTS.md#code-search). Flag instructions that require broad searches by default, exploration for routine coordination or loading guides for every result. Preserve required impact checks and genuine cross-directory dependencies. Do not explore the graph to audit these instructions.

For a direct request or assigned change, inspect the requested scope even below target. Remove duplicate lists already in the [index](../../../docs/README.md), link commands and procedures, and put specialized rules in the narrowest common directory. Keep shared safety, approvals, source precedence, cross-directory triggers and required checks visible at root. Preserve decision numbers and inbound anchors. Check section links manually because the path checker ignores fragments.

Create a local AGENTS.md only for distinct rules. Pair it with a CLAUDE.md importing @AGENTS.md. Link the import from the local guide and both files from the root AGENTS.md. Include parent and cross-directory routes for root sessions. Update the docs index for files under docs. Check delegate briefs for moved requirements.

Compare the old rules with their destinations. Run `py -I tools/scripts/check_docs.py` and verify [instruction discovery](../../../docs/Commands.md#codex-setup-and-verification) from root and affected directories. Run the size scan with `--worktree` after staging. Report size changes and any remaining exceptions. Ship only under existing authority.

[Claude command](../../../.claude/skills/guide-maintenance/SKILL.md)
