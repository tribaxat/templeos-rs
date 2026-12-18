//! The desktop terminal of the modern profile (AD12, #51, docs/AD12-Terminal.md): a window
//! that runs the AD9 shell (`tools/apps/shell.rs`, installed as `shell`) as its child through
//! `app_launch`, shows its standard output and error in the scrollback of `desktop/src/term.rs`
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
#[path = "../../desktop/src/display.rs"]
mod display;
#[path = "../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../desktop/src/look.rs"]
mod look;
#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[allow(dead_code)]
#[path = "../../desktop/src/shell_session.rs"]
mod shell_session;
#[allow(dead_code)]
#[path = "../../desktop/src/term.rs"]
mod term;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../desktop/src/ui.rs"]
mod ui;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use look::Look;
use shell_session::AfterPrompt;
use term::{FIELD_MAX, History, Term, field_rect};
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
            shell_session::STATUS_ARG,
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

struct Pane {
    zoom: usize,
    search: Option<Search>,
    term: Term,
    field: TextField,
    history: History,
    shell: Option<Shell>,
    log: bool,
    /// The bytes before this place are in the log.
    logged: term::Pos,
    /// The window's content size, which the scrollback and the field follow.
    size: (usize, usize),
    /// Which stream is read first next, so a flood on one cannot starve the other.
    errs_first: bool,
}

impl Pane {
    fn publish(term: &mut Term, history: &mut History, log: bool, line: &[u8]) {
        let saved = history.record(line, load_history, |data| {
            files_write(&[(HISTORY_FILE, data)]) == 1
        });
        term.push(line, false);
        term.push(b"\n", false);
        if !saved && log {
            debug(b"term history memory only");
        }
    }

    /// Keep the same order as the window events, including a completion list
    /// before a later Enter. Only a released line becomes shell input.
    fn input(&mut self, action: AfterPrompt) {
        if let Some(sh) = &mut self.shell
            && (sh.pending.holding() || sh.pending.held() != 0)
        {
            if sh.pending.held() < OUT_MAX {
                sh.pending.defer(action);
            }
            return;
        }
        match action {
            AfterPrompt::Display(text, err) => self.term.push(&text, err),
            AfterPrompt::Eof => {
                if let Some(sh) = &mut self.shell {
                    sh.out.push_back(vec![EOF]);
                }
            }
            AfterPrompt::Line(mut line) => {
                let Some(sh) = &mut self.shell else { return };
                Self::publish(&mut self.term, &mut self.history, self.log, &line);
                line.push(b'\n');
                sh.out.push_back(line);
                sh.pending.submit();
            }
        }
    }

    fn note(&mut self, text: &[u8]) {
        if self.log {
            debug(&[b"term ", text].concat());
        }
    }

    /// Shows a line of the terminal's own in the scrollback.
    fn say(&mut self, text: &[u8]) {
        self.input(AfterPrompt::Display([b"[", text, b"]\n"].concat(), true));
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
        if !sh.pending.accept_line(sh.out.len(), OUT_MAX) {
            if self.log {
                debug(b"term input full");
            }
            return;
        }
        self.history.reset_recall();
        self.input(AfterPrompt::Line(line));
        // A selection left over from before would turn the next Ctrl+C into a copy.
        self.term.clear_selection();
        self.field = TextField::new(field_rect(self.size), FIELD_MAX);
    }

    /// Ctrl+C without a selection.
    fn cancel(&mut self) {
        self.history.reset_recall();
        let Some(sh) = &mut self.shell else { return };
        if sh.pending.holding() || sh.pending.held() != 0 && !sh.pending.running() {
            sh.pending.discard_input();
            self.field = TextField::new(field_rect(self.size), FIELD_MAX);
            self.input(AfterPrompt::Display(b"^C\n".to_vec(), false));
            self.note(b"cancel idle");
            return;
        }
        sh.pending.discard_input();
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
                let text = [line, b"\n", &names, b"\n", cwd, b" $ "].concat();
                self.input(AfterPrompt::Display(text, false));
            }
            CompletionResult::Unchanged => {}
        }
    }

    fn preview(&self) -> Vec<u8> {
        let Some(s) = &self.search else {
            return Vec::new();
        };
        let query = s.query.text();
        if query.is_empty() {
            return b"Type to search   Up/Down   Enter   Esc".to_vec();
        }
        let hit = if s.history {
            self.history.find(query, s.skip)
        } else {
            self.term
                .find(query, s.skip)
                .and_then(|(a, _)| self.term.line(a.0).map(|l| l.0))
        };
        hit.unwrap_or(b"No match").to_vec()
    }

    fn search_key(&mut self, code: u32, mods: u32) {
        let Some(s) = &mut self.search else { return };
        let q = s.query.text();
        match code {
            27 => self.search = None,
            10 => {
                if s.history {
                    let Some(line) = self.history.find(q, s.skip) else {
                        return;
                    };
                    self.field = TextField::new(field_rect(self.size), FIELD_MAX);
                    self.field.insert(line);
                    self.history.reset_recall();
                } else {
                    let Some(hit) = self.term.find(q, s.skip) else {
                        return;
                    };
                    self.term.reveal(hit);
                }
                self.search = None;
                self.note(b"search accepted");
            }
            K_UP | K_DOWN => {
                let next = if code == K_UP {
                    s.skip + 1
                } else {
                    s.skip.saturating_sub(1)
                };
                if if s.history {
                    self.history.find(q, next).is_some()
                } else {
                    self.term.find(q, next).is_some()
                } {
                    s.skip = next;
                }
            }
            _ => {
                if matches!(s.query.key(code, mods), Edit::Changed) {
                    s.skip = 0;
                }
            }
        }
    }

    fn open_location(&mut self) {
        let selected = self.term.selected();
        let text = if !selected.is_empty() {
            &selected[..]
        } else if !self.field.selected().is_empty() {
            self.field.selected()
        } else {
            self.field.text()
        };
        let Some((path, location)) = term::location(text) else {
            return self.say(b"invalid location");
        };
        let Some(cwd) = self
            .shell
            .as_ref()
            .and_then(|sh| sh.pending.idle_directory())
        else {
            return self.say(b"wait for prompt");
        };
        let absolute = shell::expand::join(cwd, path);
        let Ok(file) = open(&absolute[1..], OPEN_READ) else {
            self.note(b"open refused");
            return self.say(b"file missing or inaccessible");
        };
        close(file);
        let req = [
            &2u32.to_le_bytes()[..],
            b"Edit\0",
            location,
            b"\0",
            cwd,
            b"\0",
        ]
        .concat();
        let mut handles = [0; 4];
        if launch(&req, 0, &mut handles) < 0 {
            self.note(b"editor refused");
            return self.say(b"cannot launch Edit");
        }
        for h in &handles[..3] {
            close(*h);
        }
        self.note(&[b"opened ", location].concat());
    }

    fn key(&mut self, code: u32, mods: u32) {
        let ctrl = mods & (MOD_CTRL | MOD_ALT) == MOD_CTRL;
        let shift = mods & MOD_SHIFT != 0;
        if self.search.is_some() && !(ctrl && code | 32 == 99) {
            return self.search_key(code, mods);
        }
        match (if code < 128 { code | 0x20 } else { code }, ctrl) {
            (0x72 | 0x66, true) => {
                self.search = Some(Search {
                    history: code | 32 == 0x72,
                    query: TextField::new(self.field.r, FIELD_MAX),
                    skip: 0,
                });
                return;
            }
            (0x6b, true) if mods == MOD_CTRL => {
                let selected = self.term.selected();
                let topic = if !selected.is_empty() {
                    selected
                } else if !self.field.selected().is_empty() {
                    self.field.selected().to_vec()
                } else {
                    shell::draft_topic(self.field.text())
                };
                if let Some(sh) = &mut self.shell {
                    sh.pending.request_help(topic);
                    if let Some((topic, cwd)) = sh.pending.idle_help(&sh.clear, sh.errs.is_some()) {
                        let help = shell::help_with_keys(&topic, settings_get);
                        self.term.prompt(cwd, Some(&help));
                    } else if sh.pending.running() {
                        self.note(b"help queued");
                    }
                } else {
                    self.term.push(&shell::help_with_keys(&topic, settings_get), false);
                }
                return;
            }
            (0x67, true) => return self.open_location(),
            (K_LEFT | K_RIGHT, true) => {
                for _ in 0..=self.field.text().len() {
                    self.field.key(code, mods & MOD_SHIFT);
                }
                return;
            }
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
                if let Some(sh) = &self.shell
                    && sh.out.len() + sh.pending.held() < OUT_MAX
                {
                    self.input(AfterPrompt::Eof);
                }
                return;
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
            let stdout = sh.from.filter(|_| !sh.pending.prompt_queued());
            let order = if self.errs_first {
                [sh.errs, stdout]
            } else {
                [stdout, sh.errs]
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
                    sh.pending.discard_input();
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
                if !err
                    && !sh.pending.prompt_queued()
                    && self.log
                    && let Some(result) = sh.pending.result
                {
                    debug(
                        format!(
                            "term status {} duration {:?}",
                            result.status, result.seconds
                        )
                        .as_bytes(),
                    );
                }
                self.term.finish_stream(err);
                // Give the matching marker a chance to release the prompt before
                // reading a later command's stderr or clear.
                if sh.pending.prompt_queued() {
                    break;
                }
                continue;
            }
            if sh.pending.styled(err) {
                self.term.push_shell(m, err);
            } else {
                self.term.push(m, err);
            }
        }
        if let Some((topic, cwd)) = sh.pending.take_prompt(&sh.clear, sh.errs.is_some()) {
            let help = topic.map(|q| shell::help_with_keys(&q, settings_get));
            self.term.prompt(cwd, help.as_deref());
            changed = true;
        } else if changed && self.log && sh.pending.prompt_queued() {
            debug(b"term prompt held");
        }
        while !sh.out.is_empty() && wait_poll(&[sh.to]) == 0 {
            sh.pending.input_full = false;
            if let Some(m) = sh.out.pop_front()
                && send(sh.to, &m) < 0
            {
                sh.out.clear(); // the shell's input is gone
                sh.pending.discard_input();
            }
        }
        // A held prompt masks stdout. After stderr EOF, first let the next
        // pump observe any queued stdout (including closure) before sending.
        while sh.out.is_empty() && sh.pending.held() != 0 && !sh.pending.holding() {
            let live = sh.from.is_some() && wait_poll(&[sh.proc]) == 1;
            if live && sh.from.is_some_and(|h| wait_poll(&[h]) == 0) {
                break;
            }
            let Some(action) = sh.pending.forward(live, |bytes| {
                (wait_poll(&[sh.to]) == 0).then(|| send(sh.to, bytes) == 0)
            }) else {
                break;
            };
            match action {
                AfterPrompt::Line(line) => {
                    Self::publish(&mut self.term, &mut self.history, self.log, &line);
                }
                AfterPrompt::Display(text, err) => self.term.push(&text, err),
                AfterPrompt::Eof => {}
            }
            changed = true;
        }
        // A send can clear the footer without producing any output or key event.
        changed |= sh.pending.footer_changed();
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
        let mut hs = Vec::new();
        if let Some(sh) = &self.shell {
            hs.extend(sh.clear.readable(sh.from.filter(|_| !sh.pending.prompt_queued())));
            hs.extend(sh.clear.readable(sh.errs));
            if !sh.out.is_empty() || sh.pending.held() != 0 && !sh.pending.holding() {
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
        self.logged = self.term.layout(w as i64 - 8, h as i64 - 36, self.logged);
        self.field.r = field_rect(self.size);
        let lines = self.term.done() - self.term.first();
        let (cols, rows) = (self.term.cols(), self.term.rows());
        self.note(format!("size {cols}x{rows} lines {lines}").as_bytes());
    }

    fn new() -> Self {
        let mut pane = Self {
            term: Term::new(4, 4, W as i64 - 8, H as i64 - 36),
            field: TextField::new(field_rect((W, H)), FIELD_MAX),
            history: load_history().unwrap_or_default(),
            shell: None,
            log: args().nth(1) == Some(b"log"),
            logged: (0, 0),
            size: (W, H),
            errs_first: false,
            zoom: 1,
            search: None,
        };
        pane.start_shell();
        pane
    }

    fn status(&self) -> alloc::string::String {
        let Some(sh) = &self.shell else {
            return "ended".into();
        };
        if sh.pending.input_full {
            return "Input full".into();
        }
        if sh.pending.running() {
            return "running".into();
        }
        let Some(r) = sh.pending.result else {
            return "ready".into();
        };
        let time = match r.seconds {
            None => "?".into(),
            Some(0) => "<1s".into(),
            Some(65534) => "65534s+".into(),
            Some(n) => format!("{n}s"),
        };
        format!("{} {time}", r.status)
    }

    fn draw(&mut self, h: u64, area: Rect, look: &mut Look, active: bool) {
        let (x, y, w, height) = area.parts();
        let mut px = vec![ui::pal().bg; (w * height) as usize];
        let Some(canvas) = Canvas::new(&mut px, w as usize) else {
            return;
        };
        let mut c = canvas.styled(look, self.zoom);
        self.term.draw(&mut c, false);
        let (width, high) = (self.size.0 as i64, self.size.1 as i64);
        let footer = Rect::new(4, high - 28, (width - 8).max(0), 24);
        c.chrome(footer, ui::pal().field, active);
        let base = field_rect(self.size);
        let (_, _, fw, _) = base.parts();
        if let Some(s) = &mut self.search {
            s.query.r = base;
            s.query.draw(&mut c, active);
            let label = if s.history {
                b"History".as_slice()
            } else {
                b"Find"
            };
            c.mono(fw + 10, high - 24, label, 8, ui::pal().focus);
            let preview = self.preview();
            c.fill(Rect::new(4, high - 50, (width - 8).max(0), 20), ui::pal().sel);
            c.mono(
                8,
                high - 48,
                &preview,
                ((width - 16) / 8).max(0) as usize,
                ui::pal().fg,
            );
        } else {
            // Keep the directory beside the draft even if output is scrolled away.
            let cwd = self
                .shell
                .as_ref()
                .and_then(|sh| sh.pending.idle_directory())
                .unwrap_or_default();
            // At most fw / 3 + 12 <= fw pixels, so the field width stays at least 0.
            let shown = cwd.len().min((fw / 24) as usize);
            let inset = if shown == 0 { 0 } else { shown as i64 * 8 + 12 };
            c.mono(9, high - 24, &cwd[cwd.len() - shown..], shown, ui::pal().focus);
            self.field.r = Rect::new(4 + inset, high - 28, fw - inset, 24);
            self.field.draw(&mut c, active);
            let status = self.status();
            c.mono(fw + 10, high - 24, status.as_bytes(), 12, ui::pal().fg);
        }
        let r = window_draw(h, x as u32, y as u32, w as u32, &px);
        if r < 0 {
            debug(format!("draw failed {r}").as_bytes());
        }
    }
}

struct Search {
    history: bool,
    query: TextField,
    skip: usize,
}

struct Tab {
    panes: Vec<Pane>,
    focus: usize,
    vertical: bool,
}

impl Tab {
    fn new() -> Self {
        Self {
            panes: vec![Pane::new()],
            focus: 0,
            vertical: false,
        }
    }

    fn area(&self, size: (usize, usize), top: usize, i: usize) -> Rect {
        term::pane_area(size, top, self.panes.len(), self.vertical, i)
    }
}

struct Desktop {
    tabs: Vec<Tab>,
    current: usize,
    size: (usize, usize),
    active: bool,
    pressed: bool,
}

impl Desktop {
    fn top(&self) -> usize {
        if self.tabs.len() > 1 {
            24.min(self.size.1)
        } else {
            0
        }
    }

    fn layout(&mut self) {
        let top = self.top();
        for tab in &mut self.tabs {
            for i in 0..tab.panes.len() {
                let (_, _, w, h) = tab.area(self.size, top, i).parts();
                let p = &mut tab.panes[i];
                p.resize(w as usize / p.zoom, h as usize / p.zoom);
            }
        }
    }

    /// Ctrl+Q and the window's close end every pane's shell and its stages, hidden tabs
    /// included, before Term exits: a child process does not end with its owner.
    fn quit(&mut self) -> ! {
        for p in self.tabs.iter_mut().flat_map(|t| t.panes.iter_mut()) {
            if let Some(sh) = p.shell.take() {
                sh.end();
            }
        }
        if let Some(p) = self.tabs.first_mut().and_then(|t| t.panes.first_mut()) {
            p.note(b"bye");
        }
        exit(0);
    }

    fn key(&mut self, code: u32, mods: u32) {
        let count: usize = self.tabs.iter().map(|t| t.panes.len()).sum();
        let n = self.tabs.len();
        let tab = &mut self.tabs[self.current];
        let single = tab.panes.len() == 1;
        let p = &mut tab.panes[tab.focus];
        if mods & MOD_CTRL == 0 || mods & (MOD_ALT | MOD_SUPER) != 0 {
            return p.key(code, mods);
        }
        match u8::try_from(code).ok().map(|b| b.to_ascii_lowercase()) {
            Some(b'\t') => {
                self.current = (self.current + if mods & MOD_SHIFT != 0 { n - 1 } else { 1 }) % n
            }
            Some(b't') if count < 3 => {
                self.tabs.push(Tab::new());
                self.current = n;
            }
            Some(k @ (b'h' | b'j')) if count < 3 && single => {
                tab.vertical = k == b'j';
                tab.panes.push(Pane::new());
                tab.focus = 1;
            }
            Some(b'h' | b'j' | b't') => return p.say(b"pane limit"),
            Some(b'o') => tab.focus = (tab.focus + 1) % tab.panes.len(),
            Some(b'q') => return self.quit(),
            Some(b'w') => {
                if count == 1 {
                    return self.quit();
                }
                if let Some(sh) = p.shell.take() {
                    sh.end();
                }
                tab.panes.remove(tab.focus);
                tab.focus = 0;
                if tab.panes.is_empty() {
                    self.tabs.remove(self.current);
                    self.current = self.current.min(self.tabs.len() - 1);
                }
            }
            Some(b'+' | b'=') => p.zoom = 2,
            Some(b'-' | b'0') => p.zoom = 1,
            _ => return p.key(code, mods),
        }
        self.layout();
        let t = &mut self.tabs[self.current];
        t.panes[t.focus]
            .note(format!("focus tab {} pane {}", self.current + 1, t.focus + 1).as_bytes());
    }

    fn pointer(&mut self, ev: [u32; 4]) {
        let (x, y) = (i64::from(ev[1] as i32), i64::from(ev[2] as i32));
        let top = self.top();
        let down = ev[3] & 1 != 0;
        let press = ev[0] == EV_POINTER && down && !self.pressed;
        if ev[0] == EV_POINTER {
            self.pressed = down;
        }
        if press && y >= 0 && y < top as i64 && x >= 0 {
            self.current =
                (x as usize / (self.size.0 / self.tabs.len()).max(1)).min(self.tabs.len() - 1);
            return;
        }
        let tab = &mut self.tabs[self.current];
        for i in 0..tab.panes.len() {
            let area = tab.area(self.size, top, i);
            if area.contains(x, y) {
                if ev[0] == EV_WHEEL {
                    let p = &mut tab.panes[i];
                    p.term.wheel(ev[3] as i32);
                    p.note(format!("wheel {}", ev[3] as i32).as_bytes());
                    return;
                }
                if press {
                    tab.focus = i;
                }
            }
            if ev[0] == EV_POINTER && (i == tab.focus || !down) {
                let (left, top, _, _) = area.parts();
                let p = &mut tab.panes[i];
                let (a, b) = ((x - left) / p.zoom as i64, (y - top) / p.zoom as i64);
                p.term.pointer(a, b, ev[3]);
                if let Some(s) = &mut p.search {
                    s.query.pointer(a, b, ev[3]);
                } else {
                    p.field.pointer(a, b, ev[3]);
                }
            }
        }
    }

    fn draw(&mut self, h: u64, look: &mut Look) {
        let top = self.top();
        if top != 0 {
            let w = self.size.0;
            let mut px = vec![ui::pal().bg; w * top];
            if let Some(canvas) = Canvas::new(&mut px, w) {
                let mut c = canvas.styled(look, 1);
                let width = w / self.tabs.len();
                for (i, t) in self.tabs.iter().enumerate() {
                    let x = (i * width) as i64;
                    let p = &t.panes[t.focus];
                    let cwd = p
                        .shell
                        .as_ref()
                        .and_then(|sh| sh.pending.idle_directory())
                        .unwrap_or(b"");
                    let label = format!(
                        " {}  {}  {}",
                        i + 1,
                        p.status(),
                        alloc::string::String::from_utf8_lossy(cwd)
                    );
                    if i == self.current {
                        c.fill(Rect::new(x, 0, width as i64, 24), ui::pal().sel);
                    }
                    c.mono(x, 4, label.as_bytes(), width / 8, ui::pal().fg);
                }
                window_draw(h, 0, 0, w as u32, &px);
            }
        }
        let tab = &mut self.tabs[self.current];
        for i in 0..tab.panes.len() {
            let area = tab.area(self.size, top, i);
            tab.panes[i].draw(h, area, look, self.active && tab.focus == i);
        }
    }
}

fn main() -> u32 {
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    ui::load_theme(settings_get);
    let mut look = Look::new(
        include_bytes!("../fonts/Sans.TTF"),
        include_bytes!("../fonts/Mono.TTF"),
    );
    let mut app = Desktop {
        tabs: vec![Tab::new()],
        current: 0,
        size: (W, H),
        active: true,
        pressed: false,
    };
    let mut dirty = true;
    loop {
        loop {
            match window_event(h) {
                Ok(Some(ev)) => {
                    match ev[0] {
                        EV_KEY => app.key(ev[1], ev[2]),
                        EV_POINTER | EV_WHEEL => app.pointer(ev),
                        EV_FOCUS => app.active = ev[1] == 1,
                        EV_RESIZE => {
                            app.size = (ev[1] as usize, ev[2] as usize);
                            app.layout();
                        }
                        EV_CLOSE => app.quit(),
                        EV_SETTINGS => {
                            ui::load_theme(settings_get);
                        }
                        _ => {}
                    }
                    dirty = true;
                }
                Ok(None) => break,
                Err(_) => return 1,
            }
        }
        let mut waits = vec![h];
        for t in &mut app.tabs {
            for p in &mut t.panes {
                dirty |= p.pump();
                p.log_lines();
                waits.extend(p.waits());
            }
        }
        if dirty {
            app.draw(h, &mut look);
            dirty = false;
        }
        // Three shells plus the window fit in eight slots unless writes
        // are backpressured. Retry all queues fairly in that case.
        if waits.len() <= 8 {
            wait_any(&waits);
        } else {
            yield_now();
        }
    }
}
