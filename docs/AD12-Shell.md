# AD12: desktop shell and shared widgets

Status: issue #50 (`AD12-shell`), in progress. Implemented and tested on the host: the shared widget set `klib::ui`. The panel, launcher, task list, agent-panel placeholder and clipboard calls are not implemented yet. The window service the shell builds on is described in [AD11-Windows.md](AD11-Windows.md).

## Shared widgets

`klib::ui` is one widget set for the kernel's shell and for applications. It needs only `alloc` and the 8x8 font `klib::font`, and it calls nothing: a widget returns what the user asked for and its owner performs it. The kernel uses it as `klib::ui`; an application includes `klib/src/font.rs` as `font` and `klib/src/ui.rs` as `ui` with `#[path]`, next to the SDK `tools/sdk/tos.rs`, and draws into the pixels it passes to `window_draw`.

| Item | Behaviour |
|---|---|
| `Canvas` | Rows of `0xRRGGBB` pixels. `fill`, `outline` and `text` clip every write to the canvas, so a widget never draws outside its window's content. A `Rect` cuts its position and size to 2^24 in magnitude, so no rectangle makes the widgets' arithmetic overflow |
| Focus indicator | `Canvas::chrome` draws a widget's background and outline: a 2-pixel outline in `FOCUS` (amber) with the keyboard focus, a 1-pixel outline in `EDGE` (grey) without it. The two differ in shape as well as colour, so a monochrome capture still shows the focus |
| `button` | A button with its text from the left; disabled text is grey. `activates(code)` is true for Enter and space; the owner ignores it for a disabled button |
| `next_focus` | The focus order: the next enabled widget after the current one (before it with `back`), wrapping, skipping disabled ones. Owners bind it to Tab and Shift+Tab |
| `List` | Rows of text in a scroll container: Up and Down move the selection and scroll it into view, Enter or space return it, a click selects and returns the row under it. The selected row is blue with the focus and grey without it; a 2-pixel scroll bar shows the visible part when the rows do not fit; an empty list shows `(empty)`. Its rectangle must be at least 16 pixels high to hold a row |
| `TextField` | One line of printable ASCII up to a fixed length. Printable keys type, Backspace deletes the selection or the byte before the cursor, Left and Right move and with Shift select, Ctrl+A selects all; the field scrolls to keep the cursor visible. The owner passes it every pointer event of the window: a left press inside puts the cursor under the pointer and moving with that press held selects, while a press that began elsewhere changes nothing until it is released. The selection is drawn blue, and the cursor, an amber bar, only with the focus |

The clipboard actions of `TextField::key`: Ctrl+C with a selection returns `Edit::Copy` with the selected bytes; Ctrl+X with a selection returns `Edit::Cut`, and the owner calls `delete_selection` only after the copy succeeded, so a refused copy loses nothing; Ctrl+V returns `Edit::Paste`, and the owner reads the clipboard and calls `insert`, which replaces the selection, drops bytes that are not printable ASCII and stops at the length bound. Without a selection, copy and cut return nothing and the clipboard keeps its content.

`klib::win` takes its key codes (`K_UP`, `K_DOWN`, `K_LEFT`, `K_RIGHT`) and modifier bits (`SHIFT`, `CTRL`, `ALT`) from `klib::ui`, so the events a window reads are the codes the widgets expect. Ctrl with a letter arrives as the letter with the `CTRL` bit, which is what `TextField` matches.

## Tests

`cargo test -p klib --lib ui`: clipping of fills, text and widgets hanging off every side, extreme rectangles, and short widgets that would put text over their neighbours; Ctrl+C decoded by `klib::win::Keys`; text against the font's bits; the focus indicator's shape and the disabled colour; the focus order with disabled widgets; list keys, scrolling, clicks, cut selections, the empty state and the drawn selection and scroll bar; text field typing, selection, copy, cut, paste with filtering and the length bound, Backspace, Enter, scrolling, pointer selection and a drag that began outside the field.
