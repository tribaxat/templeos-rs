# AD12: the desktop terminal

Status: issue #51 (`AD12-terminal`). Implemented and tested in the modern profile on QEMU. The scrollback is `klib::term` and is tested on the host. The application is `tools/apps/term.rs`. `handle_wait` gained a poll flag. `tools/scripts/test_ad12_terminal.py` checks all of it in a QEMU boot. Decision I73 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The terminal builds on the AD9 shell of [AD9-Shell-Contract.md](AD9-Shell-Contract.md), the AD10 commands, the windows of [AD11-Windows.md](AD11-Windows.md), and the widgets and clipboard of [AD12-Shell.md](AD12-Shell.md); every rule there still holds. [AD12-Terminal-Contract.md](AD12-Terminal-Contract.md) is the requirement design that preceded this work. Where it proposed a rule, this document states what was built.

## How it works

The terminal is an installed application with a 640 by 400 window. At start it launches the installed application `shell`, which is `tools/apps/shell.rs`, through `app_launch` with standard error. The current directory is `/` and the environment is empty. The shell therefore does the parsing, expansion, launches, redirections, bounded sequential pipelines, status and cancellation of AD9. The terminal adds only the window, the scrollback, line editing and the clipboard. The shell is a launched child of the terminal, so when the terminal ends by any route, the kernel cancels the shell and every stage it started.

The window has two parts. The scrollback (`klib::term::Term`) shows what the shell writes. Below it, a `klib::ui::TextField` edits the command line and carries the window's focus indicator. Enter appends the line to the scrollback after the shell's prompt and clears any selection there. It sends the line to the shell as one message that ends in a line feed, which the shell strips from a command line. While a command runs, the line is that command's input, as AD9 defines. Nothing typed is sent before Enter.

The terminal never blocks on one source. It waits with `handle_wait` on its window and on every handle it would act on (GUI11, I104), then reads its window's events. It reads the shell's output and error, at most 16 messages each turn and the two streams in turn, so a flood on one does not hold off the other, with `handle_wait` and the poll flag. It sends a waiting message only when the shell's channel has room. Up to 16 messages wait in the terminal. At capacity, Enter leaves the draft in the field and shows `Input full` in the pane footer. Ctrl+D is dropped. One cancel more may wait, at the front. A flood of output, a shell that has stopped reading, or a command that never yields therefore leaves the window responsive. The rest of the desktop is composed in the kernel's tick and never depends on the terminal.

| Key | Effect |
|---|---|
| Enter | Sends the field's line |
| Ctrl+K | Show local help for selected output, selected input or the draft command |
| Tab | Completes a built-in or a directory entry at the end of a word. Several matches appear in the scrollback and leave the field unchanged |
| Up, Down | Recall the earlier and later lines of the last 32 sent (empty lines and repeats are not kept) |
| Shift+Up, Shift+Down | Scroll the scrollback by a line |
| The mouse wheel over the window (GUI9) | Scrolls the scrollback by 3 lines a step; the terminal logs `term wheel <steps>` |
| Ctrl+C | Copies the scrollback's selection when there is one, else the field's, else cancels (below) |
| Ctrl+X, Ctrl+V, Ctrl+A, Left, Right, Backspace | The field's editing, as `klib::ui::TextField` defines it. Paste inserts printable ASCII only and never submits |
| Ctrl+D | Ends a running command's input (the byte 4 of AD9) |
| Ctrl+Q, or a close request (the title bar's close button, Super+W, Alt+F4; GUI3) | Ends the terminal, and with it every pane's shell and stages, hidden tabs included |

A left drag over the scrollback selects text. A copy places it on the clipboard and clears the selection. A copy and a cancel are never the same action: Ctrl+C copies whenever a selection exists, and only Ctrl+C with nothing selected cancels. The clipboard rules of AD12-Shell apply unchanged: the terminal can set or read the clipboard only while its window has the focus and the user has used it.

## Offline help (GUI65)

On an installed desktop or developer image, open Term and type `help`. The index is part of Term and shell and works with the network disconnected. It includes optional and developer tools. Use Tab on a command prefix to check installed names. From the initial directory, try `help grep`, then `cd Sample` and `cat hello.txt` to read the bundled example file.

An exact command name opens its example. Other searches match text in examples, descriptions and shortcuts, ignoring ASCII case. Try `help line numbers`, `help keys` or `help split pane`. Shift+Up and Shift+Down scroll the results. Ctrl+F searches them. Each lookup reads the effective [desktop bindings](AD12-Shell.md#shortcuts-gui55) with call 56. For example, `help terminal` shows the current launch key. `help keys` includes the fixed window switcher and Terminal shortcuts.

Ctrl+K looks up selected text or the first literal command without expanding it, sending input or adding to history. The parser skips assignments and redirections and handles quotes, so `X=1 cat hello.txt` and `'cat' hello.txt` both show cat. An unfinished quote or missing redirection target can still yield a command. An empty or unparseable command, a variable in the command name or an unquoted wildcard in that name shows the index. Quoted or escaped wildcards stay literal. A stale topic suggests searches.

During a command, the latest Ctrl+K request waits for the idle prompt and any pending clear. Term holds that prompt until the matching standard error boundary arrives or the stream closes. Older shells without negotiated boundaries need no acknowledgement. After completion or cancellation, Term finishes any partial line, displays help on its own lines and draws the prompt. A shell restart discards the request. Only Enter submits the field. The shell's `help` built-in follows ordinary argument expansion and redirection rules. Neither route runs examples. An unknown command in Term still returns 127 and suggests help and completion.

At a displayed idle prompt, Ctrl+K shows help before the next key, even if Enter immediately starts a command waiting for input. While a prompt waits for standard error, each pane keeps accepted lines, Ctrl+D and completion lists in order. Enter clears the field for the next draft. Term displays earlier completion lists but skips further completion until it knows the new working directory. After the prompt appears, Term forwards each deferred line and only then echoes it and records it in history. Ctrl+C without a selection cancels waiting input. A failed send, shell exit or replacement discards undelivered lines.

An accepted Enter ends the current history recall. If Up saves a new draft while an earlier line waits for delivery, Down still returns to that draft. Newly delivered entries appear on the next recall, and the current recall skips entries evicted from the 32-line history. A rejected Enter preserves both the draft and the recall position. The footer clears `Input full` when space returns or the shell disconnects, even without another key or output.

The installed Terminal fixture boots without a network device. Its third modern boot checks remapping and reset, idle help before `cat`, queued help after cancellation and end of input, a quoted draft, unchanged file and history, the unknown command's own status and a one-row scroll in both directions. It then temporarily installs a scripted shell on the disposable disk. The runner types an ambiguous Tab, Ctrl+K and Enter between two fragments of one error. The check requires an intact error line followed by help, completion choices and the submitted command exactly once. Later Tab presses must leave the next draft alone. The shell then exits with a full queue and no final error boundary. No undelivered line may enter history or the transcript. The supervisor restores the original shell. The desktop and developer package lists supply coverage checks for examples. These boots use the fixture's package set.

## Tabs, panes and search (GUI60)

Each pane starts its own installed shell at `/`. It owns its directory, variables, line editor, search, scrollback, selection, recall and pending input. Each reads the shared history once at startup. All shells continue to run while hidden. Each gets up to 16 reads per turn. When pending writes would exceed the eight handles of one wait, Term yields and tries all queues again. The limit is three panes per window, at most two in one tab. This keeps the six receive handles and window in one idle wait. The scrollback stores text and colour in the row itself because the guest allocator would otherwise need two pages per row.

| Keys | Action |
|---|---|
| Ctrl+T, Ctrl+Tab, Ctrl+Shift+Tab | Add a tab, switch forward or switch back. Click a tab to select it. |
| Ctrl+H, Ctrl+J | Split above and below or side by side. Focus moves to the new shell. |
| Ctrl+O, Ctrl+W | Switch panes or close the focused pane and its running work. Closing the last pane closes the tab. Click a pane to focus it. |
| Ctrl+=, Ctrl+Minus, Ctrl+0 | Enlarge the focused pane's text to twice its size or return to normal. |
| Ctrl+Left, Ctrl+Right | Move to the start or end of the line. Hold Shift to select. |
| Ctrl+R, Ctrl+F | Search history or scrollback. Up and Down step through matching lines from newest to oldest and back, stopping at each end. |
| Ctrl+G | Open the selected output, selected input or whole draft in Edit, in that order. |

Search ignores ASCII case and finds text across a soft wrap. Enter accepts a match without running it. History replaces the field. Scrollback selects the match for copying. An empty query or a miss cannot be accepted. Esc dismisses the search and keeps the draft.

At an idle prompt, type a path such as `new file.txt` or select a diagnostic such as `src/main.rs:4:5: error` and press Ctrl+G. Term checks that the file opens for reading relative to that pane, then launches Edit with a single path or location argument. The message after the location stays in Term. A missing file or unavailable editor leaves the draft intact. The read check and Edit's open are separate operations.

The footer shows running or the last exit code and elapsed wall time. For example, a cancelled stage shows 130. The [private shell record](AD9-Shell-Contract.md#command-completion-gui48-i121) uses the guest clock's whole seconds. An unchanged reading shows `<1s`. A missing or backwards reading shows `?`. With an older shell the footer returns to ready. GUI65 can document these bindings alongside the existing commands. GUI70 can use the same Edit location syntax. Neither a build nor installation runs when following a diagnostic.

## Completion and recall (GUI49)

At an idle prompt, Tab uses the shell lexer to identify the word at the caret. Inside `2>`, `>>`, `2>>` or `2>&1`, Tab leaves the text and caret unchanged and lists no matches. The command word of a stage, even after leading assignments and redirections, matches built-ins and the installed names returned by [call 55](AD6-Process-Contract.md) on that keypress. A confined terminal gets only built-ins. If the catalogue exceeds its limit, Term leaves the command alone. Redirection targets and command arguments match files and directories in the current directory or the directory named by a path prefix. Only the prompt immediately following the shell's completion boundary sets that directory. A queued command, a selection, a failed directory read, a miss or a suffix that would exceed the 240-byte field leaves the line alone. Directory listings have the shell's 64 KiB limit.

For example, in a directory with `new file.txt` and `notes.txt`, type `cat n` and press Tab to see both names. Type `e` and press Tab again to get `cat new\ file.txt`. Tab inside an open single or double quote at the end of the field completes the name and closes the quote. Only Enter sends a line.

Term reads `C:/Modern/Files/TermHistory.TXT` on startup. This root file lies outside all workspaces. It holds the header `Term history 1` and up to 32 printable ASCII lines of at most 240 bytes each, each record including the header ending in LF. A header followed by its LF alone represents an empty history. An empty record or a missing final LF makes the file invalid. The maximum size is 7,727 bytes. Submitted input to running commands is included. Unconfined applications can read the file. Do not type secrets into this terminal.

Each pane keeps its own recall position. The first Up that finds a line saves the current field, including an empty draft. Down past the newest entry restores that draft with the caret at the end. Editing a recalled line makes the edited text the new draft. Cancelling or submitting resets recall. Only submission can write history. Before saving a nonempty submission, Term rereads the file, drops consecutive duplicates and evicts the oldest entry as needed. A single journal transaction replaces the file. Interleaved windows keep each other's submissions, though simultaneous read-modify-write operations can still lose an update because the last write wins. Closing a window never writes a stale snapshot. A missing file starts empty. A refused read, malformed file or failed write leaves recall available in memory. A confined terminal cannot reach the root file.

## Scrollback

`klib::term::Term` keeps at most 1,000 lines (`LINES`). A line holds at most as many bytes as the window has columns, at most 256 (`COLS_MAX`); a longer line continues on the next. So the scrollback holds at most 256,000 bytes of text, whatever the command writes. Each byte has one foreground index. Standard output defaults to the normal foreground and standard error to red (`ERR`). A tab moves to the next multiple of 8 columns, a carriage return is dropped and other nonprintable bytes outside the controls below appear as `?`. While the view is scrolled back, arriving output does not move it, and a scroll bar shows the visible part.

### Foreground colours (GUI35, #655)

`ESC [` followed by one number from `30` through `37` and `m` selects grey, red, green, yellow, blue, magenta, cyan or white. `ESC [ m`, `ESC [ 0 m` and `ESC [ 39 m` reset the stream to its default. Spaces here separate bytes and are omitted on the wire. For example, `\x1b[32mok\x1b[0m done` shows green `ok` followed by ordinary ` done`.

Term launches `shell --term-status-v2` and displays stderr literally until the first private marker acknowledges the request. An older shell ignores the argument, so stderr stays literal and stdout still supports colours. An older Term launches `shell` alone and receives no stderr completion bytes. Neither side waits for negotiation.

Each stream keeps at most four pending bytes across messages. Unsupported and malformed sequences appear literally with `?` for ESC. A stream close or shell restart flushes its unfinished prefix and resets its colour. Each [AD9 completion marker](AD9-Shell-Contract.md#command-completion-gui48-i121) does the same for its own stream. This keeps a partial stderr escape from changing the next command’s output even when the stdout prompt arrives first. Paired clear discards both states. Only the shell streams opt in through `Term::push_shell`. Shared views such as AgentPanel, local echoes and terminal diagnostics use `Term::push`, which displays ESC as `?` and leaves the following bytes visible. Reflow moves the foreground with each byte. Selection and the transcript use the plain text.

A selection is held by line number from the start of the session, so it stays on its text while output arrives. When one of its lines is evicted, the selection is cleared, so a copy never takes the text that replaced it. The copied text joins lines with a line feed, except where a long line continues on the next.

## Cancellation

Ctrl+C with nothing selected shows `^C` and sends the byte 3 to the shell, ahead of any messages still waiting in the terminal. AD9's shell then cancels the running stage with `process_cancel`, starts no further stage and reports status 130. A stage that never yields is ended by the kernel without its cooperation (AD6), so the cancel does not depend on the command.

The shell reads a cancel only while it has room for more input: 16 waiting lines stop it (AD9). The terminal counts every submitted line. Each [AD9 stdout completion](AD9-Shell-Contract.md#command-completion-gui48-i121) retires the command and its typed input and clears that command's cancel flag. Queued commands stay pending. The startup message retires nothing. Prompt text and command output never change this count. When a second Ctrl+C comes while the first cancel is still unanswered, the terminal ends the shell with `process_cancel`. The kernel then cancels every stage the shell started. The terminal closes the shell's handles, so nothing the old shell wrote can appear later. It shows `[shell restarted]` and starts a new shell. The new shell starts in `/` with an empty environment. A shell that ends by itself shows `[shell ended with <status>; Enter starts another]`.

## Terminal commands (GUI50)

The [four built-ins](AD10-Text-Contract.md#terminal-built-ins-gui50) appear in Tab completion alongside `cd` and `unset`. Term consumes the [clear request](AD9-Shell-Contract.md#command-completion-gui48-i121) on both shell streams. When it reaches the first marker, Term stops reading that stream and leaves newer bytes in the channel until the other marker arrives. If the other stream closes instead, Term abandons the incomplete clear and resumes reading. Once both markers have arrived, Term clears the view before reading further output. It drops all rows, including the open line, resets the selection, scroll position and transcript cursor, and keeps the window geometry, input field and recall. A relayed child cannot clear the terminal by writing the same bytes.

The two-scale reboot checks `echo` through a file and on screen, clears the `kill 0` diagnostic in `/t/src`, checks that `echo fresh` appears at the top, lists processes, and checks the denied `kill 1` and `$?`. The confined run repeats the listing and refusal. The supervisor checks 17 silent commands with a plain launch and an unread stderr, then another 17 with stderr closed. It checks a closed stdout reader, the negotiated startup marker and stderr completion after each command, exact `echo` and redirected `kill 0` file bytes, a live target with and without a grant, an ended record and a stale ID. The command captures are `target/ad12term/<size>-commands.ppm`.

## Calls

`handle_wait` (call 24) takes a third argument. When it is exactly `WAIT_POLL` (1), the call does not block: it returns the index of the first ready handle, or `n` when none is ready. Any other value waits as before. Applications written before this change may leave `rdx` unset, as `process_spawn`'s flag already allows. Every other rule of the call is unchanged, including `E_INVAL` for a count outside 1 to 8. The SDK wraps it as `wait_poll`. `test_ad7_services.py`'s `services.poll` checks it: a silent worker gives `n`, its answer gives index 0 without blocking, a third argument of 2 sent right after the ping still waits for the answer (a kernel that polled for it would return `n`), and a count of 0 stays `E_INVAL`.

With the argument `log`, the terminal writes its transcript to the kernel's log: each finished line as `term out <line>` or `term err <line>`. It also writes its events: `term shell started`, `term cancel` (or `term cancel idle` with no pending line), `term restart`, `term copy <bytes>: <result>`, `term paste <result>`, `term catalogue denied`, `term history memory only` and `term bye`. A draw the window service refuses logs `draw failed <result>` in either mode. Without the argument it writes nothing there.

## Scenario

`test_ad12_terminal.py` boots the modern profile of a `KERNEL_NVME=qemu` kernel three times per scale, at 1280x800 (scale 1) and with `Display.TXT` asking for 1920x1080 (scale 2), with `-nic none`, with a fresh QEMU NVMe installation for each scale. The supervisor `tools/fixtures/ad12/term_sup.rs` installs the shell, the terminal as `Term`, the text commands `cat`, `grep`, `sort` and `uniq`, the AD9 tool as `args` and `spin`, and `notes.rs` as `Notes`. It seeds 32 history records and writes `t/src/notes.txt` and `t/src/new file.txt`, logs the kernel's counts and serves the launcher. It starts `Term` with the argument `log`. The host types keys and moves the mouse through the QEMU monitor.

| Step | Input | Oracle in the log, in order |
|---|---|---|
| Start | Alt+Space, Down, Enter | `shell launch Term`, window 1 opens, `term shell started`; the supervisor logs `launched Term`, in either order with the window |
| Pipeline | `cd t/src`, `cat notes.txt \| grep error \| sort \| uniq` | `term out / $ cd t/src`, the pipeline's line starting with `/t/src $ `, `term out error a`, `term out error b` |
| Runaway | `spin` | `term out /t/src $ spin`, `term err spinning`; `spin` loops without system calls |
| Peer stays usable | Alt+Space, Enter; `hi`, Enter | Notes opens as window 2 and logs `text hi` while `spin` runs |
| Cancel | Alt+Tab, Ctrl+C; `args $?` | `win focus 1`, `term cancel`, `term out ^C`, `term out [130]` |
| Copy | a drag over `error a`, Ctrl+C | `term copy 7: 0` |
| Paste in the terminal | `args `, Ctrl+V, Enter | `term paste 7`, `term out /t/src $ args error a`, `term out [error][a]` |
| Paste in another application | Alt+Tab, Ctrl+V, Enter | Notes: `paste 7`, `text hierror a` |
| Queued command (GUI48) | Alt+Tab back to Term, `spin <notes.txt`, `spin mark`, Ctrl+C twice with a pause between | The second command runs after the first cancel. It writes `$ ` and the exact nine bytes for completion of one line. The log shows `term out /t/src $ $ ?????????` and another `term cancel` while it runs |
| Forced restart | `spin <notes.txt`, `x` and Enter 16 times, Ctrl+C twice, `args ok` | 16 `term out x`, `term cancel`, `term restart`, `term shell started`, `term err [shell restarted]`, `term out [ok]` |
| Recall | Up, Enter | `term out / $ args ok` and `term out [ok]` again |
| Typed input | `sort`, `b`, Enter, `a`, Enter, Ctrl+D, then Ctrl+C after the output | `term out / $ sort`, the echoes `b` and `a`, then `term out a`, `term out b` and `term cancel idle`. The command and both input lines have finished. |
| Resize | Alt+Shift+Left three times, Alt+Shift+Up five times; type `cat colour`, press Up twice and Down twice, Enter, then `args small` | the window's size becomes 616x360, then `GREEN` and `READY plain` on successive rows, `before?[2Jafter` and `term out [small]`; no `draw failed` |
| Maximise and restore (GUI5) | `args` and 90 `w`, two lines that wrap; Super+Up; a double click on the title bar; a click on the maximise button; Super+Up | `win 1 at 0,0` with the size of the screen above the panel and `term size <cols>x<rows> lines <n>` with the columns and rows of that size, then the 616x360 geometry and its 75 columns and 19 rows again, twice; the line count is smaller while maximised and equal at each restore, so the lines reflowed |
| Minimise and restore (GUI6) | the pointer onto the terminal's task button; Super+Down; `yo`, Enter; a click; a click on the minimise button; Alt+P, Right, Enter | `win minimised 1` and `win focus 2`, Notes `text hierror ayo`, then `win minimised` and `win focus 1`; the same two pairs again |
| End | Alt+Tab, Esc (Notes ends and the terminal has the focus again), the pointer onto the terminal's close button and a click | Notes `bye`, `win 2 closed`, `term bye`, `win 1 closed` |

Once both applications have ended, the supervisor logs the counts again. The files, handles, channels, queued bytes and windows must equal those logged before the terminal started. This shows that all `spin` processes and both shells were reclaimed. Each boot ends at the host's timeout with a screen dump whose size and hash must equal the last hash logged. Eight more dumps are judged by their pixels. The first, taken after the paste, must show anti-aliased text (white and at least eight shades) and the red `spinning` line in the scrollback ([AD12-Look.md](AD12-Look.md)). The second, taken after the resize, must show the field's accent focus outline at the window's new bottom. Another, taken maximised, must show that outline at the bottom left and the bottom right of the screen above the panel. Three are taken around the first minimise, with the pointer on the task button: before, the terminal's frame and content must equal those after the restore, pixel for pixel; minimised, the left end of its title bar must show the desk and its task button's text be no brighter than the dim colour, brighter before. One, taken with the pointer on the minimise button before its click, must show that button lighter (#432). The last, taken with the pointer on the close button before the click, must show the button red. The window opens centred above the panel, so the runner's pointer positions follow the screen's size. They are kept as `target/ad12term/<size>-session.ppm`, `<size>-resized.ppm`, `<size>-max.ppm`, `<size>-shown.ppm`, `<size>-hidden.ppm`, `<size>-back.ppm`, `<size>-minhover.ppm` and `<size>-close.ppm`.

## Tests

The installed scenario attaches the preflighted `target/sdk/sdk.img` read-only as NVMe namespace 2. At both scales it checks green text crossing column 75 and the reset to ordinary text in the resized, maximised and restored window. On reboot it submits `args draft` after Up and Down, then edits the recalled line and submits `args drafted` after Down.

After the resize and window checks, the driver reboots the same NVMe image at each scale. The supervisor checks eviction and the last record of a full 32-line history and starts Term without reinstalling any application. Up three times, Down and Enter run `args small` again. The supervisor verifies the catalogue at exact capacity, one byte short and across an unmapped page. It installs `env` while Term is open. Tab expands `en` to `env` and the command prints its directory. After removal, `en` stays unchanged. Tab completes `unse`, lists `cat`, `cd` and `clear` for `c`, lists the two names beginning with `n` in `/t/src`, completes `new file.txt` as one argument to `args` and `cat`, and preserves `missing`. In `/t/src`, Tab expands `ar` to `args` after both `X=1` and `>out`. The driver checks the first result on screen, then presses Tab between the two `>` characters in `args more >>ut`. Right and `o` finish the target `out`. The command `cat out` must show both the redirected line and the appended line. Term then quits while a split pane still runs `spin`, and the supervisor's process list must show no `shell` or `spin` left. In a fresh terminal confined to `/t`, Up retrieves nothing until the user submits `args local`. Up then recalls it. The supervisor compares the root history before and after this confined run.

`cargo test -p klib --lib shell_session` checks the startup message, prompt text and binary output, queued commands, typed input and repeated cancellation.

`cargo test -p klib --lib term`: wrapping and line ends; control bytes, tabs and stream marks; the line bound and a huge line without a newline; a selection that keeps its text while output arrives, in either direction, and an empty one; a selection cleared by eviction; pointer selection, clipping to the text, a press that began outside, and an empty scrollback; scrolling that keeps the view; the drawn text, error colour, selection, focus outline and scroll bar, and drawing at extreme rectangles; the recall's bound, repeats and walking; a new width that wraps every line again, keeps the stream marks, clears the selection and keeps at most `LINES` lines; a reader of the finished lines that reads each byte once across several resizes of an open line.

## Limitations

- The terminal is claimed for QEMU only (D16), with the polled PS/2 input of AD11. The scenario runs at scales 1 and 2.
- Output is printable ASCII with the single-parameter foreground controls above. Cursor movement, background colours, compound attributes and Unicode are unsupported.
- A resize (a border, Alt+Shift+arrow, maximise or restore) changes the columns and the rows: the scrollback and the field follow the window's size, and the scrollback's lines wrap again at the new column count (`klib::term::Term::set_size`, GUI5). A reflow shows the bottom and moves the selection with its text unless reflow evicts it. The log keeps its place across a reflow: the parts of an unfinished line that the new width finishes are logged when they are finished, and a part holding bytes that were logged before the resize is logged from its first byte not yet logged, so no byte is logged twice (#432, #523). Tabs were expanded to spaces when the output arrived and keep their old stops.
- A forced restart loses the shell's current directory and variables. The scrollback is kept.
- Scrollback is lost when the terminal ends. Recall persists only when the history file is writable and drive C survives reboot.
