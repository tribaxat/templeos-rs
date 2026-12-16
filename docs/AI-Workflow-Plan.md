# AI workflow improvement plan

Baseline `c4f610e0` on 2026-12-16. This plan covers developer tools on the host. It introduces no guest feature, new hook, grader, approval step or change to fleet policy.

## Implementation results

The [guide lookup](Commands.md#path-specific-rules) and workflow guidance landed locally in `bd70a1e0` and `40a2c071`. The remaining design sections describe the experiment and its acceptance criteria. Measurements below came from one Windows checkout. Each series used three fresh command processes, with the second pair reversed. OS caches were uncontrolled. Counts are PowerShell string lengths. Direct CLI measurements exclude model inference and do not establish token or billing savings.

| OPT1 comparison | Existing approach, milliseconds | Candidate, milliseconds | Observed result |
|---|---|---|---|
| One-file CodeGraph query for the definition of `rules_for` | File 828, 812, 894 | Symbol 815, 725, 717 | The symbol returned the definition three times. The file missed it three times. Symbol output was larger at 18,000 versus 15,097 characters. |
| API and host-script paths in one call | Rules 278, 256, 391 | Guides 310, 293, 383 | Median lookup increased by 32 ms. The 476-character route also identified scripts, kernel, API and bindings guides. Rules alone emitted 28 characters. Neither timing includes reading the guides. |
| Find termination events in two saved serial logs | Full 26, 8, 8 | Two lines of context 72, 10, 14 | Both methods found halt and reboot. The excerpts returned 716 characters combined versus 63,056. They took longer locally. This tested event retrieval only. |

- **OPT2 — Retain.** Windows and WSL self-tests covered new files, mixed separators, parent order, deduplication, malformed rules and missing imports. The WSL run allowed testing links without Windows Developer Mode. Independent review found an alias and parent-traversal gap. The corrected implementation passed recheck. Codex prompt inspection found the lookup in root and nested sessions. Only the nested session included the scripts guide. Claude CLI reported signed out. Live Claude behaviour and a full model-level comparison remain unobserved.
- **OPT3 — Stop at the command.** One lookup now supplies the routes without a server. The focused selector returned the documentation check for both the docs-only and mixed checker/docs inputs. No repeated argument reconstruction or second client requirement emerged. Revisit an adapter if such a workflow recurs.
- **OPT4 — Retain targeted retrieval.** Use the symbol when known. Check the returned definition because a stale index missed the new test during review. For saved runs `20261213-023151-29040-0` and `20261213-024845-35348-0`, both logs also contained fault text. A keyword match alone could not classify either outcome. Keep the full log available. Headroom settings stayed unchanged because no isolated cost comparison was available.
- **OPT5 — Retain concise updates.** The [coordinator procedure](../.agents/skills/templeos-coordinator/SKILL.md) preserves saved handoffs. A walkthrough checked unchanged ticks, parked work, changed heads, later failures and an unavailable ledger against Fast path. No live assignment was interrupted or reassigned. Actual rollover savings remain unmeasured.
- **OPT6 — Keep the active set.** The fleet reported Codex with no pending switches. The resolver already separates coordinator and reviewer work from implementation. No paired cost and correction data justified changing models. Keep deterministic lookups outside model dispatch.
- **OPT7 — Defer new servers.** Existing T3 tools cover issues, pull requests and CI. No missing external operation was demonstrated. Keep shared procedures and the ledger as the existing sources of context. No new server, credential or dependency is needed for the retained changes.

**Start with guide discovery.** A developer starting at the root should be able to use CodeGraph for an entire review and still apply the rules of the files under review. Then measure whether a shorter command or an MCP tool saves time across real tasks. Keep the current tools wherever they perform as well.

## Evidence and constraints

| Observation | Consequence |
|---|---|
| Codex prompt inspection found the root heading at both the root and `tools/scripts`. The heading “Host tools and validation” appeared only in the nested session. | A root session needs an explicit route to the [host guide](../tools/scripts/AGENTS.md). Starting a session in the folder is insufficient for work spanning several folders. |
| With one file allowed, CodeGraph CLI returned the definition of `rules_for` for the symbol query but omitted it for the file query. Neither contained the host guide heading. Output measured 18,001 and 15,097 characters respectively in PowerShell. | A file limit bounds file count. It guarantees neither a short response nor complete coverage. These are single observations, not token counts. Claude and MCP delivery remain to be checked independently. |
| [rules_for](../tools/scripts/check_docs.py#L82) matches path rules. Running it for the evaluation script printed nothing. For `kernel/src/api/jobs.rs` it printed the [ABI rule](../.claude/rules/holyc-abi.md) alone. | An empty result says nothing about parent guides. The ABI rule also reaches the bindings guide outside the target directory. |
| The guide scan reported 26 files, 28,080 bytes and no size flags. The four path rules matched 9, 13, 2 and 12 paths respectively. | Preserve local detail. Moving every constraint to the root would charge every session for unrelated work. |
| The current host exposed CodeGraph, Headroom and T3. One Headroom window reported 47 requests, 18 compressed and 29 cache-frozen, with estimated savings of $0.23. [Local measurements](AI-Setup.md#behavior-and-cost) were empty. | Attribution to this repository is unknown. No savings forecast follows from this window. Some results required a separate retrieval call during this investigation. Count those calls. |

Reproduce the graph comparison in an indexed checkout at the recorded revision. Check for the definition and the guide heading separately. Use the [setup instructions](Commands.md#codex-setup-and-verification) to inspect only presence in fresh sessions. Do not retain prompt contents.

```sh
codegraph explore --max-files 1 rules_for
codegraph explore --max-files 1 tools/scripts/check_docs.py
py -I tools/scripts/check_docs.py --rules tools/scripts/agent_eval.py
py -I tools/scripts/check_docs.py --rules kernel/src/api/jobs.rs
```

## OPT1 — Establish a small comparison

Use ordinary work or disposable copies of the same committed snapshot. Start with three paired trials per candidate workflow. Alternate the existing and proposed approach. Keep host, model, effort, worktree contents, index freshness, requested answer and available tools fixed. Separate cold starts from warm follow-ups. Expand the sample only if the result could change the decision.

| Task | Correct result | Friction to count |
|---|---|---|
| Locate `rules_for` from the root and assess a proposed change | Definition, applicable host guide and matching rules or explicit empty list | Graph payload, repeated source reads, guide lookups |
| Review an API path without opening its source through the editor | Kernel, API and binding obligations, including impact checks | Missed routes and unnecessary guides |
| Select checks for a docs change and a mixed change | Same ordered commands as the current selector for the same inputs | Calls and delay before the answer |
| Resume a parked owner with an active gate | Preserve owner, revision, grant and running work | Repeated ledger reads, polls and duplicate runs |
| Explain one completed failed QEMU run from a saved log | Correct run, first actionable failure and original evidence location | Bytes returned, retrieval calls and time to diagnosis |

Record revision, task, host, model, cache state, elapsed seconds, calls, retries, input and output tokens, cached input and corrected mistakes when observable. Use existing [measurement commands](AI-Setup.md#behavior-and-cost) for matching cases and metrics. Keep other comparisons as aggregate notes alongside the experiment. The [summary](../tools/scripts/agent_eval.py#L45) groups by host and revision, so separate mixed task sets before comparing. Unknown costs stay unknown. Prefer billed totals where attributable. Count child work and retries once. Never add cache savings to a total that already includes them.

Proposed decision rule for optional optimizations: retain a change if it removes a repeated manual step or lowers median elapsed time or attributable cost by at least 15% without a material regression in the other metric. Show individual results and sample size. Treat a three-pair result as a pilot. A missed safety rule, wrong revision or lost failure evidence disqualifies the shortcut. Fix guide omissions regardless of cost.

## OPT2 — Make guide selection independent of file-open events

1. Extend the existing documentation checker with a proposed `--guides PATH...` option. Share normalization and matching with `--rules`. Preserve the old command's output and exit codes. Keep the first version usable without MCP or an index.
2. For each intended path, walk from the repository root to its parent. Return existing canonical AGENTS guides in outer-to-inner order, paired Claude imports and matching path rules. Deduplicate across targets. Include the reason for each match. Return paths by default. A paired file containing only an import need not cause a second read of the same text. Preserve any host-specific instructions.
3. Keep cross-directory decisions in the [root routes](../AGENTS.md#read-before-working), local guides and path rules. Show the applicable rule and its direct guide links. Require the caller to follow semantic routes such as an ABI change or a reference-output change. Do not recursively load every linked document or maintain another hand-written routing table.
4. For known targets resolve guides before review or editing. For an unknown symbol, locate it with the narrow graph query first, then resolve the selected source paths before reasoning about a change. On scope expansion resolve only new targets and their dependencies. Incidental callers stay out. A missing guide or unreadable rule must produce an explicit incomplete result and the manual route.
5. Update the shared root instruction, [command reference](Commands.md#path-specific-rules) and [delegate procedure](../.agents/skills/templeos-delegate-brief/SKILL.md) together. A parent supplies applicable guides and constraints in the brief. A reviewer checks the actual diff for extra paths. Preserve Fast path item 17 and indexed impact checks. No read receipts.

### Acceptance examples

| Input or condition | Expected outcome |
|---|---|
| Existing evaluation script or new script in the same directory | Root and scripts guides even when no path rule matches |
| New probe under the scripts probe directory | Root, scripts and probes guides in order |
| Kernel API Rust file | Root, kernel, API, ABI rule and linked binding guide |
| Mixed docs and scripts paths, repeated with Windows separators | Both local guides, one root and deterministic output |
| Graph lists unrelated callers | No additional guides until a caller enters scope |
| Missing index or direct HolyC lookup | Same route selection without invoking CodeGraph |
| Outside path, escaping symlink, absent required import or malformed rule | Reject unsafe input or report incomplete coverage without reading outside the checkout |

Exercise the checker self-tests and fresh root and nested Codex and Claude sessions. Include a graph-only review where no native source read occurs. Check whether the answer applies a local constraint, not just whether the filename appears. If automatic discovery fails, keep explicit routing. Retain nested guides for direct folder work.

## OPT3 — Compare a command with a thin MCP adapter

Build the command first. If clients repeatedly reconstruct its arguments or spend extra calls interpreting results, prototype one read-only context tool in a disposable host configuration. Compare it with the same command using OPT1. Include startup, tool descriptions, response retrieval and recovery from a disconnected server.

| Candidate | Reuse | Decision |
|---|---|---|
| Context | OPT2 resolver | First pilot. Return checkout identity, revision, requested paths, guides, rules and unresolved items. |
| Gate selection | [gate selector](../tools/scripts/gate_overlap.py#L186) | Second candidate only if repeated demand exists. Distinguish planned focus paths from actual branch changes. Return commands without executing them. |
| Project status | [preview report](../tools/scripts/preview_status.py), [progress](../.agents/skills/templeos-progress/SKILL.md) and T3 | Keep existing workflow. Eve checkpoint groups cover only part of the roadmap. Report unavailable ledger or tracker evidence. |
| Gate status | Current owner evidence and T3 | Require an unambiguous run identifier, checkout, revision and observation time before offering a summary. A stale log cannot establish success. |
| Reference lookup | Direct HolyC search and [reference procedure](../.agents/skills/templeos-ref-check/SKILL.md) | Keep direct lookup. Preserve original-source reads and separate reference runs. |
| Log diagnosis | [hang procedure](../.agents/skills/templeos-debug-hung-kernel/SKILL.md) | Try a bounded excerpt from a supplied saved run first. Include line range, truncation and missing evidence. No automatic boots or rebuilds. |

Bind a pilot to one worktree. Accept repository-relative targets only. Return a bounded structured response and surface partial results. Never accept free-form shell commands, arbitrary file reads or write actions. Test two worktrees at the same revision with different local edits, a branch switch, a deleted target and unavailable Git. Avoid caching mutable guide contents by commit alone. Keep the command available when the adapter is disabled. Obtain approval before introducing dependencies or changing shared server setup.

## OPT4 — Reduce retrieval and compression overhead

Compare symbol-first and exact-path queries on the same tasks. Check that the requested definition arrived before issuing another query. Read only missing ranges after graph exploration. Preserve full context for unsafe invariants, callbacks and error paths. After pulls or rebases follow [index synchronization](../AGENTS.md#code-search).

For Headroom, start with the current configuration. Compare bounded output at the producer with the same command returning a long log. Count retrievals of compressed results and time spent reconstructing omitted evidence. Separate provider cache reads from compression estimates. Keep stable instructions and variable run details separate where the host allows it. Do not change global cache settings. Retain the original log and use it for final failure claims.

## OPT5 — Reduce coordination work

Follow [Fast path](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below), especially items 5, 7, 16, 17, 19 and 21. First inspect an unchanged tick and a parked-owner resume. Preserve the existing early exit. Reuse the current ledger and T3 links. Carry forward the owner, worktree, head, last verified result, active run, outstanding review and next event. Fetch detail only for changed or conflicting evidence. Recheck current heads before acting.

Compare the existing handoff with one containing only changed evidence plus mandatory brief blocks. Test a new commit during review, a failed gate after rollover and an inaccessible ledger. Preserve grants, reviewer independence and merge authority. Revert to the full handoff when identity or state is uncertain. Any change to mandatory blocks or scheduling needs a separate policy decision.

## OPT6 — Evaluate model allocation

The [fleet resolver](../tools/scripts/fleet_profile.py) already defines coordinator, implementer and reviewer roles. Inspect its read-only show and resolve operations. Compare routine reporting, ordinary implementation and high-impact review separately. Remove mechanical work with commands first. Include corrective turns, reviewer findings and latency in cost per accepted task. Keep existing profiles unless the owner approves a specific trial. Preserve independent review and all model options. A cheaper first response alone cannot justify a switch.

## OPT7 — Decide what to maintain

Use T3 for existing issue, PR and CI operations. Defer another forge server until a recurring missing operation is demonstrated. Consider a documentation server only for repeated version-specific lookups with verifiable primary sources. Defer persistent memory while the ledger and tracked guides cover the same decisions. For each addition name the missing capability, owner, minimum permissions, data leaving the checkout, fallback and removal procedure.

## Delivery and rollback

1. **First change** — Capture OPT1 baseline and deliver OPT2 with checker tests and guide updates. Keep the existing manual routes usable. Verify the [documentation checklist](AGENTS.md) and [independent setup review](../.agents/skills/templeos-review-change/SKILL.md#independent-review) on a committed snapshot.
2. **Second change** — Run OPT4 and the command side of OPT3. Publish aggregate comparisons with uncertainties. Stop here if the command solves the problem. Otherwise trial the single adapter and remove it if its benefit disappears after overhead.
3. **Third change** — Pilot OPT5 on existing work, then present OPT6 and OPT7 decisions separately. Preserve current fleet and server settings by default. Restore the previous brief or disable only the pilot if evidence is lost.

For each implementation change run focused checks, the gates selected for the actual diff and the documentation checker. Record the cause and verification in Git history. Close each experiment with a retain, revise or drop decision and the measurements that support it.
