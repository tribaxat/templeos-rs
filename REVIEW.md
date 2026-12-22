# Review rules

Review-only rules for `/code-review`. Project rules live in [AGENTS.md](AGENTS.md) and the folder guides it routes to. Read the guides that `py -I tools/scripts/check_docs.py --guides PATH...` lists for the changed paths before judging them.

## What a failure looks like here

- A changed byte layout, calling convention or generated wrapper at the HolyC boundary ([API rules](kernel/src/api/AGENTS.md), [binding rules](hcbindgen/AGENTS.md)).
- A Rust owner held across a HolyC throw or callback, or HolyC memory and pointers trusted without checks.
- An `unsafe` block without a `// SAFETY:` invariant, or one larger than the operation needs.
- `unwrap` or `expect` on disk, firmware, hardware or HolyC input in the kernel or `klib`.
- A hand edit of `klib/src/hc.rs` or `kernel/src/exports.rs`, or of any file under `extracted/`.
- Ported behaviour that differs from the original in `extracted/TempleOS/` without a cited source line or a `tos_ref.py` check.
- A timeout or timing bound raised so a test passes under TCG.
- A new dependency outside the approved scopes in decision 2 of [AGENTS.md](AGENTS.md).
- A new document, skill or command missing from `docs/README.md`, the skill tables or `docs/Commands.md`.

## Evidence

Each finding cites `path:line` from the diff or the code it calls, and says what input or state produces the wrong result. Report at most five nits.

## Skip

`docs/evidence/`, `docs/screenshots/`, generated files and `Cargo.lock`, unless the change edits them by hand.

Missing `SAFETY` comments and formatting in `tools/fixtures/ad24/eve/main.rs`. The guest agent wrote it, and it is kept byte for byte as evidence.
