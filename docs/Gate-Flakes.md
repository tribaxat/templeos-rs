# Gate flake register

A gate listed here has failed under concurrent VM load and passed alone. The rule that uses this table is the user decision of 2026-12-18 (decision 3 of the gate speed plan, step GT5, #735), named in [Fast path item 11](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below) and the [kernel-gates skill](../.agents/skills/templeos-kernel-gates/SKILL.md#the-flake-rule).

## The rule

1. A failing gate is rerun once, by itself, with no other VM running on the host. There are no automatic or silent retries, and no second rerun.
2. The rerun applies only to a failure that can depend on load or timing: a timeout, a missing frame, event or guest message, or the error a row below already names. A build, lint or host test failure, a failed comparison of output and any failure the gate reports the same way on every run is deterministic. It is fixed, never rerun into a pass.
3. A rerun pass counts only when the gate has a row here with an open issue and the owner records both run directories (the failed run under load and the passing run alone) in the pull request. A gate without a row gets one, with a new issue, in the same pull request before its pass counts. The reviewer checks the row and both directories.
4. The rerun failing too is a real failure. The owner then follows "When a gate fails" in the kernel-gates skill: it reruns the gate on clean `main` to tell a regression of the branch from an old failure.
5. A gate with an open row still needs a recorded pass for each change. Every rerun that uses a row updates its "last seen" date. A gate with three recorded reruns in one week gets priority for a fix.
6. Fixing the cause closes the issue, and the pull request that fixes it removes the row.

## Register

Each row names the gate, its issue, the symptom under load, the known or suspected cause, and the evidence a rerun pass must carry.

| Gate | Issue | Symptom under load | Cause | Evidence for a rerun pass | First seen | Last seen |
|---|---|---|---|---|---|---|
| `test_kernel_diff.py` | #733 | `No exit after 300 s`, partway through a program, not always the same one | One boot takes 253 to 260 s alone against its 300 s timeout (`tools/scripts/test_kernel_diff.py:30`), so other VMs push it over; the row ends when GT2 splits the boot | Both run directories, and the rerun alone finishes every program | 2026-12-14 | 2026-12-18 |
| `test_ad15_agent.py` | #738 | `FAIL first: missing: agent say @done stale` and `agent work unverified` | Not known; it passed alone in 387 s | Both run directories, and the rerun alone shows the `@done stale` message | 2026-12-17 | 2026-12-17 |
| `test_ad8_install.py` | #739 | `app install refused: image 1: manifest error -8`, then `FAIL setup: test ad8.manifest: fail` | Not known. An error code, not a timeout, so possibly a real race; #739 investigates it before it is treated as load only | Both run directories, the same error code and nothing else in the failed run, and the rerun alone installs the app | 2026-12-18 | 2026-12-18 |
| `test_ad11_windows.py` | #740 | `no final frame after 'proc 1: test windows.children pass'` | Not known; it passed alone in 224 s | Both run directories, and the rerun alone records the final frame | 2026-12-18 | 2026-12-18 |
| `test_ad17_local.py` | #521 | `sup runtime not restored` after the `ad17.timeout` row | A suspected race in the restore after the timeout step; whether load alone triggers it is not known | Both run directories, and the rerun alone passes the restore after `ad17.timeout` | 2026-12-12 | 2026-12-12 |
