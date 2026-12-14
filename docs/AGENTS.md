# Documentation maintenance

In the table, "root guide" means the shared [AGENTS.md](../AGENTS.md). Apply the checklist even when the implementation lives outside this directory.

An iteration is one completed unit of work: a feature, a fix, a refactor, a research pass. **An iteration is not finished until this check is done.** Before reporting the work as done, go through the table and update every file whose trigger applies, in the same change as the code.

| If this iteration... | Update |
|---|---|
| Learned something from the original source that the findings lack or get wrong | The matching file in `docs/reverse-engineering/` |
| Read a file listed under "Files not read in full" | Remove it from that list in `docs/reverse-engineering/README.md` |
| Completed, added, split or dropped a task | Tick or edit it in `docs/Implementation-Plan.md` |
| Finished a phase, changed its scope, or changed a "done when" condition | `docs/RustPort-Plan.md` |
| Made or changed a design decision | Section 10 of `docs/RustPort-Plan.md`. "Decisions already made" in the root guide only for a decision of the user that binds every area, or a new row of its table |
| Added, moved or removed a crate, directory, module or tool | The contents list or "Modules" in `README.md`. "Layout" in the root guide only for a top-level directory or a rule about one |
| Added or changed a build, test or run command | `docs/Commands.md` |
| Changed project status (toolchain installed, first code, phase reached) | "Status" at the top of the root guide |
| Introduced a convention others must follow, or found a rule in the root guide to be wrong | The affected local guide, or the root guide for shared rules |
| Took a screenshot that shows the UI (a new screen, window, app or visible change) | Add it to `docs/screenshots/` with `py -I tools/scripts/shots.py add AREA IMAGE...`. Keep the `YYYY-MM-DD-HHMMSS` filename prefix and the gallery in newest-first order. |
| Patched a HolyC file | Section 5.6 of `docs/RustPort-Plan.md` |
| Changed a file format or the HolyC boundary | `docs/reverse-engineering/01-ISO-and-file-formats.md` or `04-Compiler.md` |
| Added, renamed or removed a document or a project skill | Its line in `docs/README.md`, or its paired links in both root skill tables |

- `py -I tools/scripts/check_docs.py` must pass before a pull request merges: every document is linked from `docs/README.md`, every project skill from the root guide, and every path a guide names exists. The merge hook runs it on the head of the pull request and refuses the merge when it fails.
- If no trigger applies, change nothing. Do not edit docs just to show activity.
- Keep the root guide small and rarely changed: every session loads it, and loads it again each time it changes. Detail belongs in `docs/` and `README.md`; a pull request edits the root guide only for a trigger above that names it.
- In the final report of each iteration, state which docs were updated, or that none needed it.
- Docs describe the current state, not the history. Replace outdated text; record AI setup causes and verification in Git commit messages.
- Write docs in plain, complete sentences.
- `AGENTS.md`, `README.md` and `docs/` are tracked. Edit them in the task's own checkout and include relevant changes in its commit. Older checkouts may still have local-only copies and `.git/info/exclude` entries; preserve those copies when bringing the tracked documentation in. `.github/README.md` is the public project overview. Reference sources and VM images remain local to the main checkout. Local memory notes describing guides and plans as untracked predate their publication; these rules take precedence.
- Plan items carry stable prefixed IDs (G1, D3, F6). When the user names a bare number, quote back the item meant before starting work.
- When the user asks for a plan or report "as md", write it as a file in `docs/`.

For new local guides or changes to skill discovery follow [guide maintenance](../.agents/skills/templeos-guide-maintenance/SKILL.md).

[Claude import](CLAUDE.md)
