# AD11: windows, focus and input

Status: issue #49 (`AD11-windows`). Implemented and tested: the hardware-free window service `klib::win` on the host, and in QEMU boots of the modern profile the window calls of protected processes, the polled PS/2 keyboard and mouse, and composition onto the frame buffer (`kernel/src/proc/window.rs`), tested by `tools/scripts/test_ad11_windows.py` at two resolutions and scales. Decision I67 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The display it builds on is described in [AD11-Display.md](AD11-Display.md); the calls extend the protected-process contract of [AD6-Process-Contract.md](AD6-Process-Contract.md), whose rules all still hold.

## The desk

`klib::win::Desk` holds the windows of one screen. Geometry is in logical pixels: the screen of `W` by `H` pixels at the scale `s` of `display::ui_scale` is `W / s` by `H / s` logical pixels, and composition draws each logical pixel, window contents included, as an `s` by `s` square. An application therefore draws the same pixels at every resolution, and the text of the frames grows with the scale.

A window has an owner (the kernel's process id), an id numbered from 1 in creation order, a frame position and a content of `w` by `h` pixels of `0xRRGGBB` held by the desk. The frame adds a border of 3 logical pixels on the left, right and bottom and a title bar of 24 on top, which shows the window's title in the proportional face of [AD12-Look.md](AD12-Look.md), cut to the width, and at its right a close button of 18 logical pixels, a cross that turns white on red under the pointer (GUI3, I97); a frame narrower than 54 has none, so its title bar can still be grabbed, and the button is not red while a press is held. Left of it, on frames at least 72 wide, a maximise button shows a square, or two overlapping squares while the window is maximised (GUI5, I100). A title is 1 to `TITLE_MAX` (64) bytes of printable ASCII (`Desk::set_title`, GUI1, I94); the kernel gives a new window its application's name, and a window without a title shows `win <id> proc <owner>`. Its task button in the panel shows the title too, cut to the button (`win <id>` without one). A new window is placed centred above the panel, each next one 24 logical pixels lower right (eight in a cycle, at least 8 from the top left), on top of the others, and takes the focus.

| Limit | Value | Behaviour |
|---|---|---|
| Content width and height | 1 to 2,048 logical pixels | `create` returns `E_INVAL` outside it, before anything is allocated |
| Windows | 4 per owner, 16 in all | `E_LIMIT` |
| Content pixels of all windows | 4 Mi pixels (16 MiB) | `E_LIMIT`; a 2,048 by 2,048 window takes all of it |
| Heap | reserved with `try_reserve_exact` | `E_LIMIT` when it fails; a resize that cannot allocate changes nothing |
| Events queued per window | 64 | A further key or pointer event is dropped; a focus, resize or close event takes the place of the oldest key or pointer event. Drops are counted |
| Resize | from 16 by 8 (or the current side, if smaller) up to 2,048 a side | Clamped; a size past the pixel bound is refused and nothing changes |

`draw` copies a rectangle of pixels into a content. It returns `E_INVAL` and changes nothing when the rectangle is not wholly inside the content (with checked arithmetic, so huge values cannot wrap) or the pixel count is not exactly its width times its height. This is the malformed-surface rule: a bad draw affects neither its own window nor any other.

## Focus, keyboard and pointer

The desk keeps a stacking order and at most one focused window, which is always on top. A focus change queues `Focus(false)` to the window that loses it and `Focus(true)` to the one that gains it. Closing a window passes the focus to the top window left.

`Keys` decodes the i8042's translated scan-code set 1 into key presses: printable ASCII, tab, line feed, backspace and escape through `klib::kbd::scan_code2char`, with Shift; the four arrows as `K_UP`, `K_DOWN`, `K_LEFT` and `K_RIGHT`; Shift, Ctrl, Alt and the Windows key (Super, extended `0x5B` and `0x5C`) as modifier bits; F4 as `K_F4` (0x104), for Alt+F4, which an application that gets it alone may ignore. The left and right key of each pair are tracked apart, so releasing one leaves the bit set while the other is held. Releases, the fake shifts around extended keys and keys without a code produce nothing. The keyboard's overrun code (`0xFF` after translation) releases every modifier, since a release may have been lost with it.

The desk's global keys are one table, `klib::win::GLOBAL_KEYS` (I95): a key whose modifiers are exactly those of an entry does its action and reaches no window. The window keys are below; the shell's are in [AD12-Shell.md](AD12-Shell.md).

| Input | Effect |
|---|---|
| Alt+Tab | The bottom window comes on top with the focus, so repeated presses visit every window |
| Alt+arrow | Moves the focused window by 8 logical pixels |
| Alt+Shift+arrow | Resizes the focused window by 8 logical pixels |
| Super+W, Alt+F4 | A `Close` event to the focused window (GUI3); nothing while a shell element has the focus |
| Super+Up | Maximises the focused window, or restores it when maximised (GUI5); nothing while a shell element has the focus |
| Any other key | A `Key` event to the focused window |
| Left press on the close button | Raises and focuses the window and queues `Close`; it grabs nothing |
| Left press on the maximise button, or a second left press on a title bar within 500 ms and 4 logical pixels of the first | Raises and focuses the window and maximises or restores it; it grabs nothing |
| Left press on the rest of a title bar | Raises and focuses the window; moving the pointer moves it until the release |
| Left press on the right or bottom border | Raises and focuses; moving the pointer resizes the content until the release |
| Left press in a content | Raises and focuses; the window gets `Pointer` events, also outside its content, until the release |
| Other presses on a window | Raise and focus it |
| Pointer motion without a press | A `Pointer` event to the topmost window whose content is under the pointer, without changing the focus |

Maximising (GUI5, I100) keeps the frame's place and the content's size, and makes the frame fill the screen above the panel: the content is the screen's width less 6 by its height less the panel, the title bar and the bottom border. Restoring puts back what was kept. Both are resizes, so the content is kept from the top left and the application gets `Resize`; a maximise that the pixel bound or the heap refuses changes nothing. A maximised window can still be moved and resized; it restores to the geometry kept at the maximise. The double click's time is the kernel's count of timer ticks taken in ring 3, so it runs slow during long system calls.

A move keeps the title bar on the screen (at least 24 logical pixels of the frame across, the title bar below the top edge). A resize keeps the content from the top left, makes the new part black and queues `Resize`. Pointer events are in content coordinates with the buttons held (bit 0 left, bit 1 right, bit 2 middle); a pointer event replaces a queued last one with the same buttons, so motion costs one queue entry; a press and the motion after it before the window reads them arrive as one event at the latest position. A resize replaces a queued resize, so the size read last is the current one; a close request replaces a queued one, so at most one waits.

An event is copied out as a record of four little-endian `u32`: the kind (1 key, 2 pointer, 3 focus, 4 resize, 5 close) and its fields: key code and modifiers; x and y (as two's-complement `i32`) and buttons; 1 or 0; width and height; none for close.

`Close` (GUI3, I97) is a request, not an action: the window stays until its owner closes the handle or ends. The application decides. The editor treats a request as Esc, so it asks about unsaved text first; the terminal and the agent panel end as on Ctrl+Q; an application that ignores kind 5 keeps its window.

## Composition and damage

Every change records the logical area it touched. `compose` takes that area once, scales it to the screen, sets it as the surface's clip area (`Surface::set_clip`) and redraws all of it: the desk's gradient, each window from the bottom up (shadow, rounded frame, title bar in the focused or the idle colour, title, close button, content through `Surface::blit`), then the pointer, an arrow in a square of 16; a window's damage includes its shadow. The look is described in [AD12-Look.md](AD12-Look.md). Nothing outside the area is written. The host test composes after each of five groups of changes and compares the result with one composition of the whole screen, at scales 1 and 2, by hash; it also checks content, title bar and background pixels at their computed places.

## Calls

Version 1 of the call table gains three numbers, and a fourth with GUI1; a version-1 application that does not use them sees no change. A window is named by a handle of class window, with the read right (events) and the write right (drawing), checked like every other handle (slot, generation, class, right): another process's window, a channel used as a window, a forged or closed value give `E_BADHANDLE`. Handles are not transferred in version 1, so only the creator reaches its window. Closing the handle closes the window; the end of the process, by exit, fault or cancellation, closes its handles and with them its windows, and the focus passes on.

| No. | Call | Meaning |
|---|---|---|
| 25 | `window_create(w, h, out)` | A window whose content is `w` by `h` logical pixels, on top and focused; writes its handle (a `u64`) to `out`. `E_FAULT` for an `out` the caller cannot write, checked first; `E_LIMIT` when the caller's handles are used up or a bound of "The desk" is reached; `E_INVAL` for a size out of range; `E_IO` when the modern profile has no screen |
| 26 | `window_draw(h, rect, ptr, len)` | Copies `len` bytes at `ptr`, pixels of `0xRRGGBB` in little-endian `u32`, line by line, into the rectangle `rect` names (four `u32`: x, y, width, height) of the content. The rectangle must lie inside the content and `len` be four times its pixels, else `E_INVAL`; this is checked against the window before the kernel allocates the copy, which is therefore bounded by the window's size. The pixels are copied once into kernel memory and then into the content, so nothing changes on any error (`E_FAULT` for an unreadable rectangle or pixel buffer, `E_LIMIT` when the kernel heap has no room). Needs the write right |
| 27 | `window_event(h, out)` | Copies the next event of the window as a 16-byte record to `out` and returns 1, or returns 0 when none is queued. It never blocks: an application yields and asks again. `E_FAULT` for an `out` it cannot write, checked before an event is taken. Needs the read right |
| 42 | `window_title(h, ptr, len)` | The `len` bytes at `ptr` become the window's title (GUI1, I94). `E_INVAL` unless `len` is 1 to 64, checked before anything is read, and the bytes are printable ASCII; `E_FAULT` for bytes it cannot read; the title is unchanged on any error. Needs the write right. A window starts with its process's application name: the installed name, or the `/Modern/Run.TXT` image's file name without directory and extension |

The SDK (`tools/sdk/tos.rs`) wraps them as `window_create`, `window_draw`, `window_event` and `window_title`, with the event kinds (`EV_CLOSE` 5 since GUI3), modifier bits and arrow codes as constants, and adds `yield_now`.

## Input and composition in the kernel

The modern profile routes no ISA interrupt, so the window service polls. At start-up, when the FADT reports an i8042, `kbd::modern_init` enables the keyboard and the mouse port with their interrupts off and translation on, selects scan code set 2 (translated to set 1), sets the mouse's defaults and enables its reports; it logs `modern input: PS/2 keyboard and mouse polled` or `absent`. Each timer tick taken in ring 3 (1 ms) reads at most 64 bytes from the controller: keyboard bytes go to `Keys`, mouse bytes are assembled into 3-byte packets (a byte without bit 3 set out of step is dropped) whose 9-bit motion, y negated, and three buttons go to `Desk::pointer`, one count to one logical pixel. USB input is not attached in this profile.

Composition runs in the tick too, at most every 16 ticks, once a window has been opened: until then the status screen of AD11-Display stays. The kernel composes the damaged area into the back buffer and presents that area (`display::compose`), so a process that spins without system calls does not stop input or drawing: the tick preempts it. A desk whose processes all block takes no tick, since the kernel waits for no interrupt in this profile; every window application of version 1 polls.

The kernel logs `win <id> open: proc <pid> <w>x<h>`, `win <id> title <text>` for the first title and each one set, `win <id> closed`, `win focus <id>` (0 for none) when the focus changes and `win <id> at <x>,<y> size <w>x<h>` when a window's geometry changes, checked at each tick. The supervisor may also write `screen`, which composes at once and logs `win screen hash <16 hex digits>`, the FNV-1a hash of the whole screen as `AD11-Display.md` defines it, and `ready <stage>`, which the kernel emits as the AD2 event `ready <stage>`; `counts <name>` adds the line `win counts <name>: windows <n> pixels <p>`.

## Scenario

`test_ad11_windows.py` boots the modern profile with five images in `/Modern/Run.TXT`: the supervisor `tools/fixtures/ad11/win_sup.rs`, the application `win_app.rs` as `a` and as `b`, the culprit `win_bad.rs` and the application as `spin`. a and b each open a 160 by 100 window (ids 1 and 2, at 16,16 and 40,40), paint it and report `ready <handle>`.

| ID | Scenario | Oracle |
|---|---|---|
| W1 | Malformed surfaces and isolation: the culprit gets b's handle value and calls `window_create` with 2,048 by 2,048 (the pixel bound, since a and b hold pixels), 0 by 5, 5 by 2,049 and 2^63 by 1; opens four 32 by 16 windows and a fifth; draws validly, with a length that is not four bytes a pixel, past the right edge, below the content, with x + w overflowing 32 bits, with w * h far too big, with an unmapped rectangle, pixels in the kernel half and unmapped pixels; draws with a forged handle, its standard-output channel and b's handle; asks for an event into unmapped memory, the kernel half and with b's handle; closes a window, draws with it and closes it again; opens another and reads its first event; sets its first window's title to `culprit`, then to 65 bytes, to nothing, with a control byte, with UTF-8, from unmapped memory, from the kernel half and with a length of 2^63, and sets titles with b's handle, its standard-output channel and a forged handle; then writes to a kernel address while it holds four windows | `windows.malformed`: the results are `E_LIMIT`, `E_INVAL` three times, success, `E_LIMIT`, 0, `E_INVAL` five times, `E_FAULT` three times, `E_BADHANDLE` three times, `E_FAULT` twice, `E_BADHANDLE`, 0, `E_BADHANDLE` twice, success and a focus event, then 0, `E_INVAL` four times, `E_FAULT` twice, `E_INVAL` and `E_BADHANDLE` three times; the titles logged are each window's image name (`WinApp`, `WinBad`) and `culprit` for window 3 only; the culprit ends with fault 14; its windows 3, 4, 5 and 7 are closed; the kernel's counts before and after it (frames, files, handles, channels, queued bytes, windows and pixels) are equal |
| W2 | Keyboard, focus, pointer, move, resize: with the spinner's window (id 8) focused and spinning without system calls, the host types `x`, Alt+Tab, `y`, Alt+Right, Alt+Down, Alt+Shift+Right; moves the mouse to 0,0 and then to b's content below a and clicks; drags b's title bar by 100,50 and its bottom right corner by 40,20; types `z` and `q`, waits, and types `q` | `windows.input`: b reports `keys zq focus +-+-+ press 57,93 size 200x120` and a `keys yq focus +-+-+ press none size 168x100`, and both exit 0; the log has `win 1 at 24,24 size 160x100`, `win 1 at 24,24 size 168x100`, `win 2 at 140,90 size 160x100`, `win 2 at 140,90 size 200x120`, `win 2 closed` and `win 1 closed` in that order |
| W3 | Scaling: W1 and W2 at the firmware's 1280x800 (scale 1) and with `Display.TXT` asking for 1920x1080 (scale 2) | The same results and geometry at both scales; after a and b end, the supervisor logs the screen's hash, and the screen dump at the end of the run has the frame buffer's size and that hash |

The spinner's window stays until the host ends the run; the supervisor waits for it forever. The host's timeout ends the run, as the screen dump needs; it is not a guest cancellation.

## Tests

`cargo test -p klib --lib win`: the creation limits and the pixel bound; malformed draws that change nothing, including overflowing rectangles; focus events, Alt+Tab, keyboard moves and resizes with their clamps; the scan-code decoder; pointer focus, title-bar moves, border resizes, content events while held and hover events; the queue bound and closing with a grab and the focus; composition by damage against a full composition; the event record; titles that are refused and change nothing, and a title change that redraws the frame and the task button; close requests from Super+W, Alt+F4 (with the F4 decoding) and the close button, none while the launcher has the focus, at most one queued and kept in a full queue, no button on a narrow frame, and the button's red under the pointer but not during a held press with composition by damage equal to a full one at scales 1 and 2; maximise and restore by Super+Up, the button and a double click, with a slow, distant or content second press that is no double click, a move and resize while maximised, nothing while the launcher has the focus, no button on a narrow frame, a maximise refused by the pixel bound, and the button's two drawings with composition by damage equal to a full one at scales 1 and 2. `test_ad12_terminal.py` maximises and restores the terminal by all three means at scales 1 and 2. `test_ad12_terminal.py` closes the terminal with a click on its close button, and `test_ad12_editor.py` sends the editor close requests by Super+W, Alt+F4 and a click on its close button, each at scales 1 and 2. `cargo test -p klib --lib display` adds `clip_and_blit`. `py -I tools/scripts/test_ad11_windows.py` runs W1 to W3 in two boots under `-accel whpx -cpu host` (`TOS_QEMU_ARGS_BASE` overrides); `test_ad6_memory.py`'s S3 also calls 25 to 27 with arguments on unmapped memory (`E_FAULT`, `E_BADHANDLE`, `E_BADHANDLE`). The runs and results of the gates are listed in the pull request.

## Limitations

- `window_event` never blocks; an application polls and yields. A blocking wait needs a wake-up from the tick.
- The polled PS/2 keyboard and mouse are claimed for QEMU's i8042 only (D16); no real controller has been tested.
- PS/2 only: the modern profile attaches no USB keyboard or mouse, and the mouse wheel and extra buttons are not read. A packet with an overflow bit is dropped.
- The controller is read only at ticks taken in ring 3. It holds one byte, so input that arrives during a long system call (a file write, an install) can be lost; a lost mouse byte costs packets until one starts with bit 3 set again. A lost release of a modifier key leaves its bit set until that key is pressed and released again; meanwhile the global keys, which need exact modifiers, do not act.
- Text in windows is the application's own pixels, drawn with `klib::look` by the applications that include it; there is no text call. Titles are printable ASCII until GUI38.
- Windows have close and maximise buttons (GUI3, GUI5) but no minimise; a window closes only when its application closes the handle or ends, so one that ignores the request stays until GUI4's force close.
- One screen, composed in software in the timer tick of core 0.
