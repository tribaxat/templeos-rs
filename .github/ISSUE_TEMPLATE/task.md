---
name: Task
about: Planned work with an outcome that a test or a user can observe
title: "[ID] "
---

<!-- Plain, short sentences. The rules for each section are in .agents/skills/templeos-issues/SKILL.md, step 2.
Leave out credentials, personal details and absolute paths of a machine. -->

## Outcome

<!-- One sentence: what a user or a test sees when this is done. -->

## Current state

<!-- What exists today and where, as path:line. What is missing. Say "unchecked" for anything not verified. -->

## Scope

<!-- What changes: files, interface, kernel image, host SDK, AD17 volume, generated bindings. -->

## Steps

<!-- Numbered and in order. Each step leaves the tree working and names the check that proves it.
Split the issue if a step could merge on its own and take more than a day. -->

1.

## Out of scope

<!-- What a reader might expect and will not get, with the issue that covers it. -->

## Edge cases

<!-- The invariant first. Then one line per case: Given state, when event, then observable result.
Consider interruption, stale input, boundary values and the reverse operation. -->

## Acceptance

<!-- Numbered. Each item names a command or scenario and the evidence that passes it.
Include one control that fails without the change. -->

1.

## Dependencies

- Blocked by:
- Blocks:
- Decisions needed from the user:

## Overlap and review

<!-- Expected paths and the output of: py -I tools/scripts/gate_overlap.py --plan PATH ...
What the reviewer checks first, and whether a security review is due (unsafe code, a parser, the JIT). -->
