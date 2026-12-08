# G8 baseline preparation

Preparation for [issue #13](https://github.com/AMisljenovic/templeos-rs/issues/13), inspected 2026-12-08. **This preparation ran no VM and claims no execution result.** The later [2026-12-08 baseline](G8-Baseline-Results.md) records actual execution after #32/#15 integration, failures and remaining acceptance. This document preserves the original inventory and historical dependency checkpoint, not G8 completion.

Execution note: the old #32 hold and runner descriptions below describe the preparation revision. The merged isolation contract was subsequently used in a private worktree. While sharing two VM lanes, never run the reference CLI shown below: it starts all seven chunks concurrently. The baseline instead invokes unchanged `chunks()`/`with_shots()` and `tos_ref.run` sequentially through a task-local driver.

## Provenance and dependency checkpoint

- Inspected current `origin/main` and preparation base: `782c9b4f57649d56617213d4317bc578f2609f56`.
- Runner contracts: [tos_suite.py](../tools/scripts/tos_suite.py), [test_kernel_suite.py](../tools/scripts/test_kernel_suite.py), [run_kernel.py](../tools/scripts/run_kernel.py), and [tos_ref.py](../tools/scripts/tos_ref.py) at that revision.
- Original source read from `C:/Projects/TempleOS/extracted/TempleOS`; never modified. `Misc/OSTestSuite.HC` SHA-256: `7c781dd70b859572deb09764735dd4bf8a2acc5f95eb685e75cc16f61f6bf7e4`. Source line numbers below use LF-delimited lines, retaining original control bytes.
- Governing acceptance: [Track G](Track-G-Tools.md), [I31](RustPort-Plan.md), and issue #13. Existing plans and shared tooling remain unchanged by this preparation.
- **Dependency-wait:** #32 owns isolation/shared harness work and VM validation. Resume in this same thread/worktree only after its required outcome is validated and merged. Fetch/update the base, read the merged isolation contract, rerun the inventory check, and adapt the commands/output locations below to that contract before any VM execution. Do not use another checkout's uncommitted scripts, active images, or logs as baseline evidence.
- Smallest compatible choice: one focused document, existing chunking and screenshot mechanism, no new dependency or runner. Reuse chunk 5 for the eight assembly programs; only add focused reruns if coverage or screenshots are missing. This avoids overlapping #32's ownership.

## Historical evidence, not current results

[OSTestSuite-Reference.md](OSTestSuite-Reference.md) reports a 2026-12-06 original-machine run: 170 entries completed and Titanium stalled, QEMU 11.1.0, WHPX, 1024 MiB, one core, 2400-second chunk limit. It reports a 2026-12-07 Rust run with 121/171 ran or skipped. [Phase-5-Remaining.md](Phase-5-Remaining.md) separately reports a later/pre-fix full run with 110/171 and subsequent fixes that were not fully rerun. Neither Rust total is a fresh baseline or a strict I31 pass total. The older Rust table includes throws in entries marked ran and says Titanium completed.

These documents also report intermittent terminal stalls, q35 TCG timing failures and a 256 MiB failure. Preserve their historical attribution; new failures require exact fresh logs and clean-main comparison before calling them regressions. No historical screenshots were reviewed for this preparation.

## Classification contract

The suite has no assertions. `TS` announces an entry and advances a zero-based counter (`Misc/OSTestSuite.HC:4-18`); `TSFile` and `TSFileChar` start a user task and close it with `DeathWait` (:21-38). An entry being announced or a window appearing is not proof that the demo succeeded.

| Final classification | Required evidence |
|---|---|
| Ran, accepted under I31 | Entry reached its end, with no stall, fault, unexpected throw, unbound function or compile error; inspect logs **and** screen. Keep raw runner outcome separately. |
| Skipped on one core | Entry marker reached and original `mp_cnt>1` branch not taken with verified one-core configuration. Only IDs 29, 30, 31, 32, 33 and 162 qualify. |
| Failure: stalled / fault / panic / compile / throw / unbound | Preserve first diagnostic, last marker, configured timeout and screenshot; a subsequent marker does not erase a failure. |
| Not reached / incomplete evidence | No start marker, boot failure, truncated run, missing artifacts or missing completion evidence. It is neither a pass nor evidence that this particular demo failed. Schedule a focused rerun after retaining the original attempt. |
| Conditional body not exercised | A non-CPU guard was false. Record the guard and actual guest state; do not relabel as one-core skip or imply the demo body ran. Resolve fixture coverage before claiming full exercise. |
| Titanium stall, I31 exception | ID 12 alone may stall without being treated as a regression under I31 while the reference also stalls. Record the stall and reference evidence explicitly; do not fabricate a pass. Other Titanium faults/compile errors are not covered. If it finishes cleanly, record ran. |

I31 says no throw; the historical report identifies `ToTheFront`'s `PhaseOvr` and `ExitGame` as application control flow. Retain every throw and verify any proposed expected/caught exception against original source and reference behavior. Do not silently whitelist all throws or change I31; unresolved exceptions remain an acceptance question.

At the inspected revision, `results()` calls an entry "ran" when another starts or `suite end` appears. Its six-name skip list takes precedence over diagnostics, and faults/panics are classified only in the last started entry. It extracts throws/unbound notes but does not make them fail. Compile errors can be screen-only. The script's summary and process exit status therefore cannot alone establish acceptance. Keep the raw table and a separate adjudicated table with evidence links.

Guard details: `Span` requires `!sys_heap_init_flag`; `Palindrome` requires `FileFind(BIBLE_FILENAME)`; several entries require writable `~` or `:`. `LoadTest` requires both multiple cores and writable `:`, so on one core it remains a CPU skip. `Primes`, `MPAdd` and source-spelled `RadixDort` still run on one core. Do not "correct" names such as `RadixDort`, `ScrnDCodes` or `Magicpairs` in the evidence key.

## Reproducible execution and evidence checklist

All VM steps below are **pending** and gated by #32. Commands describe the inspected runner interface, not a promise about the future isolation API.

1. After the dependency checkpoint, record the exact merged base and tested head, clean/dirty status, UTC start/end, host OS, Python/Rust/QEMU versions, accelerator, memory, CPU count, full effective QEMU arguments, timeout policy and environment overrides. Record hashes of the original suite, ISO/reference base, firmware, generated kernel/image, overlays and generated chunk files. Confirm the read-only original assets are available through the merged worktree contract. Never write physical disks or modify `tools/ree`.
2. Verify isolated ESP, OVMF variables, serial logs, temporary reference disks, screenshots and output directories according to #32. Merely choosing another reference output directory is insufficient: the inspected scripts also use shared root-relative VM/ESP paths. At the inspected revision the kernel suite replaces and finally deletes `target/esp/TempleOS.IMG`; `tos_suite.py` launches seven reference subprocesses. Do not run these old interfaces against shared active state.
3. Clear inherited `TOS_TEST_HC`, `TOS_IMAGE`, `TOS_QEMU_ARGS` and `KERNEL_TRACE` in the dedicated execution environment, recording/restoring previous values afterwards. Use explicit `-accel whpx -m 1024 -smp 1` for both comparison runs to match the historical reference's resource settings; this deliberately overrides the kernel runner's usual 2048 MiB default. Record any contract-required changes rather than assuming defaults.
4. In the isolated checkout, run the original reference and Rust suite, retaining stdout, stderr and exit status separately. The pre-isolation command forms in PowerShell are:

   ```powershell
   $env:TOS_QEMU_ARGS = '-accel whpx -m 1024 -smp 1'
   py -I tools/scripts/tos_suite.py target/reference-suite 6 2400
   py -I tools/scripts/test_kernel_suite.py
   ```

   Use unique attempt destinations via the merged isolation contract and archive before rerunning; the inspected kernel runner overwrites `target/suite/result.md`. Expected chunks: 0–4 have 26 entries each; chunk 5 has 40; chunk 6 contains only Titanium. All seven chunks cover 171 distinct IDs, including six expected CPU skips. Prof through TaskRep share a task and must remain together.
5. Retain generated `chunk*.HC`, reference `chunk*.out/.err`, kernel `chunk*.log`, raw `result.md`, console output, timeout screens and all `shots/chunk*/` files. Kernel timeout is `2 * REF_SECONDS[k] + 120 + 2 * screenshot_point_count`, with historical `REF_SECONDS=[833,275,554,380,412,529,300]`; Titanium's 300 is a budget input, not an observed completion time. Record actual derived budgets. Do not extend deadlines merely to obtain green results.
6. Reconcile exactly 171 IDs against the inventory below. For each attempt record: ID/name/chunk, source line, reference outcome, raw Rust outcome, adjudicated classification, diagnostics, log offsets, reference/Rust screenshot paths, visual verdict and reviewer/date. Keep missing/not-reached entries explicit. Preserve initial failures even if retries pass.
7. Review corresponding closing screens side by side for every exercised entry, including all eight assembly demos. `with_shots()` captures before each `DeathWait`, before changing the current test name at the next `TS`, and at the end. Match by chunk/test/closing point, not only global screenshot sequence; multiple images and the initial `Start` image are expected. Animation, randomness, addresses and timing require human review, not pixel equality. A missing or blank capture needs investigation; a completed log is not visual evidence.
8. Reproduce residual failures using the affected chunk (`py -I tools/scripts/test_kernel_suite.py 5` for assembly) or a bounded same-input program on original and port after exclusive ownership is established. Preserve the suite's input, guards and fresh-task behavior. Record exact command, seed/input, revision, timeout, last marker, diagnostic and both screenshots. If an earlier stall prevents coverage, leave later entries not reached until a focused run actually exercises them. Bounded repairs outside #13 belong to follow-up work.
9. For integrated closure, run `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `cargo test -p holyc --test diff`, and the issue's `test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py` gates. Reset scenario overrides between runs and retain each gate's own configuration. Reproduce failed VM gates on clean main and WHPX before attribution. Check current CI/branch protection instead of relying on the issue's historical "no checks" statement.
10. Only after fresh evidence exists, update the owned baseline and affected phase documents with actual counts and limitations. G8/issue #13 stays open until the real suite and screenshot comparison meet acceptance; this preparation PR uses **Refs #13**, not a closing keyword.

## Demo/Asm comparison inventory

All eight files are present in the original directory and called by suite IDs 146–153, chunk 5 (`Misc/OSTestSuite.HC:1679-1686`). Each should run in a fresh task because assembly labels can only be defined once per task. The suite already supplies this isolation. The two interactive wrappers (:1508-1520) send `2` and Enter; the other six use `TSFile` and its default 750 ms pause before closing.

The expectations below are **source-derived**, not newly observed output. Compare the actual original and Rust screens; timing and listing addresses may differ. Screens do not prove audio correctness.

| ID | Original file under Demo/Asm | Inputs and comparison focus |
|---|---|---|
| 146 | AsmHelloWorld.HC | No input. Ten Hello World lines, hexadecimal counter 0A down to 01; check PUT_HEX_U8, PUT_CHARS and PUT_STR output. |
| 147 | AsmAndC1.HC | Send 2 + Enter. Beep prompt and final Beeps:2; completion of both loops. |
| 148 | AsmAndC2.HC | Send 2 + Enter. Purple prompt, Jiffies hexadecimal value and assembler LIST output; compare structure/completion, not exact timing or addresses. |
| 149 | AsmAndC3.HC | No input. Three Meaning of life:42 lines, hexadecimal 42. |
| 150 | MulByHand.HC | No input. Compare the two small products and full 128-bit product with reference. Original prints a large-input label containing 0x0123466789ABCDEF but actually calls with 0x0123456789ABCDEF; preserve the source behavior rather than repairing its label. |
| 151 | DivByHand.HC | No input. 123456/10=12345. |
| 152 | BuzzFizz.HC | No input. Hexadecimal numbers 1 through 100 decimal (64 hex), FIZZ on multiples of 6, BUZZ on multiples of 7, both on 42 and 84 decimal. Closing screen may show only the last part; capture additional scrolling/output if needed to compare the whole sequence. |
| 153 | PutDec.HC | No input. Decimal 122333221 and newline. |

If chunk 5 stops before these IDs, none of the missing programs is covered by this preparation or by an old "first screen" claim. Fresh targeted execution and paired captures remain required.

## Complete source inventory

IDs are zero-based, as printed by `TS`; the first entry is ID 0 and Titanium is ID 12. "Run" is the expected action, **not a result**. Every fresh outcome is pending. The Line column refers to `Misc/OSTestSuite.HC`. Chunk numbers are generated by the inspected `chunks(6)`; the 17-entry shared-task tail is appended to chunk 5.

| ID | Entry | Line | Chunk | Expected one-core action |
|---|---|---|---|---|
| 0 | BlackDiamond | 1529 | 0 | Run |
| 1 | Talons | 1530 | 0 | Run |
| 2 | FlatTops | 1531 | 0 | Run |
| 3 | DunGen | 1532 | 0 | Run |
| 4 | FPS | 1533 | 0 | Run |
| 5 | ZoneOut | 1534 | 0 | Run |
| 6 | Varoom | 1535 | 0 | Run |
| 7 | Rocket | 1536 | 0 | Run |
| 8 | RocketScience | 1537 | 0 | Run |
| 9 | BattleLines | 1538 | 0 | Run |
| 10 | BigGuns | 1539 | 0 | Run |
| 11 | FlapBat | 1540 | 0 | Run |
| 12 | Titanium | 1541 | 6 | Run; stall exception I31 |
| 13 | ToTheFront | 1542 | 0 | Run |
| 14 | Psalmody | 1543 | 0 | Run |
| 15 | JukeBox | 1544 | 0 | Run |
| 16 | Span | 1545 | 0 | Run if !sys_heap_init_flag |
| 17 | Strut | 1546 | 0 | Run |
| 18 | RawHide | 1547 | 0 | Run |
| 19 | KeepAway | 1548 | 0 | Run |
| 20 | XCaliber | 1549 | 0 | Run |
| 21 | Wenceslas | 1550 | 0 | Run |
| 22 | BomberGolf | 1551 | 0 | Run |
| 23 | TheDead | 1552 | 0 | Run |
| 24 | TreeCheckers | 1553 | 0 | Run |
| 25 | RadixDort | 1554 | 0 | Run |
| 26 | MPAdd | 1555 | 0 | Run |
| 27 | Primes | 1556 | 1 | Run |
| 28 | Palindrome | 1557 | 1 | Run if Bible exists |
| 29 | MPRadix | 1559 | 1 | Skip on one core |
| 30 | LoadTest | 1560 | 1 | Skip on one core |
| 31 | MPPrint | 1562 | 1 | Skip on one core |
| 32 | Lock | 1563 | 1 | Skip on one core |
| 33 | Interrupts | 1564 | 1 | Skip on one core |
| 34 | SpritePlot | 1565 | 1 | Run |
| 35 | Elephants | 1566 | 1 | Run |
| 36 | SpritePlot3D | 1567 | 1 | Run |
| 37 | SpritePut | 1568 | 1 | Run |
| 38 | SpritePutExt | 1569 | 1 | Run |
| 39 | SpriteText | 1570 | 1 | Run |
| 40 | SpriteRaw | 1571 | 1 | Run |
| 41 | EdSprite | 1572 | 1 | Run |
| 42 | Balloon | 1573 | 1 | Run |
| 43 | Carry | 1574 | 1 | Run |
| 44 | Directives | 1575 | 1 | Run |
| 45 | RandDemo | 1576 | 1 | Run |
| 46 | Extents | 1577 | 1 | Run |
| 47 | NetOfDots | 1578 | 1 | Run |
| 48 | SunMoon | 1579 | 1 | Run |
| 49 | LowPassFilter | 1580 | 1 | Run |
| 50 | MathAudioDemo | 1581 | 1 | Run |
| 51 | Lines | 1582 | 1 | Run |
| 52 | Bounce | 1583 | 1 | Run |
| 53 | MsgLoop | 1584 | 2 | Run |
| 54 | ASCIIOrgan | 1585 | 2 | Run |
| 55 | MorseCode | 1586 | 2 | Run |
| 56 | PixCollision | 1587 | 2 | Run |
| 57 | Doodle | 1588 | 2 | Run |
| 58 | MassSpring | 1589 | 2 | Run |
| 59 | SpeedLine | 1590 | 2 | Run |
| 60 | KeyBitMap | 1591 | 2 | Run |
| 61 | BSpline | 1592 | 2 | Run |
| 62 | GrModels | 1593 | 2 | Run |
| 63 | Blot | 1594 | 2 | Run |
| 64 | ScrnCapture | 1595 | 2 | Run if ~ writable |
| 65 | Grid | 1596 | 2 | Run |
| 66 | Pick | 1597 | 2 | Run |
| 67 | Pick3D | 1598 | 2 | Run |
| 68 | Whap | 1599 | 2 | Run |
| 69 | Palette | 1600 | 2 | Run |
| 70 | Print | 1601 | 2 | Run |
| 71 | Shading | 1602 | 2 | Run |
| 72 | RotateTank | 1603 | 2 | Run |
| 73 | 3DPoly | 1604 | 2 | Run |
| 74 | Box | 1605 | 2 | Run |
| 75 | Symmetry | 1606 | 2 | Run |
| 76 | Shadow | 1607 | 2 | Run |
| 77 | Transform | 1608 | 2 | Run |
| 78 | LightTable | 1609 | 2 | Run |
| 79 | PredatorPrey | 1610 | 3 | Run |
| 80 | PoleZeros | 1611 | 3 | Run |
| 81 | Digits | 1612 | 3 | Run |
| 82 | Stadium | 1613 | 3 | Run |
| 83 | ElephantWalk | 1614 | 3 | Run |
| 84 | Halogen | 1615 | 3 | Run |
| 85 | Maze | 1616 | 3 | Run |
| 86 | FontEd | 1617 | 3 | Run |
| 87 | Lattice | 1618 | 3 | Run |
| 88 | CtrlR1 | 1619 | 3 | Run |
| 89 | F2Macro | 1620 | 3 | Run |
| 90 | SubIntAccess | 1621 | 3 | Run |
| 91 | DemoDoc | 1622 | 3 | Run |
| 92 | TreeDemo | 1623 | 3 | Run |
| 93 | TextDemo | 1624 | 3 | Run |
| 94 | CursorMove | 1625 | 3 | Run |
| 95 | MiniCompiler | 1626 | 3 | Run |
| 96 | MiniGrLib | 1627 | 3 | Run |
| 97 | TimeIns | 1628 | 3 | Run |
| 98 | PhoneNumWords | 1629 | 3 | Run |
| 99 | UnusedSpaceRep | 1630 | 3 | Run |
| 100 | BlkDevRep | 1631 | 3 | Run |
| 101 | LastClass | 1632 | 3 | Run |
| 102 | FPrintF | 1633 | 3 | Run if ~ writable |
| 103 | SerializeTree | 1634 | 3 | Run |
| 104 | Exceptions | 1635 | 3 | Run |
| 105 | ScrnDCodes | 1636 | 4 | Run |
| 106 | ExtChars | 1637 | 4 | Run |
| 107 | PanText | 1638 | 4 | Run |
| 108 | CharAnimation | 1639 | 4 | Run |
| 109 | CharDemo | 1640 | 4 | Run |
| 110 | DateTime | 1641 | 4 | Run |
| 111 | SubSwitch | 1642 | 4 | Run |
| 112 | NullCase | 1643 | 4 | Run |
| 113 | Magicpairs | 1644 | 4 | Run |
| 114 | Hanoi | 1645 | 4 | Run |
| 115 | Squirt | 1646 | 4 | Run |
| 116 | CommonAncestor | 1647 | 4 | Run |
| 117 | Cartesian | 1649 | 4 | Run |
| 118 | RainDrops | 1650 | 4 | Run |
| 119 | Collision | 1651 | 4 | Run |
| 120 | Logic | 1652 | 4 | Run |
| 121 | CompileDemo | 1653 | 4 | Run |
| 122 | Prompt | 1654 | 4 | Run |
| 123 | WebLog | 1655 | 4 | Run if ~ writable |
| 124 | RevFile | 1656 | 4 | Run if ~ writable |
| 125 | SortFile | 1657 | 4 | Run if ~ writable |
| 126 | ToHtmlToTXT | 1658 | 4 | Run if ~ writable |
| 127 | RegistryDemo | 1659 | 4 | Run if ~ writable |
| 128 | Define | 1661 | 4 | Run |
| 129 | GlblVars | 1662 | 4 | Run |
| 130 | FileRead | 1663 | 4 | Run |
| 131 | ParenWarn | 1664 | 5 | Run |
| 132 | DefineStr | 1665 | 5 | Run |
| 133 | Data | 1666 | 5 | Run |
| 134 | CallBack | 1667 | 5 | Run |
| 135 | ClassMeta | 1668 | 5 | Run |
| 136 | NumBible | 1669 | 5 | Run if ~ writable |
| 137 | Form | 1670 | 5 | Run |
| 138 | ClickCallBack | 1671 | 5 | Run |
| 139 | MenuBttn | 1672 | 5 | Run |
| 140 | MenuSprite | 1673 | 5 | Run |
| 141 | SuggestedSpelling | 1674 | 5 | Run |
| 142 | WordSearch | 1675 | 5 | Run |
| 143 | StkGrow | 1676 | 5 | Run |
| 144 | MemDemo | 1677 | 5 | Run |
| 145 | WaterFowl | 1678 | 5 | Run |
| 146 | AsmHelloWorld | 1679 | 5 | Run |
| 147 | AsmAndC1 | 1680 | 5 | Run |
| 148 | AsmAndC2 | 1681 | 5 | Run |
| 149 | AsmAndC3 | 1682 | 5 | Run |
| 150 | MulByHand | 1683 | 5 | Run |
| 151 | DivByHand | 1684 | 5 | Run |
| 152 | BuzzFizz | 1685 | 5 | Run |
| 153 | PutDec | 1686 | 5 | Run |
| 154 | Prof | 1689 | 5 | Run |
| 155 | PCIRep | 1690 | 5 | Run |
| 156 | MemBIOSRep | 1691 | 5 | Run |
| 157 | MemPageRep | 1692 | 5 | Run |
| 158 | MemRep | 1693 | 5 | Run |
| 159 | ZipRep | 1694 | 5 | Run |
| 160 | ProfRep | 1695 | 5 | Run |
| 161 | HeapLogSizeRep | 1696 | 5 | Run |
| 162 | CPURep | 1697 | 5 | Skip on one core |
| 163 | DskChk | 1699 | 5 | Run if : writable |
| 164 | DrvView | 1701 | 5 | Run if : writable |
| 165 | DskView | 1706 | 5 | Run if : writable |
| 166 | ATARep | 1711 | 5 | Run |
| 167 | HashDepthRep | 1712 | 5 | Run |
| 168 | Who | 1714 | 5 | Run |
| 169 | DrvRep | 1715 | 5 | Run |
| 170 | TaskRep | 1716 | 5 | Run |

## Recheck the inventory without booting

Run this Python snippet from the checkout root, passing the read-only original tree as the first argument if it is not available at `extracted/TempleOS`. It loads only the pure chunk generator, does not invoke the runner, and checks the table against the actual original source and all eight directory entries. Save it outside tracked source if using a temporary script; execute with `py -I -B <script> C:/Projects/TempleOS/extracted/TempleOS`.

```python
from pathlib import Path
import hashlib
import re
import runpy
import sys

tree = Path(sys.argv[1] if len(sys.argv) > 1 else "extracted/TempleOS")
raw = (tree / "Misc/OSTestSuite.HC").read_bytes()
entries = [(i + 1, m[1].decode()) for i, line in enumerate(raw.split(b"\n"))
           if (m := re.match(rb'  TS\("(\w+)"\)', line))]
assert len(entries) == len({name for _, name in entries}) == 171
assert hashlib.sha256(raw).hexdigest() == "7c781dd70b859572deb09764735dd4bf8a2acc5f95eb685e75cc16f61f6bf7e4"
ns = runpy.run_path("tools/scripts/tos_suite.py", run_name="inventory_only")
# chunks() expects <root>/extracted/TempleOS; use the read-only asset root.
assert tree.name == "TempleOS" and tree.parent.name == "extracted"
ns["chunks"].__globals__["root"] = str(tree.parent.parent)
parts = ns["chunks"]()
assert [len(names) for _, names, _ in parts] == [26, 26, 26, 26, 26, 40, 1]
membership = {name: k for k, (_, names, _) in enumerate(parts) for name in names}
assert len(membership) == 171
doc = Path("docs/G8-Baseline-Preparation.md").read_text(encoding="utf-8")
rows = re.findall(r"^\| (\d+) \| (\w+) \| (\d+) \| (\d+) \| ([^|]+) \|$", doc, re.M)
assert len(rows) == 171
for index, (row, (line, name)) in enumerate(zip(rows, entries)):
    assert row[:4] == (str(index), name, str(line), str(membership[name]))
skips = {"MPRadix", "LoadTest", "MPPrint", "Lock", "Interrupts", "CPURep"}
assert {row[1] for row in rows if row[4] == "Skip on one core"} == skips
asm = {p.stem for p in (tree / "Demo/Asm").glob("*.HC")}
assert len(asm) == 8
assert {entries[i][1] for i in range(146, 154)} == asm
assert all(membership[name] == 5 for name in asm)
print("171 entries; chunks 26/26/26/26/26/40/1; six skips; eight assembly programs")
```

Preparation validation: the snippet above and `git diff --check` must pass before publication. This checks inventory consistency only; Rust builds, VM gates, runtime outcomes and visual comparisons remain pending at the dependency checkpoint.
