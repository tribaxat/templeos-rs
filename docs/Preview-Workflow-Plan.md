# Reducing delays before the Eve preview

This proposal uses the ten implementations already tracked under item 21 of
the [coordination policy](Coordination-Policy.md). Keep the existing sample,
independent reviews, required checks and [preview criteria](Agent-Desktop-Plan.md#eve-developer-preview-1).
Publishing the plan leaves scheduling and merge authority unchanged.

## Catch failures earlier

| ID | Proposed action |
|---|---|
| W1 | Before editing, the owner states what must remain true and what a failure looks like at each transition. For a typing test like #214, distinguish late output, a missed reset and a reply buffered at exit. |
| W2 | Reproduce the failure with a small regression test and a successful control. Test both sides of each relevant boundary before running the affected scenario. |
| W3 | The independent reviewer examines the full initial diff and batches all known blockers. The owner repairs them together and submits the delta for a fresh recheck. |
| W4 | If two successive repair rounds still leave blockers, the owner identifies the shared cause or explains why the failures are independent before another patch. Record the distinguishing test in the existing checkpoint. |
| W5 | Compare changed inputs with saved results. Reuse qualifying evidence under policy items 9 and 21. Record the changed input or failure that requires a repeat. |

## Reduce time spent waiting

| ID | Proposed action |
|---|---|
| W6 | At each scope change the coordinator compares actual edits and planned work with all active and parked [reservations](Commands.md#focused-checks), including generated bindings and SDK outputs. |
| W7 | For a shared file, document independent sections, unchanged shared artifacts and integration order before allowing parallel edits. Keep conflicting writers queued and retain reservations through merge or abandonment. |
| W8 | While prerequisites run, use the existing issue description to identify missing acceptance evidence and the next eligible action. Keep ownership with the assigned worker. |
| W9 | For each wait, identify the feature dependency, shared input, review or resource involved. Record the owner and the event that clears it. |
| W10 | On that event, recheck eligibility in the same coordinator pass. Give cleared parked owners priority and use remaining capacity for independent work. |

## Route to [#641](https://github.com/AMisljenovic/templeos-rs/issues/641)

Reconcile these paths with merged evidence before scheduling. Skip completed steps.

1. Resolve the #214 typing failure before resuming #365 validation. Integrate #376 after #365. Recheck #379 against both reservations at each merge.
2. Run #655 independently where inputs permit. Its terminal evidence can satisfy the preview portion of #386 while editor work remains open.
3. After #365, check task manager #378 and settings UI #380 separately. Settings also needs store #379. Check file manager #382 against #366, #383 and nested directory support #381.
4. Collect the merged proof for each checkpoint. On one continuous installation, exercise both live and installed profiles, the scripted build, fault and repair, nested source editing, terminal behavior, settings, fault inspection and ending a stuck task. Verify the saved file and setting after reboot. Preserve disk identity, logs, digests and screenshots. If identity is lost, repeat the affected chain before accepting #641.

## Evaluate the pilot

**W11.** Compare the policy sample with the preceding ten completed implementations
using the same definitions. Keep the item 21 report, including median repair
rounds, validation time and blocked time. Report missing observations and sample
sizes. Leave a comparison open when the baseline is unavailable.

| Measure | Proposed target |
|---|---|
| Initial focused reviews cleared without blocking findings | At least 8 of 10 |
| Mean repair rounds per completed issue | At most 1 |
| Full validation repeats without a qualifying reason | 0 |
| Waits caused solely by a demonstrably stale reservation | 0 |
| Median elapsed time from first implementation start to merge, including waits | 50% below baseline |

**W12.** After ten completions, examine missed targets alongside regressions
and differences in task scope. Propose changes to the coordinator policy and
worker briefs only for recurring gaps. If repeated repairs persist, propose an
automatic flag at W4 using the existing repair count. Keep all acceptance checks
even when the timing target is missed.
