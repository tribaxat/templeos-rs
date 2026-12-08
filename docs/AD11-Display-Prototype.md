# AD11 display prototype (host only)

This document describes a small host prototype for the AD11 display work of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). It measures four pieces of a future modern display service: bounded software surfaces, clipped rectangle fills, 8x8 text from the existing font, and whole-number scaled presentation onto a frame buffer model with padded lines and either RGB or BGR byte order. It is tracked by issue #48.

The prototype is not the AD11 display service. It does not select a GOP mode, does not run in the kernel, and does not touch a real frame buffer, MMIO or firmware. A host buffer render is not GOP mode selection and is not guest acceptance. It defines no application interface: the AD5 application ABI (#36) and the AD6 modern profile (#37) are not merged, so nothing here chooses or consumes a guest interface. It contains no composition, windows, widgets or toolkit.

## Files

| Path | Content |
|---|---|
| `tools/prototypes/ad11/ad11.rs` | The prototype and its tests, one standalone file built with `rustc`. It includes `kernel/src/font.rs` through `#[path]` so that the font is shared, not copied. |
| `tools/prototypes/ad11/mutants.py` | Builds copies of `ad11.rs` with one deliberate mistake each and requires the tests to fail on every copy. |
| `target/ad11/` | Build output, PPM images and mutant builds. Not in git. |

Only the Rust standard library and Python's standard library are used. No crate, Cargo workspace member, lock file or module registration was added.

## Current sources it follows

- `kernel/src/boot.rs:87` (`frame_buffer`) accepts only `PixelFormat::Rgb` and `PixelFormat::Bgr`, and rejects a zero width or height, a stride below the width, and a frame buffer smaller than `stride * height * 4` bytes, using checked multiplication. The prototype's `Surface::new` applies the same checks and adds fixed dimension and byte limits, so the size is known to be bounded before anything is allocated.
- `kernel/src/console.rs:39` (`init`) picks the scale as `min(fb.width / 640, fb.height / 480)`, refuses scale 0, and centres the image. `Surface::present` uses the same rule, capped at the prototype's scale limit of 8.
- `kernel/src/console.rs:178` (`gr_update`) packs a pixel as the 32-bit value `r << 16 | g << 8 | b` when the frame buffer is BGR, which is bytes `b, g, r, 0` in memory, and the reverse for RGB. The prototype writes the same bytes.
- `kernel/src/font.rs` is the 8x8 font converted from `Kernel/FontStd.HC` (original source): one `U64` per character, byte 0 the top row, bit 0 the leftmost pixel. The prototype reads it in that order. `kernel/src/console.rs:279` draws the same glyphs into the compatibility image.

`kernel/src/console.rs` remains the owner of all frame buffer writes in the kernel. The prototype does not change it, `boot.rs`, or any other kernel file.

## Limits

| Limit | Value | Behaviour |
|---|---|---|
| Width, height and stride | 1 to 8192 pixels; stride at least the width | Otherwise `Surface::new` returns an error before allocating. |
| Pixel buffer, padding included | 64 MiB (`stride * height * 4`, checked multiplication) | A larger request returns an error before allocating. With the dimension limit, the multiplication cannot overflow on a 64-bit host; the checked form stays for other targets. |
| Allocation | `Vec::try_reserve_exact` | An allocation failure is returned as an error, not a panic. |
| Rectangle and text positions | any `i64`, including negative, beyond the surface, and `i64::MIN` or `i64::MAX` | Clipped to the surface with saturating arithmetic. Nothing outside the visible pixels is written, including stride padding. |
| Text scale | 1 to 8 | A scale outside this range is a programming error and panics in this prototype. |
| Presentation scale | largest whole factor that fits, at most 8 | A frame buffer smaller than the image returns an error. |

## Text coverage and fallback

Text is drawn from the existing 8x8 font only. Printable ASCII, U+0020 to U+007E, is drawn with its own glyph. A line feed starts a new line at the starting column. Every other character, including control characters, tabs, Latin-1 letters such as U+00E9 and CJK characters such as U+4E2D, is drawn as `?`, and `draw_text` returns how many characters fell back.

The font also holds TempleOS glyphs for codes 0x80 to 0xFF, but those codes are not Unicode code points, so the prototype does not map any character to them. `Kernel/FontCyrillic.HC` exists in the original but is not used.

Not implemented: shaping, combining marks, bidirectional text, fonts larger than 8x8 or proportional fonts, any Unicode coverage beyond ASCII, a fallback font, antialiasing, and accessibility (screen reader output, contrast or size preferences). The font and toolkit choice for AD11 is still open and must be recorded in section 10 of the main plan with evidence, as [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) requires. UTF-8 decoding of the input string is all that this prototype does with Unicode.

## Cases rendered

The program draws one test scene: a background, a rectangle crossing the top-left corner, one crossing the bottom-right corner, one wholly off the right edge, one with extreme coordinates, text that starts left of the surface, text that runs off the right edge, text cut by the bottom edge, and a line of fallback characters. It renders the scene directly at three surface sizes and text scales, then renders it on a 640x480 image and presents that image onto three frame buffers.

| Case | Size | Stride (pixels) | Byte order | Scale |
|---|---|---|---|---|
| `scene-640x480-s640-Rgb-x1` | 640x480 | 640 | RGB | text 1 |
| `scene-640x480-s640-Bgr-x2` | 640x480 | 640 | BGR | text 2 |
| `scene-1024x768-s1056-Bgr-x3` | 1024x768 | 1056, 32 pixels of padding | BGR | text 3 |
| `present-1280x800-s1280-Bgr-x1` | 1280x800 | 1280 | BGR | presentation 1 |
| `present-1920x1080-s1984-Rgb-x2` | 1920x1080 | 1984, 64 pixels of padding | RGB | presentation 2 |
| `present-2560x1600-s2560-Bgr-x3` | 2560x1600 | 2560 | BGR | presentation 3 |

Stride padding is filled with the byte 0xA5 when a surface is created. Every case checks afterwards that the padding still holds only that byte.

## Tests

The tests run the prototype's own functions:

- `channel_order`: the same colour gives bytes `r, g, b, 0` on an RGB surface and `b, g, r, 0` on a BGR one, and both decode to the same PPM pixel.
- `rejected_sizes_allocate_nothing`: zero sizes, sizes above 8192, a stride below the width, `usize::MAX` heights and strides, and an 8192x8192 surface (256 MiB, within the dimension limit but over the byte limit) are rejected before allocation. The largest accepted square, 4096x4096 (exactly 64 MiB), is accepted. That is the largest allocation in the test run; 4096x4097 is rejected.
- `clipping_and_padding`: exact pixel counts for rectangles that cross an edge, lie wholly outside, have negative size or use `i64::MIN` and `i64::MAX`, plus a padding check on a surface with a 20-pixel stride and 16-pixel width.
- `text_matches_font_and_clips`: the lit pixels of `A` match the font's bits and its second row matches `0x66` with bit 0 on the left; scale 2 lights four times as many pixels; a glyph half left of the surface keeps only its right four columns; text at extreme positions draws nothing; four non-ASCII or control characters are counted as fallback.
- `present_scales_and_centres`: a 4x3 image on a 13x10 frame buffer with a 16-pixel stride is scaled by 3 at the expected place, written in BGR byte order, without touching padding; a frame buffer smaller than the image is refused.
- `golden_hashes`: the FNV-1a 64 hashes of every case's whole buffer (padding included) and of its PPM match the values below, and every case's padding is intact.

`mutants.py` builds seven changed copies and requires the tests to fail on each: BGR written as RGB, clipping that skips the first row and column, a line address that ignores the stride, no byte limit, no stride check, glyph bits read mirrored, and presentation shifted one pixel.

## Commands and measured results

Run from the repository root with `rustc`, `rustfmt` and `clippy-driver` from `%USERPROFILE%/.cargo/bin` on `PATH`. Measured on 2026-12-08 on Windows 11 with rustc 1.100.1 and the system Python.

```sh
mkdir -p target/ad11
rustc --edition 2021 --test tools/prototypes/ad11/ad11.rs -o target/ad11/ad11-test.exe
target/ad11/ad11-test.exe
rustc --edition 2021 -O tools/prototypes/ad11/ad11.rs -o target/ad11/ad11.exe
target/ad11/ad11.exe target/ad11
py -I tools/prototypes/ad11/mutants.py
rustfmt --edition 2021 --check tools/prototypes/ad11/ad11.rs
mkdir -p target/ad11/clippy
clippy-driver --edition 2021 -D warnings tools/prototypes/ad11/ad11.rs -o target/ad11/clippy/ad11.exe
clippy-driver --edition 2021 -D warnings --test tools/prototypes/ad11/ad11.rs -o target/ad11/clippy/ad11-test.exe
py -I -m py_compile tools/prototypes/ad11/mutants.py
```

The test binary reports `test result: ok. 6 passed; 0 failed` in about 1 second. The render program finishes in about 0.15 seconds and prints:

```
scene-640x480-s640-Rgb-x1 buf=6ef951f51f482fdf ppm=7d28bb36d7ceb8f9 padding=ok
scene-640x480-s640-Bgr-x2 buf=aa7f333f8284dcbd ppm=d84862ac0ff21461 padding=ok
scene-1024x768-s1056-Bgr-x3 buf=30673648062fc02b ppm=b612a5339a823059 padding=ok
present-1280x800-s1280-Bgr-x1 buf=117bed9c92717973 ppm=0bbd15d984a6d0c8 padding=ok
present-1920x1080-s1984-Rgb-x2 buf=a4d601d83fbc40ed ppm=001cb6a9f502cd5c padding=ok
present-2560x1600-s2560-Bgr-x3 buf=569f604474ad06fb ppm=5bfeccf9c1b607b9 padding=ok
```

It writes one binary PPM per case into `target/ad11/`. Both `clippy-driver` lines finish without warnings. `mutants.py` prints `original: pass` and `caught` for each of the seven mutants, in about 12 seconds; its `no-byte-limit` mutant allocates 256 MiB while it runs. The hashes are the evidence; the PPM images are for inspection by eye only.

No Cargo command, kernel build, kernel gate, QEMU boot or reference-machine run applies to this host prototype, and none was run for it.

## Required before AD11 is accepted

The prototype answers none of the following. Each needs the real service and its own validation:

1. GOP mode selection before `ExitBootServices`: enumerate the modes, choose a resolution and a supported pixel format by a documented rule, set it, and log the result. Handle `PixelBitMask` and `PixelBltOnly` explicitly; today `boot.rs` refuses them. Keep the compatibility profile's 640x480 image and `console.rs` path separate and unchanged.
2. Kernel tests under QEMU at two or more GOP resolutions (OVMF's mode list, or QEMU display options) and with a padded stride, checking the logged geometry and rendered output through screenshots compared by hash.
3. The modern profile boundary (#37) and the application ABI (#36): who owns a surface, how its memory is mapped and limited per process, and how drawing requests are validated. This prototype's `Surface` is an in-process host structure, not that interface.
4. Redraw scheduling, damage tracking and composition, which AD11 requires and the prototype leaves out.
5. The font and text decision: a font format, Unicode coverage beyond ASCII, a fallback font, shaping if any, and accessibility, recorded in section 10 of the main plan with evidence and with dependency approval where a crate or font file is involved.
6. The kernel gates once kernel code changes: `cargo build --target x86_64-unknown-uefi`, `cargo clippy -p kernel --target x86_64-unknown-uefi`, `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py`.
