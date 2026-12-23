# AD12: anti-aliased text and the look of the modern desktop

Status: issue #295 (`AD12-look`). Implemented and tested: anti-aliased text in two faces and rounded, shaded shapes in the window service, the panel, the launcher, the shared widgets `desktop::ui`, the terminal and the editor of the modern profile, with a fallback to the 8x8 font. The dependency decision is D18 and the design decision is I83, both in section 10 of [RustPort-Plan.md](RustPort-Plan.md). The window service is described in [AD11-Windows.md](AD11-Windows.md) and the shell in [AD12-Shell.md](AD12-Shell.md); their rules all still hold. The compatibility profile's 640x480, 16-colour display does not use any of this (decision 4).

## Fonts

| File | Face | Licence |
|---|---|---|
| `tools/fonts/Sans.TTF` (20,084 bytes) | DejaVu Sans, proportional: labels, buttons, lists, titles, the panel | DejaVu fonts licence: Bitstream Vera Fonts licence and Arev Fonts licence, DejaVu changes in the public domain; `tools/fonts/LICENSE-DejaVu.txt` |
| `tools/fonts/Mono.TTF` (13,480 bytes) | DejaVu Sans Mono, monospace: text fields, the terminal, the editor | The same |

Both are cut to printable ASCII (U+0020 to U+007E) without hinting by `py -I tools/scripts/make_fonts.py <dir>`, from the DejaVu 2.x files that matplotlib ships. The licence allows redistribution and modification of fonts whose names contain neither "Bitstream" nor "Vera"; the cut keeps the DejaVu names. The cut also keeps every name record, so each file carries its copyright notice (name 0) and the full licence text (name 13); `LICENSE-DejaVu.txt` stays in the repository. Its text also ships in the [licence notices](Distribution.md#licence-notices) of every image.

The NVMe installer copies both files, when the boot volume it runs from has them, to `\Fonts\` of the installed disk's ESP, together with the kernel and the RAM disk image (I89, [P7-Install.md](P7-Install.md)), so a modern boot from an installed disk draws with them. `test_install.py` boots such a disk in the modern profile and checks that both faces log "loaded".

The kernel reads `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF` of the boot volume in the modern profile, before `ExitBootServices`, at most 1 MiB each (`desktop::look::FONT_MAX`), as it reads `Display.TXT`. `run_kernel.py` puts the repository's fonts there for every boot that sets a profile (`boot_fonts` replaces them). Applications embed the same two files with `include_bytes!`, so they draw with them whatever the boot volume holds.

## Text

`desktop::look` draws with `fontdue` (D18) at 13 logical pixels, in lines of 16 (`LINE`) with the baseline 12 below the line's top. A logical pixel is `k` by `k` screen pixels, so the window service draws its frames, titles and shell at the screen's resolution: at scale 2 the faces are rasterized at 26 pixels, not doubled. Window contents stay logical pixels of the application, which composition doubles at scale 2 (AD11-Windows).

- The proportional face advances by each glyph's width without kerning. A label is cut where the next glyph would pass its width.
- The monospace face is laid out in cells of 8 logical pixels (`CELL`), each glyph centred in its cell, so every column computation of the text field, the terminal and the editor (pointer to column, selection bands, the cursor) is that of the 8x8 font before.
- Coverage is printable ASCII, as in AD11-Display: every other byte is drawn as `?`. There is no shaping and no other script.
- Each glyph's coverage is blended over the pixel below it (`look::mix`), in both byte orders of the frame buffer.

Bounds (I57, I58): a glyph is rasterized on first use and kept in a cache of at most 8 sets (a face at a scale) and 2 MiB of coverage; past either the cache starts again empty, so new sizes cost time, never memory. Both faces at scale 8, the largest, take less than half of it. A face whose glyph at 13 pixels is wider or higher than 4 em is refused when it is parsed (a damaged `unitsPerEm` parses but makes every glyph megabytes), and a glyph over 4 em at its scale is never rasterized, so no one glyph exceeds about 170 KiB of coverage even at scale 8.

The kernel rasterizes nothing during composition: `Desk::set_look` calls `Look::warm`, which rasterizes every printable character of both faces and the corners the desk draws at the screen's scale, at start-up on the boot stack. Composition runs in the timer tick on the kernel stack of the process it interrupted, 32 KiB since #752. The rasterizers' frames overflowed it when it was 16 KiB (a double fault in `__rust_probestack` before this rule); whether they fit in 32 KiB is not measured. After `warm` the cache is frozen: a glyph or corner it lacks is left out (text stops, a corner is square), never rasterized, and nothing is evicted. The host test `warm_fills_the_cache` checks both. Composition also skips each window, with its shadow, and each shell box that lies outside the damaged area. Applications rasterize lazily on their own stacks. A font file is refused before it is parsed when it is empty or larger than 1 MiB. Corner masks are kept for at most 8 radii, each at most 64 pixels.

## Fallback

A face falls back to the 8x8 font of `klib/src/font.rs`, scaled and centred in the same lines and cells, when its file is missing, larger than 1 MiB, not a TrueType font, lacks the ink of a printable ASCII character (a cut or damaged file usually does), or has a glyph over 4 em. The layout is the same either way. The kernel logs, once at start-up, one line per face:

```
modern font: Sans.TTF loaded, 20084 bytes
modern font: Mono.TTF missing; 8x8 fallback
```

The reason is the loader's (`is too large`, `cannot be read`) or the parser's (`missing`, `larger than 1 MiB`, `not a TrueType font`, `lacks a printable ASCII character`, `has a glyph over 4 em`). Nothing else changes: the windows, the shell and the applications work as with the fonts.

The boot volume is trusted like the kernel image on it: whoever can replace the font can replace the kernel. The parser still faces damaged files; the host test `corrupt_fonts_do_not_panic` loads and draws 200 files with eight random bytes changed and every 997th truncation of the sans face without a panic.

## Design

| Part | Look |
|---|---|
| Desk | The [default wallpaper](#wallpaper-gui45) in the Eve session. Without it, and in high contrast, a vertical gradient from `0x334766` at the top to `0x0F131B` at the bottom, one colour a line |
| Windows | Placed centred above the panel, each next one 24 logical pixels lower right, eight in a cycle, at least 8 from the top left. A frame with corners rounded to 8 pixels, a title bar of 24 with the title in the proportional face, a border of 3, and a soft shadow of 8 rings, 2 pixels lower. The focused window has a lighter frame (`0x2E3546`) and title bar (`0x3B4560`), bright title text and a 1-pixel accent line (`0x5B9BFF`) under its title bar; the others `0x242934`, `0x2A303B` and dim text. So the focus differs in shape as well as colour |
| Pointer | A black-edged white arrow in a square of 16 logical pixels |
| Panel | 28 logical pixels high in `0x161A22` with a 1-pixel top edge; `Apps`, the task buttons and `Agent` are rounded widgets 20 pixels high; the focused window's task has a 2-pixel accent bar under it; the notice is dim text right-aligned before `Agent` |
| Launcher and agent area | Boxes above the panel with the widgets' outline; the launcher's title `Applications` is dim, its rows 16 pixels high |
| Widgets (`desktop::ui`) | Background `0x232834`, text `0xE8EAEE`, disabled text `0x7C8494`, fields `0x151920`, selection `0x2C5A9E` (`0x3A4250` without the focus). Corners rounded to 4 pixels with a `Look`. The focus indicator is a 2-pixel accent outline (`0x5B9BFF`), against a 1-pixel `0x3E4553` outline without the focus, so it differs in shape as well as colour |
| Terminal, editor | Windows of 640 by 400 logical pixels; the scrollback, the text area and the fields use the monospace face in rows of 16 |

Rounded corners: `tiny-skia` (D18) fills a circle of the radius into a mask, and the top-left quarter of it gives each corner's coverage; straight runs are plain fills. A canvas without a `Look` (the host tests of the widgets) draws square corners and the 8x8 font. A radius is cut to half the shorter side; in the kernel, after the cache is frozen, such a cut radius was not warmed, so a widget narrower or lower than twice its radius (8 pixels) gets square corners.

Redraws stay damage-based: a window's damage includes its shadow, the pointer's its square, and composition redraws only the damaged area, the gradient included.

## Wallpaper (GUI45)

`desktop/src/win/wallpaper.rs` draws [TempleOS-wallpaper.svg](art/TempleOS-wallpaper.svg) with `tiny-skia` (D18) once at start-up, at the screen's own resolution, so it is sharp at every size and no image file or decoder is needed. It covers the screen and is cut equally at the two sides that do not fit. The module holds the picture's paths and colours; a change to the SVG must be repeated there. The word is stored as outlines of DejaVu Sans Bold, so it does not depend on a font. `WALLPAPER_PPM=<file> cargo test -p desktop write_ppm -- --ignored` writes the picture for a comparison with a browser.

The kernel draws it on the boot stack for the installed and the live session and logs `modern wallpaper: <w>x<h> in <n> ms`. The picture keeps 4 bytes a pixel. When that memory and 16 MiB beside it are not there the kernel logs `modern wallpaper: no memory; gradient`. High contrast keeps the plain desk. Test sessions from `Run.TXT` keep the gradient. There is no setting to choose another picture yet.

## Themes (GUI33)

The colours above are the dark theme with the blue accent, the default. `desktop::ui::Palette` holds every colour of the widgets and of `desktop::win`'s frames, title bars, desk gradient, panel and lit buttons. `ui::palette(theme, accent)` builds it, and `ui::pal()` returns the palette of the calling process's current theme. Every widget and the window service draw through `pal()`. The constants `ui::BG` to `ui::EDGE` and `ui::DARK` remain the dark palette for tests and fixtures.

| Theme | Store value | Look |
|---|---|---|
| Dark | `dark` | The palette above, colour for colour |
| Light | `light` | Background `0xF2F3F5`, text `0x1D2129`, white fields, a pale desk gradient and panel |
| High contrast | `high-contrast` | Black background, desk and panel, white text and outlines, a white focused frame, grey `0xC8C8C8` disabled text |

The accent (`blue`, `green`, `orange` or `purple`) sets the selection and focus colours. Each theme has its own pair per accent, so selected text stays readable. `cargo test -p klib --lib ui` checks every combination. Text on the background, fields, selections, panel and focused title bar meets 4.5:1, or 7:1 in high contrast. Dim text meets 4.5:1 on the background, fields, active and idle selections, idle title bar and panel. Dark keeps its earlier dim text, which meets only 3:1 and only on the background. The Logs fault and heading colours (`fault`, `heading`) meet the text ratio on fields. The focus outline meets 3:1 against what it surrounds. Focus colour used as text, such as the key list's keys, is held only to that 3:1.

The kernel sets the desk's theme from the [settings store](AD12-Shell.md#settings-gui28) before the first frame and after each committed change, and then repaints the whole desk. Applications keep their own palette. Each one that draws with `ui` reads the store at start and on event 7 with `ui::load_theme(tos::settings_get)`, and redraws when that returns true. The terminal's scrollback, SGR colours, selection, focus and edge colours stay dark in every theme, while its tabs and fields follow it.

## Building an application with it

An application that draws with the widgets includes `klib/src/font.rs`, `display.rs` (the `Surface` a canvas draws on), `look.rs` and `ui.rs` with `#[path]` and passes the guest build of `fontdue` and `tiny-skia` to `rustc`. Cargo builds them as `klib`'s dependencies:

```sh
cargo build -p klib --release --target x86_64-unknown-none --message-format=json
```

`test_ad6_memory.look_args()` reads that output and returns `--extern fontdue=<rlib> --extern tiny_skia=<rlib>` and one `-L dependency=<dir>` for each crate built, which the AD12 tests add to their `rustc` lines. The application makes one `look::Look` from the embedded fonts and draws with `Canvas::new(px, w)?.styled(&mut look, 1)`. The faces add about 0.6 MB to a debug build of an application.

## Tests

- `cargo test -p klib --lib look`: `warm_fills_the_cache`; `known_string_bounds_and_coverage` renders `Hello, desk` in both faces at scales 1 and 2 and checks the width it returns, the ink's bounding box (inside the cells, the cap height above the baseline, the comma below it), fully covered and partly covered pixels, and the 8x8 fallback drawn centred in the same line; `faces_load_and_fall_back` (missing, damaged, too large); `corrupt_fonts_do_not_panic`; `width_limit_and_cache_bound` (every printable character in both faces at scales 1 to 8 within the cache's bounds); `rounded_corners_and_shadow`.
- `cargo test -p klib --lib win`: placement, the palette of the title bars, the accent line, the gradient and the panel, and composition by damage equal to a full composition with the faces at scales 1 and 2. `theme_change_repaints_desk` switches to light at both scales and back to the unchanged dark palette.
- `test_gui33_themes.py` checks light green, an offset change, a failed theme write, high contrast and a return to dark on one installed C at scales 1 and 2. It checks both files, event counts, desk and panel pixels and screen hashes. The [previous-kernel option](Commands.md) exercises the offset change with GUI32.
- `test_ad11_windows.py`: the second boot has a damaged `Sans.TTF` and no `Mono.TTF`; it logs both fallbacks and passes W1 to W3.
- `test_install.py`, step 5: an install whose boot volume has the fonts and `\EFI\TOS\PROFILE.TXT` `modern`; `check_install.py` finds both fonts on the installed ESP byte-identical to the source's, and the installed disk alone boots the modern profile with `modern font: Sans.TTF loaded, 20084 bytes` and `modern font: Mono.TTF loaded, 13480 bytes`.
- `test_ad12_shell.py`, `test_ad12_editor.py`, `test_ad12_terminal.py` at scales 1 and 2: besides their logs and the screen hashes, the desk's gradient and the panel's colour, anti-aliased text in the panel, the editor and the terminal (white and at least eight shades), the terminal's red error line and the field's accent outline after a resize.

## Limitations

- Application windows are logical pixels, doubled at scale 2, so their text is softer there than the window service's own; drawing contents at the screen's resolution needs a change of the window calls.
- Printable ASCII only, no kerning and no shaping; titles are still `win <id> proc <pid>`.
- The faces are rasterized with software floating point (`x86_64-unknown-uefi` and `x86_64-unknown-none` have no SSE), once per glyph and scale thanks to the cache.
