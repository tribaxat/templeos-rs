---
name: templeos-plan-work
description: Write an implementation plan for a TempleOS phase, issue, feature or set of fixes, with evidence, decisions for the user, ordered steps and gates. Use before implementing work that is larger than one small fix, or when the user asks for a plan.
---

# Plan work

Usage — `/plan-work <goal, issue, plan ID or audit> [--md]`.

A plan is a proposal. Change no code, issue, branch or pull request while planning. Implementation starts only on an explicit "go", "implement" or [implement](../templeos-implement/SKILL.md) request. A request to plan never authorizes publication.

## 1. Pin the ask

1. Restate the goal in one sentence a user or a test can observe.
2. Keep to the scope the user named. Do not widen it with adjacent tooling, hooks or features they did not ask about. Name anything you left out in one line. Check acronyms and product names against the request before you plan around them.
3. If the source the plan depends on is missing (an audit text, an issue, a thread), say so and ask the user to confirm the one you found.

## 2. Gather evidence before steps

1. Resolve the request to stable IDs in the [implementation plan](../../../docs/Implementation-Plan.md), the [desktop plan](../../../docs/Agent-Desktop-Plan.md) and the [decisions](../../../docs/Decision-Index.md). Respect every decision already made, and name any the plan would change.
2. Run the [guide lookup](../../../docs/Commands.md#path-specific-rules) for the expected paths and read the guides it lists.
3. Read the code the plan touches. Use CodeGraph for Rust and Python where `.codegraph/` exists, and read originals in `extracted/TempleOS/` for compatibility work. Cite each finding as `path:line` or `Kernel/KMain.HC:216`. Find what already exists before proposing new code.
4. Check open issues, open pull requests and active ownership for overlap: `gh issue list --state all --search`, `gh pr list`, and `py -I tools/scripts/gate_overlap.py --plan PATH ...` for the expected paths.
5. Measure what decides the order or the feasibility: a size, a limit, a timing, a gate that is already red on `main`. Label estimates as estimates. Use [ref-check](../templeos-ref-check/SKILL.md) for open questions about original behaviour, or mark them unchecked.

## 3. Ask before writing

1. List the open questions the evidence left. A question belongs here when its answer would change the steps or their order: the scope, the approach, or a decision nobody has made yet.
2. Ask those first, with `AskUserQuestion` in Claude Code or as a numbered message in Codex and T3. Ask at most four at once. Give each question two to four options with a one-line consequence, and put the recommended option first with "(Recommended)". Make each question readable on its own, because the dialog may hide earlier text.
3. Wait for the answers before you write the steps. Do not ask what the code, the docs or an existing decision already settles; look it up instead.
4. Questions whose answers leave the structure unchanged go into the plan's "Decisions for the user" section instead.

## 4. Write the plan

Use these sections, in this order. Drop a section only when it does not apply, and say why in one line.

1. **Goal and scope.** One sentence of outcome, what is in scope, what is out of scope, and the baseline commit and date.
2. **Evidence.** What exists today, with `path:line` citations and measurements. Put what you could not verify in a separate list.
3. **Decisions for the user.** Record the answers from section 3 as decided, then the remaining questions. Number each question. Give each option a letter and a plain-language consequence, and mark exactly one option as recommended with the reason. Say how the recommended set changes the size of the work. Put the questions before the steps that depend on them.
4. **Steps.** Give each step a new stable prefixed ID that does not collide with existing ones. Order the riskiest or most blocking work first, then the smallest safe slices. For each step give the files, the invariant, the edge cases (the reverse operation, an interruption, stale input, each boundary and a competing event, as in [issues](../templeos-issues/SKILL.md)), the acceptance check, what it waits for and what it blocks.
5. **Gates.** The focused command per step from `py -I tools/scripts/gate_overlap.py --focus`, the final gates from `--gates`, the [kernel checks](../../../kernel/AGENTS.md) for kernel steps, gates known to fail on `main` and how to tell an old failure from a new one, and whether a security review is due. Never plan to relax timing to pass TCG.
6. **Parallel work.** Which steps can run at the same time, the files each owner holds, and the shared files only the parent edits. Respect the limit of two delegates in [delegate-brief](../templeos-delegate-brief/SKILL.md) and the [coordination policy](../../../docs/Coordination-Policy.md). Name the steps that change the kernel gates and must run alone.
7. **Documentation.** The docs, guides, skills, index lines and plan IDs that change with each step, from the [documentation checklist](../../../docs/AGENTS.md).
8. **Issues.** File issues only for steps that are ready to dispatch or that wait on a decision. Defer later steps, because early issues go stale. Give the dispatch order and the parent issue of each.
9. **Risks.** Each risk with the test or measurement that would show it.
10. **Next actions for the user.** The decisions above, any machine, media or credential only the user can supply, and what you will do when they say "go".

Keep the plan as short as these sections allow. Do not pad steps with work nobody asked for, and do not add abstractions for a single caller.

## 5. Deliver

- Without `--md`, give the plan in chat.
- With `--md`, write it under `docs/` with Write or Edit, add its line to the [index](../../../docs/README.md) and run `py -I tools/scripts/check_docs.py`. Open the file with "Status: proposal. Nothing is implemented." and the baseline commit. Update that line as steps land.
- When the user accepts recommendations, record each decision where the [documentation checklist](../../../docs/AGENTS.md) puts decisions, before implementation starts.
- End with the open decisions, the first step you would take, and what remains unchecked.

[Claude command](../../../.claude/skills/plan-work/SKILL.md)
