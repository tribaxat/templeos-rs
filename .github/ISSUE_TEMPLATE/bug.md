---
name: Bug or failing gate
about: A fault, a wrong result, or a gate that fails or fails sometimes
title: ""
---

<!-- Keep the run directory before anything else: copy it out of target/runs, which is pruned. -->

## What happened

<!-- The exact command, the commit, and the decisive log lines verbatim. For a kernel fault include
the whole register dump with rsp and cr2. -->

## What should happen

## Evidence

- Run directory (kept at):
- Commit, and whether the tree was clean:
- Accelerator (WHPX or TCG), display size, and other VMs running:
- How often it failed out of how many runs, and the result on clean `main`:

## What is known about the cause

<!-- Separate what was observed from what is suspected. An intermittent kernel fault is a bug, not a
flake: docs/Gate-Flakes.md covers only failures that depend on load or timing. -->

## Acceptance

<!-- The cause named, the fix, and a check that fails without the fix. -->

1.

## Dependencies

- Blocks:
