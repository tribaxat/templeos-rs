//! `AgentPanel`, the desktop's agent panel (AD15, #60, docs/AD15-Agent.md): the panel's
//! `Agent` button queues its launch, and the session supervisor starts it with streams. It
//! runs the agent runtime from the selected image (installed Agent in fixtures) as its
//! child, shows the transcript in a `klib::term` scrollback and, above it, the task's status,
//! the model's plan, the running command, the last result and the build location. The diff of
//! a patch is in the transcript.
//!
//! The first line typed is the project; later lines go to the agent. Ctrl+C or the `Cancel`
//! button sends `cancel`; Ctrl+Q or a close request ends the agent (`quit`) and then the panel.
//! A line starting `install ` is refused: only the confirmation below answers an install request.
//!
//! An install is a system operation (AD16): when the agent writes `agent install? <project>`
//! for this panel's project, the panel asks the user, drops the keys already queued, and reads
//! the answer only from key events of its own window: `y` writes `install? <project>` to its
//! standard output for the supervisor, which checks the build and installs it and answers
//! `install <status>` on the panel's standard input, which the panel passes on; `n` or Esc
//! answers `install refused`. No text of the model or of a tool can confirm: they reach the
//! panel only as lines of the agent's output after `agent say ` or `agent | `, and the panel
//! takes no answer from the supervisor it did not ask for. Every other line the panel writes
//! starts `panel `, with bytes outside printable ASCII shown as `?`.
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
#[path = "../../klib/src/term.rs"]
mod term;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../klib/src/ui.rs"]
mod ui;

use alloc::format;
use alloc::vec::Vec;
use look::Look;
use term::Term;
use tos::*;
use ui::{Canvas, Edit, Rect, TextField};

const W: usize = 560;
const H: usize = 360;
const LABELS: [&[u8]; 7] = [b"Status", b"Plan", b"Running", b"Result", b"Build", b"Project", b"Budget"];
const TOP: i64 = 8 + 8 * ui::ROW;
/// Messages read per turn, so a flood cannot hold off the window.
const READS: usize = 16;
/// A line of the agent longer than this is cut.
const LINE_MAX: usize = 16 << 10;
/// The name rule of a project (AD15): `<project>.WRK` must fit the file service's 37 bytes.
const PROJECT_MAX: usize = 33;

/// Printable ASCII as it is, every other byte as `?`.
fn clean(b: &[u8]) -> Vec<u8> {
    b.iter().map(|&c| if (0x20..0x7F).contains(&c) { c } else { b'?' }).collect()
}

fn product() -> bool {
    // Only process_spawn of the fixed image gets this argument without a cwd.
    cfg!(session_panel) && cwd().is_none() && args().next() == Some(b"session".as_slice())
}

fn report(parts: &[&[u8]]) {
    let mut l = parts.concat();
    if cfg!(session_trace) && !product() { debug(&l); }
    if product() {
        // A production conversation stays in its window and workspace.
        if !cfg!(session_trace) { return; }
        // A transcript never spills into a second message that could be read as control.
        l.truncate(256);
        stdout(&l);
        return;
    }
    l.push(b'\n');
    stdout(&l);
}

fn control(op: &[u8], p: &[u8]) {
    if product() {
        stdout(&[op, b" ", p].concat());
    }
}

/// Lines of a stream as they arrive.
#[derive(Default)]
struct Lines {
    held: Vec<u8>,
    /// A line was cut at `LINE_MAX`: its rest, up to its newline, is dropped, so no part of it
    /// is ever read as a line of its own.
    skip: bool,
}

impl Lines {
    fn push(&mut self, m: &[u8], mut line: impl FnMut(&[u8])) {
        self.held.extend_from_slice(m);
        while let Some(i) = self.held.iter().position(|&c| c == b'\n') {
            if !core::mem::take(&mut self.skip) {
                line(&self.held[..i]);
            }
            self.held.drain(..=i);
        }
        if self.held.len() > LINE_MAX {
            if !self.skip {
                line(&self.held[..LINE_MAX]);
            }
            self.held.clear();
            self.skip = true;
        }
    }
}

struct Agent {
    proc: u64,
    to: u64,
    from: Option<u64>,
    lines: Lines,
}

struct App {
    h: u64,
    term: Term,
    history: Term,
    raw: bool,
    actions: Vec<u8>,
    open_error: Option<Vec<u8>>,
    field: TextField,
    agent: Option<Agent>,
    project: Vec<u8>,
    view: [Vec<u8>; LABELS.len()],
    /// The next `say` line that is not a call is the plan: the first text of a reply.
    plan_next: bool,
    /// The running tool is the remote build, whose adapter names the build location.
    building: bool,
    /// An install or launch request waits for the user's own key.
    confirm: bool,
    /// The question has been drawn and the keys queued before it dropped: keys may answer.
    armed: bool,
    /// The user confirmed; the supervisor's answer is awaited.
    asked: bool,
    launch_tool: Option<(u64, Vec<u8>)>,
    launch: Option<Vec<u8>>,
    install_tool: Option<u64>,
    /// Monotonic for this channel, even across workspace changes and record resets.
    sequence: u64,
    /// The supervisor's lines on standard input.
    input: Lines,
    stdin_open: bool,
    quitting: bool,
    active: bool,
    /// The pointer's buttons at its last event, so a held press cancels once.
    buttons: u32,
    size: (usize, usize),
    look: Look,
}

fn field_rect(h: usize) -> Rect {
    Rect::new(4, h as i64 - 28, W as i64 - 76, 24)
}

fn cancel_rect(h: usize) -> Rect {
    Rect::new(W as i64 - 68, h as i64 - 28, 64, 24)
}

fn app_ok(p: &[u8]) -> bool {
    !p.is_empty()
        && p.len() <= 37
        && p[0] != b'.'
        && !p.last_chunk::<2>().is_some_and(|s| s.eq_ignore_ascii_case(b".Z"))
        && p.iter().all(|&c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

fn project_ok(p: &[u8]) -> bool {
    p.len() <= PROJECT_MAX && app_ok(p)
}

fn number(s: &[u8]) -> Option<u64> {
    core::str::from_utf8(s).ok()?.parse().ok()
}

impl App {
    fn visible(&mut self) -> &mut Term {
        if self.raw { &mut self.term } else { &mut self.history }
    }

    fn reset_view(&mut self) {
        self.field = TextField::new(field_rect(self.size.1), 240);
        self.term.clear();
        self.history.clear();
        self.raw = false;
        self.actions.clear();
        self.open_error = None;
        self.view = Default::default();
        self.building = false;
        self.plan_next = false;
        self.set(5, &self.project.clone());
        if !product() && self.project.is_empty() && self.field.text().is_empty()
            && self.view.iter().all(Vec::is_empty) && self.term.line(self.term.first()).is_none()
            && self.history.line(self.history.first()).is_none() && !self.raw {
            report(&[b"panel chooser cleared"]);
        }
    }

    fn set(&mut self, i: usize, v: &[u8]) {
        let v = clean(v);
        if self.view[i] != v {
            report(&[b"panel view ", LABELS[i].trim_ascii(), b" ", &v]);
            self.view[i] = v;
        }
    }

    /// A line of the panel's own in the transcript and the log.
    fn note(&mut self, text: &[u8]) {
        self.history.push(&[b"[", text, b"]\n"].concat(), true);
        self.term.push(&[b"[", text, b"]\n"].concat(), true);
        report(&[b"panel ", text]);
    }

    fn start(&mut self, project: &[u8]) {
        self.reset_view();
        self.set(0, b"enter a project name");
        if product() {
            let (op, p) = match project.iter().position(|&c| c == b' ') {
                Some(i) => (&project[..i], &project[i+1..]),
                None => (b"open".as_slice(), project),
            };
            if !app_ok(p) || (matches!(op, b"new" | b"open") && !project_ok(p)) {
                return self.note(b"Enter a valid project or application name");
            }
            match op {
                b"export" => {
                    self.sequence = self.sequence.saturating_add(1);
                    return control(op, &[p, format!(" {}", self.sequence).as_bytes()].concat());
                }
                b"previous" | b"restore" => return control(op, p),
                b"new" => {
                    let r = project_create(p);
                    if r != 0 {
                        return self.note(format!("Create failed ({r}); open an existing project by name").as_bytes());
                    }
                    let path = [p, b"/tos.rs"].concat();
                    if files_write(&[(&path, include_bytes!("../sdk/tos.rs"))]) != 1 {
                        remove(p);
                        return self.note(b"SDK write failed; check free space and retry new");
                    }
                }
                b"open" => {
                    // E_LIMIT means the directory exists but has entries. Query
                    // with no output room so even a large listing stays cheap.
                    if !matches!(dir_list(p, &mut []), 0 | E_LIMIT) {
                        return self.note(b"Cannot open workspace; use new NAME to create it");
                    }
                }
                _ => return self.note(b"Use new NAME, NAME, export APP, previous APP or restore APP"),
            }
            return self.run_agent(p);
        }
        if !project_ok(project) {
            return self.note(b"a project name is 1 to 33 of A-Z a-z 0-9 _ . - without a leading dot");
        }
        self.run_agent(project);
    }

    fn run_agent(&mut self, project: &[u8]) {
        let req = [&2u32.to_le_bytes()[..], b"Agent\0", project, b"\0/\0"].concat();
        let mut h = [0u64; 4];
        let r = launch(&req, 0, &mut h);
        if r < 0 {
            return self.note(format!("the agent cannot start ({r}); Enter a project to try again").as_bytes());
        }
        self.project = project.to_vec();
        self.reset_view();
        self.set(0, b"opening workspace");
        control(b"open", project);
        self.agent = Some(Agent { proc: h[0], to: h[1], from: Some(h[2]), lines: Lines::default() });
        self.note(&[b"start ", project].concat());
    }

    fn send(&mut self, line: &[u8]) {
        if let Some(a) = &self.agent {
            send(a.to, &[line, b"\n"].concat());
        }
    }

    fn submit(&mut self) {
        let line = self.field.text().to_vec();
        self.field = TextField::new(field_rect(self.size.1), 240);
        if self.agent.is_none() {
            return self.start(&line);
        }
        if product() && line.trim_ascii().starts_with(b"launch ") {
            return self.note(b"Launch replies come only from the session");
        }
        if line.trim_ascii().starts_with(b"install ") {
            return self.note(b"refused: an install is answered only by its confirmation");
        }
        self.term.push(&[b"> ", &line[..], b"\n"].concat(), false);
        self.history.push(&[b"You: ", &line[..], b"\n"].concat(), false);
        self.send(&line);
    }

    fn cancel(&mut self) {
        if self.agent.is_some() {
            if self.confirm || self.asked {
                self.set(0, b"active - cancellation requested");
            }
            control(b"cancel", &self.project);
            self.install_tool = None;
            self.launch_tool = None;
            self.launch = None;
            self.confirm = false;
            self.asked = false;
            self.send(b"cancel");
            self.note(b"cancel");
        }
    }

    /// The user's answer to an install or launch request, from this window's keys.
    fn answer(&mut self, yes: bool) {
        self.confirm = false;
        self.set(0, if yes { b"active - approved" } else { b"active - declining request" });
        let p = self.project.clone();
        if let Some(ticket) = &self.launch {
            if yes {
                self.asked = true;
                control(b"launch", ticket);
                self.note(b"launch confirmed");
            } else {
                let ticket = self.launch.take().unwrap_or_default();
                control(b"cancel", &p);
                self.send(&[b"launch ", &ticket[..], b" refused"].concat());
                self.note(b"launch refused");
            }
            return;
        }
        if yes {
            self.asked = true;
            self.note(&[b"confirmed ", &p[..]].concat());
            if product() {
                control(b"install", &[&p[..], format!(" {}", self.sequence).as_bytes()].concat());
            } else {
                report(&[b"install? ", &p]);
            }
        } else {
            control(b"cancel", &p);
            self.note(&[b"refused ", &p[..]].concat());
            self.send(b"install refused");
        }
    }

    fn key(&mut self, code: u32, mods: u32) {
        let ctrl = mods & (MOD_CTRL | MOD_ALT) == MOD_CTRL;
        match (code | 0x20, ctrl) {
            #[cfg(session_trace)]
            (0x69, true) => {
                // Process list v1, first slot: state and CPU milliseconds (I111).
                let mut record = [0; 96];
                if process_list(&mut record) == 1 && record[0] == 1 && record[4] == 80 {
                    let mut ms = [0; 8];
                    ms.copy_from_slice(&record[32..40]);
                    self.note(format!("session state {} ms {}", record[24], u64::from_le_bytes(ms)).as_bytes());
                }
                return;
            }
            (0x63, true) => return self.cancel(),
            (0x68, true) | (0x72, true) => {
                self.raw = code | 0x20 == 0x72;
                report(&[if self.raw { b"panel raw" } else { b"panel history" }]);
                return;
            }
            (0x71, true) => {
                if self.agent.is_none() {
                    report(&[b"panel bye"]);
                    exit(0);
                }
                // What runs is cancelled first, so the agent reads the quit soon.
                self.cancel();
                self.quitting = true;
                self.note(b"closing when the agent has ended");
                return self.send(b"quit");
            }
            _ => {}
        }
        if self.confirm {
            if !self.armed {
                return;
            }
            match code {
                0x79 if mods == 0 => self.answer(true),
                0x6E | 0x1B if mods == 0 => self.answer(false),
                _ => {}
            }
            return;
        }
        match code {
            K_UP | K_DOWN => self.visible().scroll(1, code == K_UP),
            _ => {
                if let Edit::Enter = self.field.key(code, mods) {
                    self.submit();
                }
            }
        }
    }

    /// Once the question is drawn, the key events queued before answer nothing: they were
    /// typed before the question was on the screen. A close request is no answer: it still
    /// ends the agent and the panel.
    fn arm(&mut self) {
        let mut repaint = false;
        while let Ok(Some(ev)) = window_event(self.h) {
            match ev[0] {
                EV_POINTER => self.buttons = ev[3],
                EV_FOCUS => self.active = ev[1] == 1,
                EV_RESIZE => self.resize(ev[1] as usize, ev[2] as usize),
                EV_CLOSE => self.key(u32::from(b'q'), MOD_CTRL), // as Ctrl+Q
                EV_SETTINGS => {
                    repaint |= ui::load_theme(settings_get);
                }
                _ => {}
            }
        }
        self.armed = true;
        if repaint {
            self.draw();
        }
    }

    /// One line of the agent's standard output.
    fn line(&mut self, raw: &[u8]) {
        report(&[b"panel agent ", &clean(raw)]);
        let Some(l) = raw.strip_prefix(b"agent ") else {
            return self.term.push(&[raw, b"\n"].concat(), true);
        };
        self.term.push(&[l, b"\n"].concat(), l.starts_with(b"@error"));
        let field = |p: &[u8]| l.strip_prefix(p);
        if let Some(r) = field(b"actions ") {
            self.actions = clean(r);
        } else if let Some(r) = field(b"history ") {
            self.history.push(&[&clean(r)[..], b"\n"].concat(), false);
        } else if let Some(r) = field(b"detail ") {
            self.history.push(&[b"Detail ", &clean(r)[..], b"\n"].concat(), false);
        } else if let Some(r) = field(b"progress ") {
            self.set(6, r);
        } else if let Some(r) = field(b"say ") {
            if self.plan_next && !r.starts_with(b"@") {
                self.plan_next = false;
                self.set(1, r);
                self.history.push(&[b"Agent: ", &clean(r)[..], b"\n"].concat(), false);
            }
        } else if let Some(r) = field(b"exchange ") {
            self.actions.clear();
            self.plan_next = true;
            self.set(0, b"active");
            self.set(2, &[b"exchange ", r].concat());
        } else if let Some(r) = field(b"tool ") {
            self.set(0, b"active");
            self.set(2, r);
            self.history.push(&[b"Step ", &clean(r)[..], b"\n"].concat(), false);
            // Only the build tool's own lines name the build location: a model's arguments or
            // another tool's output could hold the same words.
            let call = r.splitn(2, |&c| c == b' ').nth(1).unwrap_or(b"");
            self.install_tool = r.split(|&c| c == b' ').next().and_then(number)
                .filter(|_| call.starts_with(b"install location supervisor "));
            self.launch_tool = call.strip_prefix(b"launch ").and_then(|args| {
                let app = args.split(|&c| c == b' ').next()?;
                let id = number(r.split(|&c| c == b' ').next()?)?;
                app_ok(app).then(|| (id, app.to_vec()))
            });
            self.building = call.starts_with(b"build ");
            if self.building
                && let Some(i) = r.windows(10).rposition(|w| w == b" location ")
            {
                let loc = &r[i + 10..];
                let end = loc.windows(10).position(|w| w == b" deadline ").unwrap_or(loc.len());
                self.set(4, &loc[..end]);
            }
        } else if let Some(r) = field(b"| ") {
            if let Some(loc) =
                r.strip_prefix(b"rbuild Build location: ").or_else(|| r.strip_prefix(b"build Build location: "))
                && self.building
            {
                self.set(4, loc);
            }
        } else if let Some(r) = field(b"result ") {
            control(b"cancel", &self.project);
            self.install_tool = None;
            self.launch_tool = None;
            self.launch = None;
            self.building = false;
            self.confirm = false;
            self.asked = false;
            self.history.push(&[b"Result ", &clean(r)[..], b"\n"].concat(), false);
            self.set(3, r);
            self.set(2, b"-");
        } else if let Some(request) = field(b"install? ") {
            let mut parts = request.split(|&c| c == b' ');
            let Some(p) = parts.next() else { return };
            if p == &self.project[..] && !self.asked && !self.confirm && !self.quitting
                && (product() || request == p) {
                if product() {
                    let (Some(id), Some(until)) = (parts.next().and_then(number), parts.next().and_then(number)) else { return };
                    if parts.next().is_some() || self.install_tool.take() != Some(id) { return; }
                    self.sequence = self.sequence.saturating_add(1);
                    control(b"arm", &[p, format!(" {} {until}", self.sequence).as_bytes()].concat());
                }
                self.confirm = true;
                self.armed = false;
                self.set(0, &[b"install ", p, b"? y installs, n refuses"].concat());
                self.note(&[b"confirm? ", p].concat());
            }
        } else if product() && let Some(q) = field(b"launch? ") {
            let mut fields = q.split(|&c| c == b' ');
            if !self.quitting && !self.confirm && !self.asked
                && let Some((id, app)) = self.launch_tool.take()
                && fields.next() == Some(self.project.as_slice())
                && fields.next() == Some(app.as_slice())
                && fields.next().and_then(number) == Some(id)
                && let Some(deadline) = fields.next().and_then(number)
                && fields.next().is_none()
                && clock_time().is_some_and(|now| now < deadline) {
                self.sequence = self.sequence.saturating_add(1);
                let ticket = [q, format!(" {}", self.sequence).as_bytes()].concat();
                control(b"expect", &ticket);
                self.launch = Some(ticket);
                self.confirm = true;
                self.armed = false;
                self.set(0, &[b"launch ", &app[..], b"? y launches, n refuses"].concat());
                self.note(&[b"launch? ", &app[..]].concat());
            }
        } else if let Some(r) = field(b"work ").or_else(|| field(b"end ")) {
            if r.starts_with(b"new ") {
                self.reset_view();
            }
            self.confirm = false;
            self.asked = false;
            self.set(0, r);
            self.set(2, b"-");
            if r.starts_with(b"incomplete model") {
                self.note(b"Offline: use Editor or Terminal for tests and local builds.");
            }
        } else if l.starts_with(b"retained state") {
            self.open_error = Some(clean(&l[..l.len().min(160)]));
        } else {
            self.history.push(&[&clean(l)[..], b"\n"].concat(), true);
        }
    }

    /// What the main loop waits on: the window and every handle `pump` would act on.
    fn waits(&self) -> Vec<u64> {
        let mut hs = alloc::vec![self.h];
        if self.stdin_open {
            hs.push(block().handles[1]);
        }
        if let Some(a) = &self.agent {
            hs.push(a.from.unwrap_or(a.proc));
        }
        hs
    }

    /// Reads what the agent and the supervisor wrote, without blocking; whether anything did.
    fn pump(&mut self) -> bool {
        let mut changed = false;
        let mut buf = [0u8; CHUNK];
        let stdin = block().handles[1];
        while self.stdin_open && wait_poll(&[stdin]) == 0 {
            let n = recv(stdin, &mut buf);
            if n < 0 {
                self.stdin_open = false;
                if product() { exit(1); }
                break;
            }
            let mut got = Vec::new();
            self.input.push(&buf[..n as usize], |l| got.push(l.to_vec()));
            for l in got {
                if product() && let Some(reply) = l.strip_prefix(b"install ") {
                    let prefix = format!("{} ", self.sequence);
                    if let Some(status) = reply.strip_prefix(prefix.as_bytes()) && core::mem::take(&mut self.asked) {
                        self.send(&[b"install ", status].concat());
                    }
                } else if l.starts_with(b"install ") && core::mem::take(&mut self.asked) {
                    self.send(&l);
                } else if let Some(reply) = l.strip_prefix(b"launch ") {
                    if self.asked && let Some(ticket) = &self.launch
                        && reply.strip_prefix(ticket.as_slice()).is_some_and(|s| s.starts_with(b" ")) {
                        self.asked = false;
                        self.launch = None;
                        self.send(&l);
                    }
                } else if let Some(text) = l.strip_prefix(b"desktop ") {
                    if self.agent.is_none() {
                        self.set(0, text);
                    }
                    self.note(text);
                    changed = true;
                } else {
                    report(&[b"panel ignored a line from the session: ", &clean(&l)]);
                }
            }
        }
        let Some(a) = &mut self.agent else { return changed };
        let mut got = Vec::new();
        for _ in 0..READS {
            let Some(from) = a.from else { break };
            if wait_poll(&[from]) != 0 {
                break;
            }
            let n = recv(from, &mut buf);
            changed = true;
            if n < 0 {
                close(from);
                a.from = None;
                break;
            }
            a.lines.push(&buf[..n as usize], |l| got.push(l.to_vec()));
        }
        for l in got {
            self.line(&l);
        }
        let Some(a) = &self.agent else { return changed };
        if a.from.is_none() && wait_poll(&[a.proc]) == 0 {
            let code = wait(a.proc);
            close(a.proc);
            close(a.to);
            self.agent = None;
            self.install_tool = None;
            control(b"end", &self.project);
            let error = self.open_error.take();
            self.project.clear();
            self.reset_view();
            self.launch_tool = None;
            self.launch = None;
            self.confirm = false;
            self.asked = false;
            if let Some(reason) = error {
                self.set(0, b"cannot restore task; enter another project");
                self.note(&reason);
            } else if code == 0 {
                self.set(0, b"project closed - enter a project name");
            } else {
                self.set(0, b"agent stopped; reopen project or use Editor / Terminal");
            }
            self.set(2, b"-");
            self.note(format!("agent ended with {code}; Enter a project to start again").as_bytes());
            if self.quitting {
                report(&[b"panel bye"]);
                exit(0);
            }
            changed = true;
        }
        changed
    }

    fn resize(&mut self, w: usize, h: usize) {
        self.size = (w, h);
        self.term.set_height(h as i64 - TOP - 32);
        self.history.set_height(h as i64 - TOP - 32);
        self.field.r = field_rect(h);
    }

    fn draw(&mut self) {
        let (w, h) = (self.size.0.min(W), self.size.1);
        let mut px = alloc::vec![ui::pal().bg; w * h];
        let Some(c) = Canvas::new(&mut px, w) else { return };
        let mut c = c.styled(&mut self.look, 1);
        for (i, (label, v)) in LABELS.iter().zip(&self.view).enumerate() {
            let y = 4 + i as i64 * ui::ROW;
            let col = if i == 0 && self.confirm { ui::pal().focus } else { ui::pal().fg };
            c.text(4, y, label, 7, ui::pal().dim);
            c.text(4 + 8 * 8, y, v, (W - 72) / 8, col);
        }
        if self.confirm {
            c.outline(Rect::new(2, 2, W as i64 - 4, ui::ROW + 2), 2, ui::pal().focus);
        }
        let controls = [b"Ctrl+R raw  detail N [page] ", self.actions.as_slice()].concat();
        let hint: &[u8] = if self.agent.is_none() {
            b"NAME to open   new NAME   previous APP   restore APP   Ctrl+Q close"
        } else if self.raw {
            b"RAW   Ctrl+H history   Up/Down scroll   quit returns to projects"
        } else {
            &controls
        };
        c.text(4, TOP - ui::ROW - 2, hint, (W - 8) / 8, ui::pal().focus);
        if self.raw { self.term.draw(&mut c, false); } else { self.history.draw(&mut c, false); }
        self.field.draw(&mut c, self.active && !self.confirm);
        ui::button(&mut c, cancel_rect(h), b"Cancel", false, self.agent.is_some());
        let r = window_draw(self.h, 0, 0, w as u32, &px);
        if r < 0 {
            report(&[format!("panel draw failed {r}").as_bytes()]);
        }
    }
}

fn main() -> u32 {
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    ui::load_theme(settings_get);
    let mut app = App {
        h,
        term: Term::new(4, TOP, W as i64 - 8, H as i64 - TOP - 32),
        history: Term::new(4, TOP, W as i64 - 8, H as i64 - TOP - 32),
        raw: false,
        actions: Vec::new(),
        open_error: None,
        field: TextField::new(field_rect(H), 240),
        agent: None,
        project: Vec::new(),
        view: Default::default(),
        plan_next: false,
        building: false,
        confirm: false,
        armed: false,
        asked: false,
        launch_tool: None,
        launch: None,
        install_tool: None,
        sequence: 0,
        input: Lines::default(),
        stdin_open: true,
        quitting: false,
        active: true,
        buttons: 0,
        size: (W, H),
        look: Look::new(
            include_bytes!("../fonts/Sans.TTF"),
            include_bytes!("../fonts/Mono.TTF"),
        ),
    };
    app.set(0, b"no project: type its name and Enter");
    if product() {
        app.note(b"new NAME creates a workspace. Type NAME to reopen it.");
        app.note(b"export APP writes APP.XFILE. previous APP rolls back app and source.");
        app.note(b"restore APP retries source recovery. Ctrl+Q closes the panel.");
    }
    report(&[b"panel open"]);
    let mut dirty = true;
    loop {
        loop {
            match window_event(h) {
                Ok(Some(ev)) => {
                    match ev[0] {
                        EV_KEY => app.key(ev[1], ev[2]),
                        EV_POINTER => {
                            let (x, y) = (i64::from(ev[1] as i32), i64::from(ev[2] as i32));
                            app.visible().pointer(x, y, ev[3]);
                            app.field.pointer(x, y, ev[3]);
                            let press = ev[3] & 1 != 0 && app.buttons & 1 == 0;
                            // Motion with no button held changes nothing drawn.
                            let idle = ev[3] == 0 && app.buttons == 0;
                            app.buttons = ev[3];
                            if press && cancel_rect(app.size.1).contains(x, y) {
                                app.cancel();
                            }
                            if idle {
                                continue;
                            }
                        }
                        EV_WHEEL => app.visible().wheel(ev[3] as i32),
                        EV_FOCUS => app.active = ev[1] == 1,
                        EV_RESIZE => app.resize(ev[1] as usize, ev[2] as usize),
                        EV_CLOSE => app.key(u32::from(b'q'), MOD_CTRL), // as Ctrl+Q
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
        dirty |= app.pump();
        if dirty {
            app.draw();
            dirty = false;
        }
        if app.confirm && !app.armed {
            app.arm();
        }
        wait_any(&app.waits()); // until an event, a line or the agent's end (GUI11)
    }
}
