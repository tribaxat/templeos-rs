# TempleOS Rust port

## What this project is

Rust replaces the BIOS platform, kernel and compiler of 64-bit TempleOS 5.03 on x86-64 UEFI. Preserve the original environment separately from the agent-first modern desktop and UNIX-style tools.

Status: phases 0 to 7 and 9 to 11 are done. Phase 12's native builds, packaging, recovery and application repair are implemented. Phase 13 integration is underway in QEMU. Physical validation follows Phase 14 QEMU acceptance (D31). See [implementation evidence](docs/Implementation-Plan.md) and the [Eve preview checkpoints](docs/Agent-Desktop-Plan.md#eve-developer-preview-1).

## Read before working

Start at the [documentation index](docs/README.md). Read the [decisions](docs/Decision-Index.md), design and [commands](docs/Commands.md) for the area. Use [Layout](docs/Layout.md) for paths. Load only relevant documents.

Before editing or reviewing, read every applicable local guide, including parents, even from a root session. Follow these routes across directories too.

Apply matching [.claude/rules](.claude/rules/) for intended paths, including reviews through CodeGraph. If automatic loading is uncertain, run `py -I tools/scripts/check_docs.py --rules PATH...` from the root and read the listed files. Incidental search hits do not count. Keep global constraints even without a match.

- [Compiler](holyc/CLAUDE.md), [kernel library](klib/CLAUDE.md), [reference probes](tools/scripts/probes/CLAUDE.md).
- [Kernel](kernel/CLAUDE.md), [HolyC API](kernel/src/api/CLAUDE.md), [bindings](hcbindgen/CLAUDE.md), [HolyC patches](patches/CLAUDE.md).
- [Guest apps](tools/apps/CLAUDE.md), [host scripts](tools/scripts/CLAUDE.md), [documentation](docs/CLAUDE.md).
- For apps, SDKs, packages and images read [Distribution](docs/Distribution.md) and [its commands](docs/Commands.md#distributions-and-the-host-sdk). Edit source, never generated kits.

## Layout

- Never modify `TempleOS_v5-03.ISO`. `extracted/TempleOS/` (the original HolyC source) is a read-only reference; regenerate it with `py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS`.
- Leave the unrelated third-party clone `tools/ree/` untouched.
- `tls/` and `wasirt/` are never dependencies of `kernel`.
- Keep the base OS in one workspace. Build new external apps from the exported SDK. Keep the pinned AD17 compiler volume separate.
- `kernel` and `select` build only with `-p <crate> --target x86_64-unknown-uefi`; they are not default workspace members.
- Never edit `klib/src/hc.rs` or `kernel/src/exports.rs`. Regenerate only with `sh tools/scripts/gen.sh`. Direct redirection can empty a build input.

## Decisions already made

Keep the user's decisions unless asked to revisit them. See section 10 of the [port plan](docs/RustPort-Plan.md) for rationale and reviewable implementation choices, and the [desktop plan](docs/Agent-Desktop-Plan.md) for the modern roadmap. Original decision numbers remain stable.

1. Compatibility keeps Adam, Apps and Demo in HolyC. Compile Adam at boot and apps and demos on load. Preserve ring 0, identity mapping, cooperative scheduling and no networking.
2. Ask before adding dependencies outside approved firmware and CPU plumbing (`uefi`, `x86_64`), TLS (D17), drawing and fonts (D18), slot hashes (D21), guest linker and interpreter (D24–25). Respect their approved scopes. Write drivers and compiler in-house.
3. Use SSE2. Last-bit differences from x87 are allowed.
4. Scale 640x480 in 16 colours onto GOP for compatibility. Modern uses separate high-resolution full-colour graphics and text.
5. The first release target was the original desktop under UEFI in QEMU.
6. Port Print to Rust in klib.
7. Phase 2 includes HolyC-visible symbols and metadata.
8. It also includes register variables and speed steps.
9. Run JIT tests only on Windows.
10. Extend host assistance into guest-native agents and workspace tools. Allow remote inference and disclosed remote builds initially. Require local application compilation later.
11. Choose modern tools and desktop languages by working prototype. KDE and Omarchy inspire workflows only.
12. Modern includes networking and protected processes. Isolate unrestricted HolyC in its compatibility boot profile pending explicit isolation design.
13. Modern apps use Rust no_std + alloc and static PIE ELF on x86_64-unknown-none (D15).
14. Phase 9 follows 7. Complete Phase 14 in QEMU before Phase 8 physical validation. Claim QEMU support only until hardware passes its own validation (D16, D31).
15. Resolve original undefined behaviour only through the [minimal patch rules](patches/CLAUDE.md) (I44).
16. Require QEMU build opt-in and matching models for phase 7 drivers and experimental runners.

## Rules

### Source of truth

Read each original in `extracted/TempleOS/` before porting it. Source wins over summaries. Correct conflicting docs. Cite paths like `Kernel/KMain.HC:216` in docs and commits. For uncertain behaviour use `tos_ref.py run` or say it is unchecked. First reproduce visual problems, demo failures and HolyC review findings with ref-check. Modern features follow their specifications and acceptance tests.

### The HolyC boundary

Read the [ABI and callback rules](kernel/src/api/CLAUDE.md) and [binding rules](hcbindgen/CLAUDE.md) before any boundary change. Preserve byte layouts and generated wrappers. Never keep unprotected Rust owners across throws or callbacks. Treat HolyC memory and pointers as untrusted. Original Adam, Apps and Demo changes require the [patch rules](patches/CLAUDE.md).

### Rust

Use no_std in kernel and support host std builds and tests in the compiler. Keep unsafe small with safe interfaces where possible and a `// SAFETY:` invariant on each unsafe block. Validate disk, firmware, hardware and HolyC inputs. Return errors without unwrap or expect. Centralize hardware access per device class. Declare global_asm! labels used by Rust externs `.global` for release linking. Avoid speculative code and abstractions without a second user.

### Testing

Host-test hardware-independent logic. Compare compiler output with the reference machine and RedSea and .Z with `tools/scripts/redsea_extract.py`. Bound recursion and cycle tests. Stop hung tests.

Before editing, state the invariant, transitions and failure cases, and test them. Start with `py -I tools/scripts/gate_overlap.py --focus path` and the affected scenario. Run `py -I tools/scripts/gate_overlap.py --gates` commands once on stable inputs. Kernel changes require all three [kernel checks](kernel/CLAUDE.md) even after smoke tests. Follow kernel-gates for failures and rebases. Never relax timing to pass TCG.

### Documentation

Apply the [documentation checklist](docs/CLAUDE.md) before reporting every iteration, including research. Update affected docs in the same change and report which changed or why none did. Keep root guides small. Record UI screenshots with `py -I tools/scripts/shots.py add AREA IMAGE...`.
- Plan items carry stable prefixed IDs (G1, D3, F6). When the user names a bare number, quote back the item meant before starting work.
- When the user asks for a plan or report "as md", write it as a file in `docs/`.

### Shell

Use Write/Edit for docs, config and text containing backslashes. The hook rejects backslashes in Bash heredocs, sed -i and -c snippets. Run scripts with `py -I file.py`. Preserve LF, including Python `newline="\n"`. Use `git commit -F <file>` for multiline PowerShell commits. Inspect hidden HolyC control bytes with xxd or od -c.

### Code search

Skip CodeGraph without `.codegraph/`. Leave indexing to the user. In indexed checkouts run `codegraph sync .` after pulls or rebases. Search HolyC directly. Skip exploration for documentation, scheduling and rollover unless you need to understand code.

For Rust and Python lookup or analysis, use CodeGraph before grep or file reads. Start with the exact path or symbol and `maxFiles: 1` (CLI `codegraph explore --max-files 1 <path>`). Start subsystem questions with 2–3 files. Widen for unresolved callers, dependencies or architecture questions. The limit caps source files, and other paths can still appear.

A search hit alone does not expand the task. Read applicable local and parent guides when you need to understand, review or edit that subsystem. Always follow cross-directory rules and required impact checks.

### Git and shipping

Fetch and branch from origin/main. Never work on main. Rebase before PRs and long gates. Check overlap and serialize intersecting gated changes per kernel-gates. After rebase inspect both implementation and port plans for union-merge duplicates. Stage only task files. For excluded docs use git add -u for changes and -f for additions.

Read red CI before merging. Fix regressions and file and link issues for unrelated failures. Local gates decide readiness. Ship only when asked, following ship for exact-head merge and cleanup. End reports with branch, commits, PR, merge state and remaining user actions.

### Definition of done

Before reporting work as done, in this order:

1. Run focused checks. Coordinated work is reviewed here, before long gates ([item 21](docs/Coordination-Policy.md)). Then run applicable gates, including `cargo fmt` and both `cargo clippy` lines for Rust changes. For AI configuration alone validate configuration and hooks. Long gates run in the background while the next steps proceed.
2. `code-review` on the diff; fix findings after verifying HolyC claims on the reference machine.
3. `security-review` when `unsafe` code, a parser of disk or firmware data, or the JIT changed.
4. `simplify`, then `ponytail:ponytail-audit` at the end of a phase or a large change.
5. The "Documentation" check, with `py -I tools/scripts/check_docs.py`.

Report checks run and skipped, including untested boots.

### Parallel work and delegation

Use separate worktrees for concurrent builds with different fault or trace settings. Limit delegation to two concurrent tasks with disjoint ownership. The parent owns shared files and reference outputs. Use delegate-brief, repeat applicable rules and inspect landed files after failures. Run long checks alongside docs and review.

### Safety of the working machine

- Never write to a physical disk, partition or the host's EFI partition. All disk and boot testing happens in QEMU against image files.
- Ask before installing toolchains or system software.

## Skills to use

See [usage](docs/Commands.md#agent-commands) and [Codex equivalents](AGENTS.md).

| Area | Claude skills |
|---|---|
| Status | [/progress](.claude/skills/progress/SKILL.md), [/fleet](.claude/skills/fleet/SKILL.md), [/blockers](.claude/skills/blockers/SKILL.md), [/next](.claude/skills/next/SKILL.md) |
| Delivery | [/investigate](.claude/skills/investigate/SKILL.md), [/implement](.claude/skills/implement/SKILL.md), [/ship](.claude/skills/ship/SKILL.md), [/review-change](.claude/skills/review-change/SKILL.md), [/issues](.claude/skills/issues/SKILL.md) |
| Project | [/roadmap-audit](.claude/skills/roadmap-audit/SKILL.md), [/agent-doctor](.claude/skills/agent-doctor/SKILL.md), [/cleanup](.claude/skills/cleanup/SKILL.md), [/screenshots](.claude/skills/screenshots/SKILL.md) |
| Support | [/kernel-gates](.claude/skills/kernel-gates/SKILL.md), [/debug-hung-kernel](.claude/skills/debug-hung-kernel/SKILL.md), [/ref-check](.claude/skills/ref-check/SKILL.md), [/delegate-brief](.claude/skills/delegate-brief/SKILL.md), [/coordinator](.claude/skills/coordinator/SKILL.md), [/guide-maintenance](.claude/skills/guide-maintenance/SKILL.md) |

Use `caveman:lean-build` for phase work, `caveman:surgical-patch` for small fixes, `Explore` for original source location and `caveman:caveman-commit` for commits. Rebuild before sampling hangs. For coordinated work follow the [policy](docs/Coordination-Policy.md).

## Commands

See [Commands](docs/Commands.md) before new gates and [host setup](tools/scripts/CLAUDE.md) for worktrees.
