//! The desktop terminal of the modern profile (AD12, #51, docs/AD12-Terminal.md): a window
//! that runs the AD9 shell (`tools/apps/shell.rs`, installed as `shell`) as its child through
//! `app_launch`, shows its standard output and error in the scrollback of `klib/src/term.rs`
//! and sends it the command lines typed into a `klib::ui::TextField`. The shell does the rest:
//! parsing, launches, pipelines, redirections, status and the cancellation of a stage.
//!
//! Keys: Enter sends the line (also as a running command's input); Up and Down recall earlier
//! lines; Shift+Up and Shift+Down scroll; Ctrl+C copies the output's selection, else the
//! field's, else cancels the command line (byte 3 to the shell); a second cancel before the
//! shell reports completion ends the shell, which ends everything it started, and
//! starts a new one; Ctrl+D ends a command's input (byte 4); Ctrl+V pastes into the field;
//! Ctrl+Q or a close request ends the terminal and with it the shell. A left drag over the
//! output selects.
//!
//! The terminal never blocks: it polls its window and, with `wait_poll`, the shell's streams,
//! and sends to the shell only when its channel has room. After a resize the scrollback and the
//! field follow the window's size and the scrollback's lines wrap again at its new width (GUI5);
//! a refused draw logs `draw failed <result>`. With the argument `log` it writes
//! each finished line of output and its own events to the kernel's log as `term ...`.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../klib/src/display.rs"]
mod display;
#[path = "../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../klib/src/look.rs"]
mod look;
#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[allow(dead_code)]
#[path = "../../klib/src/shell_session.rs"]
mod shell_session;
#[allow(dead_code)]
#[path = "../../klib/src/term.rs"]
mod term;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../klib/src/ui.rs"]
mod ui;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use look::Look;
use term::{FIELD_MAX, History, Term};
use tos::*;
use ui::{Canvas, Edit, Rect, TextField};

const W: usize = 640;
const H: usize = 400;
/// Command lines and input waiting for room in the shell's channel; past this Enter keeps the
/// line in the field.
const OUT_MAX: usize = 16;
/// Messages read from the shell per turn, so a flood of output cannot hold off the window.
const READS: usize = 16;
const CANCEL: u8 = 3;
const EOF: u8 = 4;
const HISTORY_FILE: &[u8] = b"TermHistory.TXT";

fn load_history() -> Option<History> {
    match read_file(HISTORY_FILE, term::HISTORY_BYTES) {
        Ok(data) => History::decode(&data),
        Err(E_NOENT) => Some(History::default()),
        Err(_) => None,
    }
}

/// The running shell: its process and its standard input, output and error.
struct Shell {
    proc: u64,
    to: u64,
    from: Option<u64>,
    errs: Option<u64>,
    /// Command lines and input not yet sent.
    out: VecDeque<Vec<u8>>,
    pending: shell_session::Pending,
    clear: shell_session::Clear,
}

impl Shell {
    fn start() -> Result<Shell, i64> {
        let req = [
            &2u32.to_le_bytes()[..],
            b"shell\0",
            shell_session::STDERR_ARG,
            b"\0/\0",
        ]
        .concat();
        let mut h = [0u64; 4];
        let r = launch(&req, SPAWN_STDERR, &mut h);
        if r < 0 {
            return Err(r);
        }
        Ok(Shell {
            proc: h[0],
            to: h[1],
            from: Some(h[2]),
            errs: Some(h[3]),
            out: VecDeque::new(),
            pending: shell_session::Pending::default(),
            clear: shell_session::Clear::default(),
        })
    }

    /// Ends the shell, and so everything it launched, and closes its handles: nothing it
    /// wrote after this reaches the terminal.
    fn end(self) {
        cancel(self.proc);
        for h in [Some(self.proc), Some(self.to), self.from, self.errs]
            .into_iter()
            .flatten()
        {
            close(h);
        }
    }
}

struct App {
    h: u64,
    term: Term,
    field: TextField,
    history: History,
    shell: Option<Shell>,
    /// Whether the window has the focus.
    active: bool,
    log: bool,
    /// The bytes before this place are in the log.
    logged: term::Pos,
    dirty: bool,
    /// The window's content size, which the scrollback and the field follow.
    size: (usize, usize),
    /// Which stream is read first next, so a flood on one cannot starve the other.
    errs_first: bool,
    look: Look,
}

/// The field along the bottom of a content `h` pixels high.
fn field_rect((w, h): (usize, usize)) -> Rect {
    Rect::new(4, h as i64 - 28, w as i64 - 8, 24)
}

impl App {
    fn note(&mut self, text: &[u8]) {
        if self.log {
            debug(&[b"term ", text].concat());
        }
    }

    /// Shows a line of the terminal's own in the scrollback.
    fn say(&mut self, text: &[u8]) {
        self.term.push(&[b"[", text, b"]\n"].concat(), true);
    }

    fn start_shell(&mut self) {
        match Shell::start() {
            Ok(s) => {
                self.shell = Some(s);
                self.note(b"shell started");
            }
            Err(e) => {
                let m = format!("shell: cannot start ({e}); Enter tries again");
                self.say(m.as_bytes());
                self.note(m.as_bytes());
            }
        }
    }

    fn submit(&mut self) {
        let line = self.field.text().to_vec();
        let Some(sh) = &mut self.shell else {
            self.history.reset_recall();
            self.field = TextField::new(field_rect(self.size), FIELD_MAX);
            return self.start_shell();
        };
        if sh.out.len() >= OUT_MAX {
            return self.say(b"input waiting: the line stays in the field");
        }
        // With its newline, so a running command reads it as a line; the shell strips it.
        let line_nl = [&line[..], b"\n"].concat();
        sh.out.push_back(line_nl.clone());
        sh.pending.submit();
        if !self.history.record(&line, load_history, |data| {
            files_write(&[(HISTORY_FILE, data)]) == 1
        }) {
            self.note(b"history memory only");
        }
        self.term.push(&line_nl, false);
        // A selection left over from before would turn the next Ctrl+C into a copy.
        self.term.clear_selection();
        self.field = TextField::new(field_rect(self.size), FIELD_MAX);
    }

    /// Ctrl+C without a selection.
    fn cancel(&mut self) {
        self.history.reset_recall();
        let Some(sh) = &mut self.shell else { return };
        let cancel = sh.pending.cancel();
        if cancel == Some(true) {
            // The shell did not act on the first: end it and everything it runs.
            if let Some(sh) = self.shell.take() {
                sh.end();
            }
            self.term.finish_stream(false);
            self.term.finish_stream(true);
            self.term.push(b"^C\n", false);
            self.say(b"shell restarted");
            self.note(b"restart");
            return self.start_shell();
        }
        // Ahead of waiting lines, so it reaches the command line that runs now; one at most.
        if sh.out.front().is_none_or(|m| m[..] != [CANCEL]) {
            sh.out.push_front(vec![CANCEL]);
        }
        self.field = TextField::new(field_rect(self.size), FIELD_MAX);
        self.term.push(b"^C\n", false);
        self.note(if cancel.is_some() {
            b"cancel"
        } else {
            b"cancel idle"
        });
    }

    fn copy(&mut self, bytes: &[u8]) {
        let r = clip_set(bytes);
        let m = format!("copy {}: {r}", bytes.len());
        self.note(m.as_bytes());
        if r < 0 {
            self.say(b"copy refused");
        }
    }

    fn complete(&mut self) {
        use shell::CompletionResult;
        let Some(cwd) = self
            .shell
            .as_ref()
            .and_then(|sh| sh.pending.idle_directory())
        else {
            return;
        };
        if !self.field.selected().is_empty() {
            return;
        }
        let line = self.field.text();
        let Some(word) = shell::Completion::at(line, self.field.cursor(), cwd) else {
            return;
        };
        let room = FIELD_MAX - line.len();
        let result = if let Some(path) = &word.directory {
            let mut buf = vec![0; 64 << 10];
            let Ok(n) = usize::try_from(dir_list(&path[1..], &mut buf)) else {
                return;
            };
            let names = buf[..n]
                .split(|&b| b == 0)
                .filter_map(|entry| entry.get(1..));
            word.matches(names, room)
        } else {
            let mut buf = [0; APP_LIST_MAX];
            let n = app_list(&mut buf);
            let names = match n {
                E_RIGHTS => {
                    if self.log {
                        debug(b"term catalogue denied");
                    }
                    &[][..]
                }
                n if n >= 0 => &buf[..n as usize],
                _ => return, // A partial catalogue could turn ambiguity into a false hit.
            };
            let apps = names.split(|&b| b == 0).filter(|s| !s.is_empty());
            word.matches(shell::expand::BUILTINS.into_iter().chain(apps), room)
        };
        match result {
            CompletionResult::Insert(bytes) => {
                self.field.insert(&bytes);
                self.history.reset_recall();
            }
            CompletionResult::List(names) => {
                self.term
                    .push(&[line, b"\n", &names, b"\n", cwd, b" $ "].concat(), false);
            }
            CompletionResult::Unchanged => {}
        }
    }

    fn key(&mut self, code: u32, mods: u32) {
        let ctrl = mods & (MOD_CTRL | MOD_ALT) == MOD_CTRL;
        let shift = mods & MOD_SHIFT != 0;
        match (code | 0x20, ctrl) {
            (0x63, true) => {
                let out = self.term.selected();
                if !out.is_empty() {
                    self.term.clear_selection();
                    return self.copy(&out);
                }
                if !self.field.selected().is_empty() {
                    let f = self.field.selected().to_vec();
                    return self.copy(&f);
                }
                return self.cancel();
            }
            (0x64, true) => {
                if let Some(sh) = &mut self.shell
                    && sh.out.len() < OUT_MAX
                {
                    sh.out.push_back(vec![EOF]);
                }
                return;
            }
            (0x71, true) => {
                if let Some(sh) = self.shell.take() {
                    sh.end();
                }
                self.note(b"bye");
                exit(0);
            }
            _ => {}
        }
        match code {
            9 if mods == 0 => self.complete(),
            K_UP | K_DOWN if shift => self.term.scroll(1, code == K_UP),
            K_UP | K_DOWN if mods == 0 => {
                let l = if code == K_UP {
                    self.history.back(self.field.text())
                } else {
                    self.history.forward()
                };
                if let Some(l) = l.map(<[u8]>::to_vec) {
                    self.field = TextField::new(field_rect(self.size), FIELD_MAX);
                    self.field.insert(&l);
                }
            }
            _ => match self.field.key(code, mods) {
                Edit::Enter => self.submit(),
                Edit::Copy(b) => self.copy(&b),
                Edit::Cut(b) => {
                    if clip_set(&b) == 0 {
                        self.field.delete_selection();
                        self.history.reset_recall();
                    }
                }
                Edit::Paste => {
                    let mut buf = vec![0u8; CLIP_MAX];
                    let n = clip_get(&mut buf);
                    if n > 0 && self.field.insert(&buf[..(n as usize).min(buf.len())]) {
                        self.history.reset_recall();
                    }
                    let m = format!("paste {n}");
                    self.note(m.as_bytes());
                }
                Edit::Changed => self.history.reset_recall(),
                Edit::None => {}
            },
        }
    }

    /// Reads what the shell wrote and sends what waits for it, without blocking; whether
    /// anything changed.
    fn pump(&mut self) -> bool {
        let Some(sh) = &mut self.shell else {
            return false;
        };
        let mut changed = false;
        let mut buf = [0u8; CHUNK];
        for _ in 0..READS {
            let order = if self.errs_first {
                [sh.errs, sh.from]
            } else {
                [sh.from, sh.errs]
            };
            self.errs_first = !self.errs_first;
            let hs: Vec<u64> = order
                .into_iter()
                .filter_map(|h| sh.clear.readable(h))
                .collect();
            let i = if hs.is_empty() { -1 } else { wait_poll(&hs) };
            if i < 0 || i as usize >= hs.len() {
                break;
            }
            let h = hs[i as usize];
            let err = Some(h) == sh.errs;
            let n = recv(h, &mut buf);
            changed = true;
            if n < 0 {
                self.term.finish_stream(err);
                sh.clear.closed();
                if err {
                    sh.errs = None;
                } else {
                    sh.from = None;
                }
                close(h);
                continue;
            }
            let m = &buf[..n as usize];
            if shell_session::is_clear(m) {
                if sh.from.is_some() && sh.errs.is_some() && sh.clear.marker(h) {
                    self.term.clear();
                    self.logged = (0, 0);
                    if self.log {
                        debug(b"term cleared");
                    }
                }
                continue;
            }
            if sh.pending.consume(m, err) {
                self.term.finish_stream(err);
                continue;
            }
            if sh.pending.styled(err) {
                self.term.push_shell(m, err);
            } else {
                self.term.push(m, err);
            }
        }
        while !sh.out.is_empty() && wait_poll(&[sh.to]) == 0 {
            if let Some(m) = sh.out.pop_front()
                && send(sh.to, &m) < 0
            {
                sh.out.clear(); // the shell's input is gone
            }
        }
        if sh.from.is_none() && sh.errs.is_none() && wait_poll(&[sh.proc]) == 0 {
            let code = wait(sh.proc);
            if let Some(sh) = self.shell.take() {
                sh.end();
            }
            let m = format!("shell ended with {code}; Enter starts another");
            self.say(m.as_bytes());
            self.note(m.as_bytes());
            changed = true;
        }
        changed
    }

    /// What the main loop waits on: the window and every handle `pump` would act on.
    fn waits(&self) -> Vec<u64> {
        let mut hs = vec![self.h];
        if let Some(sh) = &self.shell {
            hs.extend(sh.clear.readable(sh.from));
            hs.extend(sh.clear.readable(sh.errs));
            if !sh.out.is_empty() {
                hs.push(sh.to);
            }
            if sh.from.is_none() && sh.errs.is_none() {
                hs.push(sh.proc);
            }
        }
        hs
    }

    fn log_lines(&mut self) {
        if !self.log {
            return;
        }
        let done = self.term.done();
        let (mark, skip) = self.logged;
        for n in mark.max(self.term.first())..done {
            if let Some((t, err)) = self.term.line(n) {
                let kind: &[u8] = if err { b"term err " } else { b"term out " };
                // Only the tail of a part a reflow left straddling the mark (#523).
                let from = if n == mark { skip.min(t.len()) } else { 0 };
                debug(&[kind, &t[from..]].concat());
            }
        }
        if done > mark {
            self.logged = (done, 0);
        }
    }

    /// A resize (a border, Alt+Shift+arrow, maximise or restore): the scrollback and the field
    /// follow the size, and the scrollback's lines wrap again at the new width. The finished
    /// lines are logged first, so the renumbered ones are not logged again; the parts of an
    /// open line that the new width finishes are logged with it, from the first byte not
    /// logged.
    fn resize(&mut self, w: usize, h: usize) {
        self.log_lines();
        self.size = (w, h);
        self.logged = self.term.set_size(w as i64 - 8, h as i64 - 36, self.logged);
        self.field.r = field_rect(self.size);
        let lines = self.term.done() - self.term.first();
        let (cols, rows) = (self.term.cols(), self.term.rows());
        self.note(format!("size {cols}x{rows} lines {lines}").as_bytes());
    }

    fn draw(&mut self) {
        let (w, h) = self.size;
        let mut px = vec![ui::BG; w * h];
        let Some(c) = Canvas::new(&mut px, w) else {
            return;
        };
        let mut c = c.styled(&mut self.look, 1);
        self.term.draw(&mut c, false);
        self.field.draw(&mut c, self.active);
        let r = window_draw(self.h, 0, 0, w as u32, &px);
        if r < 0 {
            debug(format!("draw failed {r}").as_bytes());
        }
    }
}

fn main() -> u32 {
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    let mut app = App {
        h,
        term: Term::new(4, 4, W as i64 - 8, H as i64 - 36),
        field: TextField::new(field_rect((W, H)), FIELD_MAX),
        history: load_history().unwrap_or_default(),
        shell: None,
        active: true,
        log: args().nth(1) == Some(b"log"),
        logged: (0, 0),
        dirty: true,
        size: (W, H),
        errs_first: false,
        look: Look::new(
            include_bytes!("../fonts/Sans.TTF"),
            include_bytes!("../fonts/Mono.TTF"),
        ),
    };
    app.start_shell();
    loop {
        loop {
            match window_event(h) {
                Ok(Some(ev)) => {
                    match ev[0] {
                        EV_KEY => app.key(ev[1], ev[2]),
                        EV_POINTER => {
                            let (x, y) = (i64::from(ev[1] as i32), i64::from(ev[2] as i32));
                            app.term.pointer(x, y, ev[3]);
                            app.field.pointer(x, y, ev[3]);
                        }
                        EV_WHEEL => {
                            app.term.wheel(ev[3] as i32);
                            app.note(format!("wheel {}", ev[3] as i32).as_bytes());
                        }
                        EV_FOCUS => app.active = ev[1] == 1,
                        EV_RESIZE => app.resize(ev[1] as usize, ev[2] as usize),
                        EV_CLOSE => app.key(u32::from(b'q'), MOD_CTRL), // as Ctrl+Q
                        _ => {}
                    }
                    app.dirty = true;
                }
                Ok(None) => break,
                Err(_) => return 1,
            }
        }
        app.dirty |= app.pump();
        app.log_lines();
        if app.dirty {
            app.draw();
            app.dirty = false;
        }
        wait_any(&app.waits()); // until an event, the shell's output or its end (GUI11)
    }
}
