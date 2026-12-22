# AD11: the modern display and text service

Status: issue #48 (`AD11-display`). This document describes what the modern profile's display does today: it chooses and sets a GOP mode before `ExitBootServices`, draws into a bounded software surface, schedules redraws by damage, and draws text with a documented coverage and fallback policy. Decisions I57 and I58 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) record the choices. Window behaviour (focus, pointer, moving, resizing, keyboard navigation) is implemented and described in [AD11-Windows.md](AD11-Windows.md). The host prototype that preceded this work is described in [AD11-Display-Prototype.md](AD11-Display-Prototype.md).

The compatibility profile is unchanged. It keeps the firmware's GOP mode, the 640x480 16-colour image scaled onto it, and `kernel/src/console.rs` as the only writer of the frame buffer (decision 4). The modern profile never runs `console.rs`, and the compatibility profile never runs the modern display; one boot runs one profile ([AD6-Process-Contract.md](AD6-Process-Contract.md)).

## Where the code is

| Path | Content |
|---|---|
| `desktop/src/display.rs` | Everything that touches no hardware, with host tests: the mode rule (`choose`), the `Display.TXT` parsers (`parse_request` and `parse_display`) and bounded lookup (`installed_request`), the size limits (`bytes`), `Surface` with clipped fills, a clip area, scaled copies, text and a pixel hash, `Redraw`, and the status screen. It allocates nothing; a surface draws into a buffer its caller owns. |
| `klib/src/font.rs` | The 8x8 font converted from `Kernel/FontStd.HC`, shared by both profiles. It moved here from `kernel/src` so that the host tests draw with it. |
| `kernel/src/boot.rs` | `modern_display`: before `ExitBootServices`, and only when `Profile.TXT` selects the modern profile, it reads `Display.TXT`, lists the GOP modes, applies `choose`, sets the mode if it differs from the current one, checks the frame buffer against the chosen mode, and allocates the back buffer. |
| `kernel/src/display.rs` | `show`: draws the status screen into the back buffer, presents the damaged area onto the frame buffer, and logs the result. `arm` and `halted`: the halt screen. In the modern profile it is the only writer of the frame buffer. |
| `tools/scripts/test_display.py` | Eight QEMU boots, below. |

## Choosing the mode

The kernel lists at most 64 GOP modes. A mode is usable when its pixel format is `PixelRedGreenBlueReserved8BitPerColor` or `PixelBlueGreenRedReserved8BitPerColor` and its width, height and stride pass the surface limits below. `PixelBitMask` and `PixelBltOnly` modes are counted but never chosen. The rule:

1. If the boot-volume or [installed request](#installed-request) names a resolution and a usable mode has it, the first such mode.
2. Otherwise the mode the firmware had set, if it is usable.
3. Otherwise the usable mode with the most pixels, the lowest index among equals.

When no mode is usable, a mode fails to set, the frame buffer differs from the chosen mode afterwards, or the back buffer does not fit in memory, the kernel logs `modern display: <reason>; no status screen` and boots the modern profile without a screen: it still logs its profile lines and starts the protected runtime. Keeping the firmware's mode by default avoids a mode switch the user did not ask for; under OVMF with QEMU's standard VGA it is 1280x800 BGR.

A legacy `Display.TXT` holds `WIDTHxHEIGHT` in decimal, for example `1920x1080`, each number 1 to 8192 and at most four digits, at most 64 bytes in all. Trailing spaces, tabs, CR and LF are ignored, as in `Profile.TXT`. Unlike `Profile.TXT`, a bad request never stops the boot: a file that does not parse or cannot be read is logged as `modern display: Display.TXT <reason>; ignored`, and a resolution no usable mode has is logged as `modern display: Display.TXT <W>x<H> is not offered`; both continue with rules 2 and 3. A wrong screen size is recoverable by editing the file; a wrong profile is not, which is why the two files differ. The compatibility profile does not read `Display.TXT`.

The runner writes the file from `TOS_DISPLAY`, records it in `run.json` and checks its hash on `--replay`:

```sh
TOS_PROFILE=modern TOS_DISPLAY=1920x1080 py -I tools/scripts/run_kernel.py 25 target/modern.ppm
```

## Surfaces and their limits

A `Surface` is a width, a height, a stride in pixels and a byte order over a `u32` buffer the caller provides. Pixels are stored in the frame buffer's byte order (bytes B, G, R, 0 for BGR, and R, G, B, 0 for RGB), so presenting is a copy; colours are given as `0xRRGGBB`.

| Limit | Value | Behaviour |
|---|---|---|
| Width, height, stride | 1 to 8192 pixels, stride at least the width | `display::bytes` refuses anything else before a buffer is allocated. |
| Buffer, padding included | 64 MiB, `stride * height * 4` with checked multiplication | Refused before allocation. 4096x4096 is the largest accepted square. |
| Buffer length | at least `stride * height` pixels | `Surface::new` refuses a shorter buffer. |
| Positions and sizes | any `i64`, including `i64::MIN` and `i64::MAX` | Clipped with saturating arithmetic; nothing outside the visible area is written, stride padding included. |
| Text scale | 1 to 8 | `draw_text` returns an error outside it. |

The kernel derives the back buffer's size from the frame buffer only after `display::bytes` accepted the geometry, and allocates it as boot-services pages before `ExitBootServices`; the modern profile has no heap yet. A 1920x1080 screen with a 1920-pixel stride needs 8,294,400 bytes.

## Redraw scheduling

Every drawing call returns the area it changed (`Area`, `None` when everything was clipped). `Redraw` joins damaged areas into one bounding area and hands it out at most once per period: `take(now)` returns nothing before `now` reaches the previous hand-out plus the period, and nothing when no damage is pending. Damage that arrives inside a period is kept and handed out once the period has passed, so a burst of drawing costs one present. The kernel copies only the area `take` returns.

Today the modern profile has no timer or tasks (they are #38 and #39), so the kernel draws its status screen once and presents it with period 0 and tick 0. The period is the hook for the frame rate once a timer runs in the modern profile.

## Installed request

On an installed modern boot with `KERNEL_NVME=qemu`, a missing boot-volume file lets the kernel consult `C:/Modern/Display.TXT` (I133). An explicit boot-volume file takes precedence even if malformed, so it can override the saved choice for recovery. Live, direct and compatibility boots do not search other drives for a preference.

Before `ExitBootServices`, the kernel checks up to 128 firmware block handles for whole volumes with 512-byte sectors and the disk GUID of the [AD19 selector](AD19-Update.md). Each candidate must match the installer’s protective MBR, both GPT headers and both partition arrays. The kernel derives the expected geometry from the media length with `install::Layout` and reconstructs the tables with `install::Gpt` and the seven distinct, nonzero GUIDs. This admits only the installer’s exact format, including partition names. The AD19 selector keeps its own layout rules.

The kernel counts matching volumes before resolving device paths. A second match makes the disk ambiguous even if its PCI location or namespace is unavailable. A sole match must resolve to namespace 1 of a supported QEMU NVMe controller (PCI 1b36:0010) for the kernel to read its preference or authorize Display saves. The probe runs even when a boot-volume override supplies the mode. The override works without disk admission and skips the RedSea lookup. A pending journal defers reading the preference without revoking disk admission.

The probe records the [PCI I/O GetLocation](https://github.com/tianocore/edk2/blob/master/MdePkg/Include/Protocol/PciIo.h) address, the NVMe device path’s namespace ID and the disk GUID. The runtime supports segment zero only. Under the disk lock, call 57 requires drive C’s writable block device to be the NVMe driver’s mounted data device, on the same bus, device, function and namespace as the firmware match. The data namespace is 1. The SDK device cannot qualify. The AD19 GUID and layout recheck and the journal checks run under the same lock. A missing or mismatched binding returns `E_IO` for both a change and a no-op, leaving the saved value intact.

The read-only RedSea lookup checks the boot block and requires disjoint extents for the root, Modern and Display.TXT. Each directory can occupy at most 512 sectors (4096 entries). The reader fetches at most one sector of file content. The mounted settings service uses the same lookup for the saved label. Under the drive lock it checks the current and projected directory sizes before writing, including the trailing empty slot required when RedSea replaces a file. A nonempty journal header defers the request. Only normal mount replays the journal. If replay succeeds, the next clean boot can apply the recovered request.

## Scale

`WIDTHxHEIGHT@SCALE` requests a scale from 1 to 8 with at least 640x480 logical pixels. Both the status screen and the desktop use the explicit scale only if the requested resolution was chosen. A resolution alone or a fallback mode uses automatic scaling.

The automatic scale of a screen is `ui_scale(w, h)`: the number of whole 640x480 steps that fit, from 1 to 8. 640x480, 1024x768 and 1280x800 give 1, 1920x1080 gives 2, and 2560x1600 gives 3. A glyph cell is 8 by 8 pixels times the scale. Surfaces are drawn at the frame buffer's own resolution; there is no presentation scaling in the modern profile.

## Text

The text service is `Surface::draw_text(x, y, cols, scale, text, colour)`, with `glyph(ch)` exposing the per-character decision. It takes UTF-8 bytes and returns how many cells it laid out, how many of them fell back, and the area it changed.

- Font: the 8x8 bitmap font of TempleOS 5.03 (`Kernel/FontStd.HC`), the font the compatibility profile also uses, scaled by whole numbers. This is the status screen's text; the window service, the shell and the applications draw anti-aliased faces with the 8x8 font as their fallback ([AD12-Look.md](AD12-Look.md), D18, I83).
- Coverage: printable ASCII, U+0020 to U+007E, each with its own glyph.
- Fallback: every other Unicode scalar value, control characters and tab included, takes one cell drawn as `?`, identical to a literal `?`, and counts as one fallback. Each invalid UTF-8 sequence also takes one fallback cell. The TempleOS glyphs at codes 0x80 to 0xFF are not Unicode characters and are never used for one. There is no second font to fall back to.
- Layout: one cell per scalar value, left to right. A line feed starts a new line at the starting column; after `cols` cells the text wraps the same way. There is no word wrapping.
- Shaping: none. Combining marks take a cell of their own, bidirectional text is drawn in storage order, and there are no ligatures, kerning or proportional widths. UTF-8 decoding is all the service does with Unicode, so it does not support international text; that needs a font and shaping choice with its own licence and dependency approval (decision 2).
- Accessibility: the [Settings page](AD12-Settings.md#display) allows an explicit scale. There is no screen-reader output.

## The status screen

Before it starts the protected runtime (AD6, #38), the modern profile shows a status screen: a title bar with `TempleOS modern profile`, then the display geometry and text scale, the text policy in one line, and `protected processes: see the serial log`. The kernel logs, after `boot profile: modern`:

```
modern display: mode <index> of <offered> offered (<usable> usable), requested|current|largest
modern display: <W>x<H> stride <S> RGB|BGR scale <n>, <cells> cells, <pixels> pixels presented, hash <16 hex digits>
```

The hash is 64-bit FNV-1a over the visible pixels as R, G, B bytes, row by row, which is exactly the pixel data of a binary PPM of the screen. A QEMU screen dump of the presented frame buffer therefore has the logged hash. The screen stays while the runtime runs; without `/Modern/Run.TXT` it emits `diagnostic error profile.modern` and halts, and the halt screen replaces it.

## The halt screen

A PC often has no serial port, so the kernel shows on the screen why it stopped (#854). Every halt of the modern profile, a refused profile, a panic and a kernel fault included, draws a title bar with `TempleOS stopped`, one line of help, and the newest log lines that fit, oldest first (`desktop::display::halt_screen`). Test event frames and empty lines are left out.

- `kernel/src/serial.rs` keeps the newest 2 KiB of log text, whether or not a serial port exists.
- `boot` arms the screen before `ExitBootServices`, also when `modern_display` failed but the firmware's mode is usable. An earlier failure prints its reason on the firmware's console.
- It draws straight onto the frame buffer, because the back buffer can be half drawn when the kernel fails. It draws once: a fault while drawing halts without another try.
- A release also draws it when every process has ended. A debug build does not, because its tests end their processes on purpose and compare the last frame.
- The compatibility profile does not use it: its console already shows the reason.

A debug build then logs `halt screen: <W>x<H> hash <16 hex digits>`, with the hash described above. That is the oracle of `test_display.py`.

## Tests and evidence

- `cargo test -p klib --lib display`: the tests cover explicit scale and installed reads, including missing files, invalid extents and pending replay. Limits are checked before allocation (zero sizes, 8193, `usize::MAX`, a stride below the width, 256 MiB, and 4096x4096 accepted but 4096x4097 refused); the mode rule's three steps, an unusable requested mode, an unusable current mode and no usable mode; the `Display.TXT` grammar; the scale at five resolutions; byte order in both formats; exact clipped areas at the edges and at `i64` extremes with stride padding untouched; glyph bits, scales 2 and 3, a glyph half off the surface and text far outside it; the fallback policy, including invalid UTF-8 and the fallback cell equal to `?`; wrapping; the redraw period; and the status screen at 640x480, 1280x800, 1920x1080 with a 1984-pixel stride and 2560x1600 (scales 1, 1, 2 and 3, RGB and BGR) pinned by hash with padding intact.
- `py -I tools/scripts/test_display.py`: seven modern boots, each saving the halt screen and comparing its size and hash with the logged ones: the firmware's mode, `1024x768` (scale 1), `1920x1080` with CR LF (scale 2), `1920x1080@1` (explicit scale), `1280x800@2` (too small), `4000x3000` (not offered) and `big` (ignored). The last case boots the compatibility profile with `Display.TXT` asking for 1920x1080 and checks that it reaches Adam with the same frame buffer line as the first case and no modern display line.
- `py -I tools/scripts/test_profile.py`: the five profile cases, unchanged.
- The compatibility gates `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py`.

The pull request for #48 lists the run directories and results.
