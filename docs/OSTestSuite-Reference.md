# OS test suite on the reference machine

This document preserves historical original and Rust observations from 2026-12-06/07. The [fresh 2026-12-08 diagnostic baseline](G8-Baseline-Results.md) supersedes its Rust totals for current status: raw 141 ran +5 skips; strict 133 diagnostic-free advances, nine diagnostics, three other stalls and 21 not reached. Supplementary union coverage reaches 155 entries, leaving 16 gaps. G8 is incomplete and Titanium's fresh Graphics throw is not covered by the stall-only I31 exception. The historical original 170/171 below is not a fresh full-reference result.

`Misc/OSTestSuite.HC` starts 171 demos and apps in turn and feeds each a few key presses. It has no assertions and prints only the elapsed time, so "passes" means "ran to its end without stalling". It does not show that a demo drew the right thing.

This is the baseline for the phase 5 condition "`Misc/OSTestSuite.HC` passes on one core".

## How it was run

`tools/scripts/tos_suite.py` splits the suite into 6 chunks and runs each on its own copy of the reference machine, with `Apps/Titanium` alone on a seventh. Run on 2026-12-06 with QEMU 11.1.0, `-accel whpx -m 1024`, one core per guest, 40-minute limit per chunk.

`chunks()` changes one step of the suite text, for both machines (#179). `DoXCaliber` looks for X-Caliber's pop-up once, 100 ms after it sends the `#include` (`Misc/OSTestSuite.HC:1207-1208`). When the pop-up opens later, the suite sends the game's keys with the pop-up still open, and the test stalls. The runners now poll for the pop-up for up to 5 seconds instead, then go on as the original does. The pop-up opens late on both machines, measured from the `XTalk` to the pop-up task with `target/issue179/Latency.HC` on 2026-12-09 under WHPX with 1024 MiB:
- 5.03: 20, 21, 22, 368, 376, 383, 389, 422, 611 and 652 ms in ten runs. Six of the ten would miss the original's 100 ms check.
- The port: from 19 to 61 ms in ten runs, so it is not slower. It stalled at XCaliber in some suite runs anyway, under load and in one quiet run.

With the change, chunk 0 on the port ran XCaliber in all six runs that reached it: five quiet runs and one with two busy VMs as load. A sixth quiet run stopped earlier, at BattleLines (#177). On 5.03, the patched `DoXCaliber` ran five times in a row. 5.03's chunk 0 did not reach XCaliber in one run: Window Mgr faulted in `DrawIt` during Strut, the original's own crash.

## Result

| Chunk | Tests | Outcome | Guest time |
|---|---|---|---|
| BlackDiamond to MPAdd, without Titanium | 26 | Ran to the end | 833 s |
| Primes to Bounce | 26 | Ran to the end | 275 s |
| MsgLoop to LightTable | 26 | Ran to the end | 554 s |
| PredatorPrey to Exceptions | 26 | Ran to the end | 380 s |
| ScrnDCodes to FileRead | 26 | Ran to the end | 412 s |
| ParenWarn to TaskRep | 40 | Ran to the end | 529 s |
| Titanium | 1 | Stalled; no result after 40 minutes | |

170 of 171 tests ran to their end.

## Titanium

Test 12, `Apps/Titanium`, stalls in every configuration tried: software emulation, WHPX with one core, WHPX with four cores, and alone on a fresh machine. The game keeps drawing at 2 to 6 frames per second and the guest clock runs at about a quarter of real time. The suite never gets past `DoTitanium` (`Misc/OSTestSuite.HC:834`).

The cause is not known. It has not been checked whether Titanium runs normally when started by hand, or whether it works on real hardware or another virtual machine. Until that is known, a stall in Titanium on the new kernel is not a regression.

## Limits of this baseline

- The suite was not run in one piece. A full sequential run was cut off by a time limit at test 79; no stall was seen up to there.
- Without an accelerator the suite did not get past test 12 in 25 minutes, so nothing is known about its behaviour under software emulation beyond that.
- Each chunk compiles the whole suite file with the other tests removed, which produces one harmless "Unused var" warning.

## The applications on the Rust kernel (step 4.13)

On 2026-12-07 each program of `Apps/` was started in a fresh terminal of the Rust kernel's desktop by typing `#include "::/Apps/<Name>/Run";` (`Load` for TimeClock, which has no `Run.HC`) through the QEMU monitor, under `-accel whpx`, and a screenshot was taken 50 seconds after boot. "First screen" means the program drew its opening screen or prompt without an error; nothing was played further.

| Program | Result |
|---|---|
| Budget | An empty white page, as on the reference machine |
| GrModels | First screen: the instructions pop-up |
| KeepAway | First screen: the instructions pop-up |
| Logic | First screen: the prompt for gate types |
| Psalmody | First screen: the music editor |
| Span | First screen: the bridge and the instructions |
| Strut | First screen: "Build a ship" |
| TimeClock | Loaded; it prints how to bind its plug-ins |
| Titanium | First screen: the scoring help and "PRESS A KEY" |
| ToTheFront | First screen: the prompt for the game seed |
| Vocabulary | First screen: the first question |
| X-Caliber | First screen: the solar-storm message |

ToTheFront needed a compiler fix first: `*` of a class variable that is not a pointer gives its address (`TTFFire.HC:218`); `holyc/tests/diff/AdamQuirks.HC` holds the case. The suite's own run on the Rust kernel is in the next section.

## The suite on the Rust kernel (step 5.1)

`tools/scripts/test_kernel_suite.py` runs the chunks of `tos_suite.py` on the Rust kernel, one boot each, under `-accel whpx` with one core. It adds a `RawPrint` to `TS` that logs each test's name to the serial log, and logs the end of the chunk. A chunk may take twice its reference time plus two minutes. The kernel is built with `KERNEL_TRACE`, so throws and unbound kernel functions are logged; compile errors appear only on the screen.

Run on 2026-12-07: 121 of 171 tests ran or were skipped on one core. A test after a stall or a panic in its chunk is "not reached"; whether it runs is unknown.

What stopped the chunks:

- **Stalls with an idle task.** Lines, LightTable and CommonAncestor stalled. In each case the `User` task that `TSFile` or `TSFileChar` starts prints its prompt, but the log shows no file being compiled. Earlier runs stalled the same way at Primes, while another run of the same chunk ran all 26 tests, Lines included. The stall is intermittent; the cause is not known.
- **A panic in Rust code.** MiniGrLib ends in a Rust panic: `ptr::copy requires that both pointer arguments are aligned and non-null`. This is a kernel bug.
- **AsmAndC2.** It stalled after two compile errors (`throw Compiler`). Its siblings AsmHelloWorld and AsmAndC3 compile `asm{}` code too; AsmHelloWorld also threw a compile error but ended.
- **Missing kernel functions.** Balloon and Magicpairs call `MemSetI64`, and StkGrow calls `CallStkGrow` (step 5.2). The tests ended anyway, because the throw ends only the demo.
- **Other throws.** DemoDoc and Data throw `UndefDef`; this has not been checked against the reference machine. The throws in ToTheFront (`PhaseOvr`, `ExitGame`) are the game's own control flow.
- **Titanium ran to its end** on the Rust kernel, unlike on the reference machine.

| Test | Rust kernel | Logged |
|---|---|---|
| BlackDiamond | ran |  |
| Talons | ran |  |
| FlatTops | ran |  |
| DunGen | ran |  |
| FPS | ran |  |
| ZoneOut | ran |  |
| Varoom | ran |  |
| Rocket | ran |  |
| RocketScience | ran |  |
| BattleLines | ran |  |
| BigGuns | ran |  |
| FlapBat | ran |  |
| ToTheFront | ran | throw PhaseOvr in Unnamed Task; throw ExitGame in Unnamed Task |
| Psalmody | ran |  |
| JukeBox | ran |  |
| Span | ran |  |
| Strut | ran |  |
| RawHide | ran |  |
| KeepAway | ran |  |
| XCaliber | ran |  |
| Wenceslas | ran |  |
| BomberGolf | ran |  |
| TheDead | ran |  |
| TreeCheckers | ran |  |
| RadixDort | ran |  |
| MPAdd | ran |  |
| Primes | ran |  |
| Palindrome | ran |  |
| MPRadix | skipped on one core |  |
| LoadTest | skipped on one core |  |
| MPPrint | skipped on one core |  |
| Lock | skipped on one core |  |
| Interrupts | skipped on one core |  |
| SpritePlot | ran |  |
| Elephants | ran |  |
| SpritePlot3D | ran |  |
| SpritePut | ran |  |
| SpritePutExt | ran |  |
| SpriteText | ran |  |
| SpriteRaw | ran |  |
| EdSprite | ran |  |
| Balloon | ran | unbound: MemSetI64; throw Unbound in Unnamed Task |
| Carry | ran |  |
| Directives | ran |  |
| RandDemo | ran |  |
| Extents | ran |  |
| NetOfDots | ran |  |
| SunMoon | ran |  |
| LowPassFilter | ran |  |
| MathAudioDemo | ran |  |
| Lines | stalled |  |
| Bounce | not reached |  |
| MsgLoop | ran |  |
| ASCIIOrgan | ran |  |
| MorseCode | ran |  |
| PixCollision | ran |  |
| Doodle | ran |  |
| MassSpring | ran |  |
| SpeedLine | ran |  |
| KeyBitMap | ran |  |
| BSpline | ran |  |
| GrModels | ran |  |
| Blot | ran |  |
| ScrnCapture | ran |  |
| Grid | ran |  |
| Pick | ran |  |
| Pick3D | ran |  |
| Whap | ran |  |
| Palette | ran |  |
| Print | ran |  |
| Shading | ran |  |
| RotateTank | ran |  |
| 3DPoly | ran |  |
| Box | ran |  |
| Symmetry | ran |  |
| Shadow | ran |  |
| Transform | ran |  |
| LightTable | stalled |  |
| PredatorPrey | ran |  |
| PoleZeros | ran |  |
| Digits | ran |  |
| Stadium | ran |  |
| ElephantWalk | ran |  |
| Halogen | ran |  |
| Maze | ran |  |
| FontEd | ran |  |
| Lattice | ran |  |
| CtrlR1 | ran |  |
| F2Macro | ran |  |
| SubIntAccess | ran |  |
| DemoDoc | ran | throw UndefDef in Unnamed Task |
| TreeDemo | ran |  |
| TextDemo | ran |  |
| CursorMove | ran |  |
| MiniCompiler | ran |  |
| MiniGrLib | panic |  |
| TimeIns | not reached |  |
| PhoneNumWords | not reached |  |
| UnusedSpaceRep | not reached |  |
| BlkDevRep | not reached |  |
| LastClass | not reached |  |
| FPrintF | not reached |  |
| SerializeTree | not reached |  |
| Exceptions | not reached |  |
| ScrnDCodes | ran |  |
| ExtChars | ran |  |
| PanText | ran |  |
| CharAnimation | ran |  |
| CharDemo | ran |  |
| DateTime | ran |  |
| SubSwitch | ran |  |
| NullCase | ran |  |
| Magicpairs | ran | unbound: MemSetI64; throw Unbound in Adam Task CPU00 |
| Hanoi | ran |  |
| Squirt | ran |  |
| CommonAncestor | stalled |  |
| Cartesian | not reached |  |
| RainDrops | not reached |  |
| Collision | not reached |  |
| Logic | not reached |  |
| CompileDemo | not reached |  |
| Prompt | not reached |  |
| WebLog | not reached |  |
| RevFile | not reached |  |
| SortFile | not reached |  |
| ToHtmlToTXT | not reached |  |
| RegistryDemo | not reached |  |
| Define | not reached |  |
| GlblVars | not reached |  |
| FileRead | not reached |  |
| ParenWarn | ran |  |
| DefineStr | ran |  |
| Data | ran | throw UndefDef in Unnamed Task |
| CallBack | ran |  |
| ClassMeta | ran |  |
| NumBible | ran |  |
| Form | ran |  |
| ClickCallBack | ran |  |
| MenuBttn | ran |  |
| MenuSprite | ran |  |
| SuggestedSpelling | ran |  |
| WordSearch | ran |  |
| StkGrow | ran | unbound: CallStkGrow; throw Unbound in Unnamed Task |
| MemDemo | ran |  |
| WaterFowl | ran |  |
| AsmHelloWorld | ran | throw Compiler in Unnamed Task |
| AsmAndC1 | ran |  |
| AsmAndC2 | stalled | throw Compiler in Unnamed Task |
| AsmAndC3 | not reached |  |
| MulByHand | not reached |  |
| DivByHand | not reached |  |
| BuzzFizz | not reached |  |
| PutDec | not reached |  |
| Prof | not reached |  |
| PCIRep | not reached |  |
| MemBIOSRep | not reached |  |
| MemPageRep | not reached |  |
| MemRep | not reached |  |
| ZipRep | not reached |  |
| ProfRep | not reached |  |
| HeapLogSizeRep | not reached |  |
| CPURep | not reached |  |
| DskChk | not reached |  |
| DrvView | not reached |  |
| DskView | not reached |  |
| ATARep | not reached |  |
| HashDepthRep | not reached |  |
| Who | not reached |  |
| DrvRep | not reached |  |
| TaskRep | not reached |  |
| Titanium | ran |  |
