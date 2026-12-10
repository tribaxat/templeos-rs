# AD11: windows, focus and input

Status: issue #49 (`AD11-windows`). The hardware-free window service is implemented and tested on the host: `klib::win`, with the clip area and the scaled copy it adds to `klib::display::Surface`. The kernel's part (the system calls, the PS/2 input of the modern profile, composition onto the frame buffer) and its QEMU test are not implemented yet; until they are, no application can open a window. The display it builds on is described in [AD11-Display.md](AD11-Display.md).

## The desk

`klib::win::Desk` holds the windows of one screen. Geometry is in logical pixels: the screen of `W` by `H` pixels at the scale `s` of `display::ui_scale` is `W / s` by `H / s` logical pixels, and composition draws each logical pixel, window contents included, as an `s` by `s` square. An application therefore draws the same pixels at every resolution, and the text of the frames grows with the scale.

A window has an owner (the kernel's process id), an id numbered from 1 in creation order, a frame position and a content of `w` by `h` pixels of `0xRRGGBB` held by the desk. The frame adds a border of 3 logical pixels on the left, right and bottom and a title bar of 12 on top, which shows `win <id> proc <owner>` in the 8x8 font, cut to the width. A new window is placed in a cascade (16, 40, 64 and so on, repeating after eight), on top of the others, and takes the focus.

| Limit | Value | Behaviour |
|---|---|---|
| Content width and height | 1 to 2,048 logical pixels | `create` returns `E_INVAL` outside it, before anything is allocated |
| Windows | 4 per owner, 16 in all | `E_LIMIT` |
| Content pixels of all windows | 4 Mi pixels (16 MiB) | `E_LIMIT`; a 2,048 by 2,048 window takes all of it |
| Heap | reserved with `try_reserve_exact` | `E_LIMIT` when it fails; a resize that cannot allocate changes nothing |
| Events queued per window | 64 | A further key or pointer event is dropped; a focus or resize event takes the place of the oldest key or pointer event. Drops are counted |
| Resize | from 16 by 8 (or the current side, if smaller) up to 2,048 a side | Clamped; a size past the pixel bound is refused and nothing changes |

`draw` copies a rectangle of pixels into a content. It returns `E_INVAL` and changes nothing when the rectangle is not wholly inside the content (with checked arithmetic, so huge values cannot wrap) or the pixel count is not exactly its width times its height. This is the malformed-surface rule: a bad draw affects neither its own window nor any other.

## Focus, keyboard and pointer

The desk keeps a stacking order and at most one focused window, which is always on top. A focus change queues `Focus(false)` to the window that loses it and `Focus(true)` to the one that gains it. Closing a window passes the focus to the top window left.

`Keys` decodes the i8042's translated scan-code set 1 into key presses: printable ASCII, tab, line feed, backspace and escape through `klib::kbd::scan_code2char`, with Shift; the four arrows as `K_UP`, `K_DOWN`, `K_LEFT` and `K_RIGHT`; Shift, Ctrl and Alt as modifier bits. Releases, the fake shifts around extended keys and keys without a code produce nothing.

| Input | Effect |
|---|---|
| Alt+Tab | The bottom window comes on top with the focus, so repeated presses visit every window |
| Alt+arrow | Moves the focused window by 8 logical pixels |
| Alt+Shift+arrow | Resizes the focused window by 8 logical pixels |
| Any other key | A `Key` event to the focused window |
| Left press on a title bar | Raises and focuses the window; moving the pointer moves it until the release |
| Left press on the right or bottom border | Raises and focuses; moving the pointer resizes the content until the release |
| Left press in a content | Raises and focuses; the window gets `Pointer` events, also outside its content, until the release |
| Other presses on a window | Raise and focus it |
| Pointer motion without a press | A `Pointer` event to the topmost window whose content is under the pointer, without changing the focus |

A move keeps the title bar on the screen (at least 24 logical pixels of the frame across, the title bar below the top edge). A resize keeps the content from the top left, makes the new part black and queues `Resize`. Pointer events are in content coordinates with the buttons held (bit 0 left, bit 1 right, bit 2 middle); a pointer event replaces a queued last one with the same buttons, so motion costs one queue entry; a press and the motion after it before the window reads them arrive as one event at the latest position. A resize replaces a queued resize, so the size read last is the current one.

An event is copied out as a record of four little-endian `u32`: the kind (1 key, 2 pointer, 3 focus, 4 resize) and its fields: key code and modifiers; x and y (as two's-complement `i32`) and buttons; 1 or 0; width and height.

## Composition and damage

Every change records the logical area it touched. `compose` takes that area once, scales it to the screen, sets it as the surface's clip area (`Surface::set_clip`) and redraws all of it: the background, each window from the bottom up (frame, title bar in the focused or the idle colour, title, content through `Surface::blit`), then the pointer, a 6 by 6 square. Nothing outside the area is written. The host test composes after each of five groups of changes and compares the result with one composition of the whole screen, at scales 1 and 2, by hash; it also checks content, title bar and background pixels at their computed places.

## Tests

`cargo test -p klib --lib win`: the creation limits and the pixel bound; malformed draws that change nothing, including overflowing rectangles; focus events, Alt+Tab, keyboard moves and resizes with their clamps; the scan-code decoder; pointer focus, title-bar moves, border resizes, content events while held and hover events; the queue bound and closing with a grab and the focus; composition by damage against a full composition; the event record. `cargo test -p klib --lib display` adds `clip_and_blit`.
