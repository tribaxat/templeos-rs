# Gate flake register

A gate listed here has failed under concurrent VM load and passed alone. The rule is the user decision of 2026-12-18 (decision 3 of the gate speed plan, step GT5, #735), named in [Fast path item 11](Coordination-Policy.md#fast-path-user-decision-2026-12-08-overrides-everything-below) and the [kernel-gates skill](../.agents/skills/templeos-kernel-gates/SKILL.md#the-flake-rule). Rule 2 clarifies that decision, confirmed by the user 2026-12-18. The rule covers a rerun after a failure, not after a rebase, which Fast path item 9 governs.

## The rule

1. A failing gate is rerun once, by itself, with no other VM running on the host. There are no automatic or silent retries, and no second rerun.
2. The rerun applies only to a failure that can depend on load or timing: a timeout, a missing frame, event or guest message, or the error a row below already names. A build, lint or host test failure is deterministic, and so is a failed comparison of output. It is fixed, never rerun into a pass.
3. A rerun pass counts only when all of these hold:
   - The gate has a row here with an open issue. A gate without a row gets one, with a new issue, in the same pull request.
   - The pull request, or the owner report that uses the rerun, links the row and records both run directories: the failed run under load and the passing run alone.
   - It also records the QEMU processes running on the host when the rerun started, or the lane holders, to show that no other VM ran.
   - The reviewer reads the failed run's log and confirms that its symptom matches the row exactly. A symptom that matches no row exactly is a real failure.
   - Any further evidence the row asks for, such as a log excerpt, is in the pull request.
4. A deterministic failure, or a failed rerun, is a real failure. The owner then follows "When a gate fails" in the kernel-gates skill: it reruns the gate on clean `main` to tell a regression of the branch from an old failure.
5. A gate with an open row still needs a recorded pass for each change. Every rerun that uses a row updates its "last seen" date. A gate with three recorded reruns in one week gets priority for a fix.
6. Fixing the cause closes the issue, and the pull request that fixes it removes the row.
7. Typing failures of `test_kernel.py` follow "An intermittent typing failure" in the kernel-gates skill, not this rule.

## Register

Each row names the gate, its issue, the symptom under load, the known or suspected cause, and the evidence a rerun pass must carry.

| Gate | Issue | Symptom under load | Cause | Evidence for a rerun pass | First seen | Last seen |
|---|---|---|---|---|---|---|
| `test_gui27_tasks.py` | #810 | `keys: QEMU ended or the deadline passed before 'proc 4: spin spinning' was seen` | Not known; it passed alone | Both run directories, and the rerun alone passes | 2026-12-22 | 2026-12-22 |
| `test_gui36_log.py` | #811 | `AssertionError` on `shell launch {name}` / `proc 1: launch {name}` in `check` | Not known; it passed alone | Both run directories, and the rerun alone passes | 2026-12-22 | 2026-12-22 |
| `test_gui31_files.py` | #812 | `FileNotFoundError` for `Modern\Files\proof.txt` in the distribution boot | Not known; it passed alone | Both run directories, and the rerun alone passes | 2026-12-22 | 2026-12-22 |
| `test_gui31_files.py` | #846 | In the `1280x800 first` boot: `nvme: I/O opcode 0x0 cid 0: no completion in 10000 ms; waiting once more`, `nvme: flush: command timed out`, `drive read-only for this boot`, then `missing: 'files list /A '` | Not known. Host disk contention is suspected, unchecked | Both run directories, the QEMU process list at the rerun, the symptom's lines in the failed run's log, and the rerun alone passes without them. For the first case (#843) retention deleted the failed run directories; the kept gate log shows the lines for that one boot | 2026-12-22 | 2026-12-22 |
| `test_ad12_terminal.py` | #813 | `FAILED [1280x800 scale 1]: 'proc 9: paste 7' missing or out of order` | Not known; it passed alone | Both run directories, and the rerun alone passes | 2026-12-22 | 2026-12-22 |
| `test_ad15_agent.py` | #738 | `FAIL first: missing: agent say @done stale` and `agent work unverified` | Not known; it passed alone in 387 s | Both run directories, and the rerun alone shows the `@done stale` message | 2026-12-17 | 2026-12-17 |
| `test_ad8_install.py` | #739 | `app install refused: image 1: manifest error -8`, then `FAIL setup: test ad8.manifest: fail` | Not known. An error code, not a timeout, so possibly a real race; #739 investigates it before it is treated as load only | Both run directories, the same error code and nothing else in the failed run, and the rerun alone installs the app. Because #739 may be a real race, the pull request also quotes the failed run's log lines around the error | 2026-12-18 | 2026-12-18 |
| `test_ad11_windows.py` | #740 | `no final frame after 'proc 1: test windows.children pass'` | Not known; it passed alone in 224 s | Both run directories, and the rerun alone records the final frame | 2026-12-18 | 2026-12-18 |
| `test_ad12_editor.py` | #756 | `FAILED [1280x800 scale 1]: the log has 'draw failed'`, with `proc 3: draw failed -8` between two `win 22 ... size` resize lines | Suspected race in #756: the editor draws at the width it last read while the host shrinks the window, and `window_draw` refuses a rectangle outside the content with `E_INVAL` | Both run directories; the failed run's `draw failed -8` lies between resize lines, and the rerun alone has no `draw failed` | 2026-12-19 | 2026-12-19 |
| `test_kernel.py --smoke` | #770 | `FAILED [WHPX smoke]: 'tick: (\d+) jiffies in 100 ms' must give 99 to 101`, with `tick: 98 jiffies in 100 ms` and every other smoke line passing | Suspected lost timer ticks: QEMU's emulated timer loses ticks on a Windows host (`tools/scripts/test_kernel.py:123-126`), and the WHPX window is 99 to 101. The failing build (#760) ran none of its new code. Concurrent load was not recorded | Both run directories, the QEMU process list at the rerun, a tick count of 97 or 98 and no other failed line in the failed run, and the rerun alone in the window | 2026-12-19 | 2026-12-19 |
| `test_gui28_settings.py` | #772 | `wrong panel clock at -224: MASK` in the `input-recover` case, with every log oracle and the guest's screen hash passing | Not known. Only the host's mask of the clock's hour digits differed (`check_clock`); the failing build (#760) ran none of its new code. Rule 2 treats a failed comparison as deterministic, so a repeat needs #772 investigated | Both run directories, the QEMU process list at the rerun, the failed case and mask, and the rerun alone passing every case | 2026-12-19 | 2026-12-19 |
| `test_ad17_local.py` | #521 | `sup runtime not restored` after the `ad17.timeout` row | A suspected race in the restore after the timeout step; whether load alone triggers it is not known | Both run directories, and the rerun alone passes the restore after `ad17.timeout` | 2026-12-12 | 2026-12-12 |
| `test_ad15_agent.py` | #815 | `FAIL first: stall: Agent.CFG was not restored after each session that changed it`, `FAIL first: session Fix is missing` and further sessions of the `first` boot missing | Not known. The `first` boot stalled in the hook sessions under concurrent VM load. The serial log of the failed boot was not found | Both run directories, the QEMU process list at the rerun, the failed run's serial log, and the rerun alone completes every session | 2026-12-22 | 2026-12-22 |
