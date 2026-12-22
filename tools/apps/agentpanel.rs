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
#[path = "../../desktop/src/display.rs"]
mod display;
#[path = "../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../desktop/src/look.rs"]
mod look;
#[allow(dead_code)]
#[path = "../../klib/src/model.rs"]
mod model;
#[allow(dead_code)]
#[path = "../../desktop/src/term.rs"]
mod term;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../desktop/src/ui.rs"]
mod ui;
#[allow(dead_code, reason = "Agent writes the shared registration format")]
#[path = "chatgpt/account.rs"]
mod account;
#[path = "chatgpt/panel.rs"]
mod plan;

use alloc::format;
use alloc::vec::Vec;
use look::Look;
use term::Term;
use tos::*;
use ui::{Canvas, Edit, Rect, TextField};
use tls::credentials::{self, Slot};

#[cfg(vault_fixture)]
#[path = "../fixtures/ad15/vault.rs"]
mod fixture;

const W: usize = 560;
const H: usize = 360;
const MIN_HEIGHT: usize = 336;
const LABELS: [&[u8]; 7] = [b"Status", b"Plan", b"Running", b"Result", b"Build", b"Project", b"Budget"];
const TOP: i64 = 8 + 8 * ui::ROW;
const REVOCATION_WARNING: &[u8] = b"Remote revocation unconfirmed. Disconnect in ChatGPT settings.";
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

// A successful WS_MODAL alone also works on old kernels. Only the fixed
// loader supplies this exact area. Run.TXT splits spaces, an app_spawn
// path cannot contain ':', and app_launch must append at least a cwd NUL.
fn attested() -> bool {
    let b = block();
    let marker = b"capture: modal-v1";
    let len = (b"session".len() + marker.len() + 2) as u32;
    product() && b.argc == 2 && b.args_len == len && b.size == 56 + len
        && args().nth(1) == Some(marker.as_slice())
}

fn credential_window(parent: u64) -> Result<u64, i64> {
    if !attested() {
        return Err(E_RIGHTS);
    }
    window_child(parent, WS_MODAL, [12, 12, 416, 96])
}

/// Enter dismisses the code only after this long without any event, so a held or
/// repeated Enter cannot close it unseen. Assumes a typematic delay of at most
/// 500 ms; AD12 lets the user set a longer one, which this guard does not cover.
const QUIET_MS: u64 = 500;

/// Shows a new unlock code only in the kernel-protected modal (AD11 GUI13) until Enter
/// (`Ok(true)`), Esc, a close or focus loss (`Ok(false)`). Every return after the modal
/// opened has cleared and closed it; if that fails the process exits so the kernel
/// tears the surface down.
fn show_code(parent: u64, code: &[u8; 32]) -> Result<bool, i64> {
    let child = credential_window(parent)?;
    let mut px = alloc::vec![ui::pal().bg; 416 * 96];
    let mut rows = [[b' '; 39]; 2];
    for (i, &b) in code.iter().enumerate() {
        let (r, j) = (i / 16, i % 16);
        let at = j * 2 + j / 2; // groups of four digits
        rows[r][at] = b"0123456789abcdef"[usize::from(b >> 4)];
        rows[r][at + 1] = b"0123456789abcdef"[usize::from(b & 15)];
    }
    let drawn = if let Some(mut c) = Canvas::new(&mut px, 416) {
        c.text(16, 12, &rows[0], 39, ui::pal().fg);
        c.text(16, 36, &rows[1], 39, ui::pal().fg);
        c.text(16, 68, b"Write it down outside Eve, then Enter.", 48, ui::pal().dim);
        // The capture fixture adds the code as a scanline of distinct RGB triples.
        #[cfg(capture_fixture)]
        for (p, &b) in px.iter_mut().zip(code) { *p = 0x17cf00 | u32::from(b); }
        window_draw(child, 0, 0, 416, &px)
    } else {
        E_INVAL
    };
    for r in &mut rows { model::wipe(r); }
    px.fill(0);
    core::hint::black_box(&px);
    let shown = if drawn != 0 {
        Err(drawn)
    } else {
        #[cfg(capture_fixture)]
        stdout(b"protected");
        let mut settled = false;
        loop {
            match window_event(child) {
                Ok(Some([EV_KEY, 10, 0, _])) if settled => break Ok(true),
                Ok(Some([EV_KEY, 27, ..] | [EV_CLOSE, ..] | [EV_FOCUS, 0, ..])) => break Ok(false),
                Ok(Some(_)) => settled = false,
                // Only an event clears it; waking for one must not.
                Ok(None) => settled |= wait_timeout(&[child], QUIET_MS) == 1,
                Err(e) => break Err(e),
            }
        }
    };
    if window_draw(child, 0, 0, 416, &px) != 0 || close(child) != 0 {
        exit(1);
    }
    shown
}

fn report(parts: &[&[u8]]) {
    // Standalone AD24 has no transcript consumer. Keep tasks out of serial.
    if cfg!(ad24_panel) { return; }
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
    // Owned by this launch, never inherited by a replacement Agent.
    installing: Option<u64>,
    proc: u64,
    to: u64,
    from: Option<u64>,
    lines: Lines,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    // Save: key entry. Show: the new code in the protected modal. Confirm: the user
    // types the code back. Record: possession proved, `y` replaces the slot.
    // Model: the model name is typed (not secret). Testing: a connection test of this
    // generation runs; only its own result is taken (AD34.4).
    Locking, Choose, Plan, Model, Testing(u8), Session, Save, Show, Confirm, Record, Unlock, Forget,
    Activating(bool), Result(&'static [u8]),
}

/// A model name: 1 to 64 of A-Z a-z 0-9 . _ - : (the agent applies the same rule).
const MODEL_MAX: usize = 64;

fn model_name_ok(name: &[u8]) -> bool {
    // `sk-` refuses a pasted API key in the cleartext model field.
    (1..=MODEL_MAX).contains(&name.len()) && !name.starts_with(b"sk-")
        && name.iter().all(|&c| c.is_ascii_alphanumeric() || b"._-:".contains(&c))
}

/// Connection test generations for the panel's whole life, so a new account page never
/// reuses the number of a test still running in Agent.
static TESTS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

fn next_test() -> u8 {
    TESTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed).wrapping_add(1)
}

fn host(slot: Slot) -> &'static [u8] {
    match slot {
        Slot::Anthropic => b"api.anthropic.com",
        Slot::OpenAi => b"api.openai.com",
    }
}

fn provider(slot: Slot) -> &'static [u8] {
    match slot {
        Slot::Anthropic => b"Anthropic",
        Slot::OpenAi => b"OpenAI",
    }
}

// No TextField, clipboard, history, formatting of secrets or command strings.
// The only outgoing secret is one bounded channel message to our own child.
struct Vault {
    stage: Stage,
    plan: Option<plan::Page>,
    /// The provider chosen for the next activation; the agent switches only when one succeeds.
    slot: Option<Slot>,
    model: [u8; MODEL_MAX],
    model_len: usize,
    /// The selection before a model entry, restored by Esc, focus loss or an invalid name.
    prev: (Option<Slot>, [u8; MODEL_MAX], usize),
    /// Where builds run, as the agent reports it: local, remote or none.
    build: &'static [u8],
    /// The last outcome shown on the account page: never a secret.
    note: Vec<u8>,
    packet: [u8; model::KEY_MAX + 2],
    len: usize,
    code: [u8; 32],
    /// The code typed back while the new key waits in `packet`.
    typed: [u8; 64],
    typed_len: usize,
    /// Storage fixtures skip the display: their dummy code is known outside.
    #[cfg(vault_fixture)]
    withheld: bool,
}

impl Drop for Vault {
    fn drop(&mut self) {
        model::wipe(&mut self.packet);
        model::wipe(&mut self.code);
        model::wipe(&mut self.typed);
    }
}

/// Appends a printable key or removes the last one. False when the entry is full.
fn entry(buf: &mut [u8], len: &mut usize, k: u32) -> bool {
    if k == 8 {
        if *len > 0 {
            *len -= 1;
            model::wipe(&mut buf[*len..*len + 1]);
        }
    } else if *len == buf.len() {
        return false;
    } else {
        buf[*len] = k as u8;
        *len += 1;
    }
    true
}

impl Vault {
    fn new(stage: Stage, slot: Option<Slot>) -> Vault {
        Vault {
            stage, slot, plan: None, model: [0; MODEL_MAX], model_len: 0, prev: (None, [0; MODEL_MAX], 0),
            build: b"none", note: Vec::new(),
            packet: [0; model::KEY_MAX + 2], len: 0, code: [0; 32], typed: [0; 64],
            typed_len: 0, #[cfg(vault_fixture)] withheld: false,
        }
    }

    fn say(&mut self, note: &[u8]) {
        self.note = clean(note);
        #[cfg(vault_fixture)]
        report(&[b"panel vault note ", &self.note]);
    }

    /// Back to the account page with the selection from before the model entry.
    fn restore(&mut self, note: &[u8]) {
        (self.slot, self.model, self.model_len) = self.prev;
        self.stage = Stage::Choose;
        self.say(note);
    }

    /// The agent's `native locked <Anthropic|OpenAI|none> [model] build <where>`.
    fn locked(&mut self, rest: &[u8]) {
        let mut w = rest.split(|&c| c == b' ');
        self.slot = match w.next() {
            Some(b"Anthropic") => Some(Slot::Anthropic),
            Some(b"OpenAI") => Some(Slot::OpenAi),
            _ => None,
        };
        self.model_len = 0;
        if self.slot.is_some() && let Some(m) = w.next().filter(|m| model_name_ok(m)) {
            self.model[..m.len()].copy_from_slice(m);
            self.model_len = m.len();
        }
        self.build = if rest.ends_with(b" build local") { b"local" }
            else if rest.ends_with(b" build remote") { b"remote" } else { b"none" };
        self.stage = Stage::Choose;
    }

    /// The agent's `native test <generation> <outcome>`; a result of any other test is stale.
    fn tested(&mut self, r: &[u8]) {
        let Stage::Testing(g) = self.stage else { return };
        let Some(i) = r.iter().position(|&c| c == b' ') else { return };
        let outcome = &r[i + 1..];
        if number(&r[..i]) != Some(u64::from(g)) { return; }
        self.stage = Stage::Choose;
        if outcome == b"ok" {
            self.say(b"Connection verified (DNS, TLS). The key is checked on first use.");
        } else if outcome == b"cancelled" {
            self.say(b"Test cancelled.");
        } else {
            let why = outcome.strip_prefix(b"failed: ").unwrap_or(b"failed");
            self.say(&[b"Offline or unreachable: ", &why[..why.len().min(28)], b". c retries."].concat());
        }
    }

    /// Focus loss: secret entry ends; a model entry is dropped, unsubmitted; a test is
    /// cancelled in Agent (`to`).
    fn blur(&mut self, to: u64) {
        if self.stage == Stage::Plan && let Some(page) = &mut self.plan {
            if page.pending() {
                self.lock_plan(to);
            } else {
                page.blur();
            }
            return;
        }
        if matches!(self.stage, Stage::Session | Stage::Save | Stage::Confirm | Stage::Record
                    | Stage::Unlock | Stage::Forget) {
            self.finish(b"Entry cancelled on focus loss.");
        } else if self.stage == Stage::Model {
            self.restore(b"Entry cancelled on focus loss.");
        } else if matches!(self.stage, Stage::Testing(_)) {
            send(to, b"cancel\n");
            self.stage = Stage::Choose;
            self.say(b"Test cancelled on focus loss.");
        }
    }

    fn commit(&mut self, to: u64, data: &[u8]) {
        // E_IO includes a durable journal header followed by a failed home
        // write. Only replay can settle that case. Never retry automatically.
        match files_write(&[(self.file(), data)]) {
            1 if data.is_empty() => self.finish(b"Saved slot forgotten."),
            1 => self.activate(to),
            E_IO if data.is_empty() => self.finish(b"Forget uncertain. Keep codes. Reboot and verify the slot."),
            E_IO => self.finish(b"Save uncertain. Keep both codes. Reboot and verify the slot."),
            _ if data.is_empty() => self.finish(b"Forget refused. Keep your code."),
            _ => self.finish(b"Save refused. Keep your previous code."),
        }
    }

    fn finish(&mut self, message: &'static [u8]) {
        self.plan = None;
        model::wipe(&mut self.packet);
        model::wipe(&mut self.code);
        model::wipe(&mut self.typed);
        self.len = 0;
        self.typed_len = 0;
        self.stage = Stage::Result(message);
    }

    fn file(&self) -> &'static [u8] {
        match self.slot {
            Some(Slot::Anthropic) => b"Anthropic.EVEKEY",
            Some(Slot::OpenAi) => b"OpenAI.EVEKEY",
            None => b"",
        }
    }

    /// Sends `FF <provider> <n> <model> <key>`: the agent switches to this provider and
    /// model only if it accepts the key.
    fn activate(&mut self, to: u64) {
        let Some(slot) = self.slot else { return self.finish(b"No provider chosen. Locked.") };
        let (n, k) = (self.model_len, self.len);
        let mut m = [0u8; 3 + MODEL_MAX + model::KEY_MAX];
        m[..3].copy_from_slice(&[0xff, slot as u8, n as u8]);
        m[3..3 + n].copy_from_slice(&self.model[..n]);
        m[3 + n..3 + n + k].copy_from_slice(&self.packet[2..2 + k]);
        let sent = send(to, &m[..3 + n + k]) == 0;
        model::wipe(&mut m);
        let saved = self.stage == Stage::Record;
        self.finish(if saved { b"Saved. Session unavailable." } else { b"Session unavailable." });
        if sent { self.stage = Stage::Activating(saved); }
    }

    fn lock_plan(&mut self, to: u64) {
        self.send_lock(to, &[0xff]);
    }

    fn send_lock(&mut self, to: u64, message: &[u8]) {
        self.plan = None;
        if send(to, message) == 0 { self.stage = Stage::Locking; }
        else { self.finish(b"Agent unavailable. Close the project."); }
    }

    fn confirm(&self) -> bool {
        matches!(self.stage, Stage::Record | Stage::Forget)
            || self.plan.as_ref().is_some_and(plan::Page::confirm)
    }

    fn key(&mut self, to: u64, k: u32) {
        use Stage::*;
        let ready = self.slot.is_some() && self.model_len > 0;
        match (self.stage, k) {
            // Any key ends a running test; its late result is then ignored.
            (Testing(_), _) => {
                send(to, b"cancel\n");
                self.stage = Choose;
                self.say(b"Test cancelled.");
                if k != 27 { self.key(to, k); }
            }
            (Choose, 49 | 50) => {
                let slot = if k == 49 { Slot::Anthropic } else { Slot::OpenAi };
                self.prev = (self.slot, self.model, self.model_len);
                if self.slot != Some(slot) {
                    self.model_len = 0;
                }
                self.slot = Some(slot);
                self.stage = Model;
            }
            (Choose, 51) => self.say(b"Claude subscription unavailable in Eve. Selection unchanged."),
            (Choose, 52) => match plan::Page::open() {
                Ok(page) => { self.plan = Some(page); self.stage = Plan; }
                Err(reason) => self.say(reason.as_bytes()),
            },
            (Choose, 109) if self.slot.is_some() => {
                self.prev = (self.slot, self.model, self.model_len);
                self.stage = Model;
            }
            (Choose, 99) if self.slot.is_some() => {
                let (slot, g) = (self.slot.map_or(0, |s| s as u8), next_test());
                if send(to, &[0xfd, g, slot]) == 0 {
                    self.stage = Testing(g);
                } else {
                    self.say(b"Agent unavailable.");
                }
            }
            (Choose, 10 | 99 | 102 | 109 | 115 | 116 | 117) if !ready =>
                self.say(b"Choose 1 Anthropic or 2 OpenAI and a model first."),
            (Model, 27) => self.restore(b"Selection unchanged."),
            (Model, 10) if model_name_ok(&self.model[..self.model_len]) => {
                self.stage = Choose;
                self.say(b"Selected. Enter, s or u signs in; only then does Agent switch.");
            }
            (Model, 10) => self.restore(b"Invalid model name. Previous selection kept."),
            (Model, 8 | 32..=126) => if !entry(&mut self.model, &mut self.model_len, k) {
                self.restore(b"Model name too long. Previous selection kept.");
            }
            (Choose, 10) => self.stage = Session,
            // Storage fixtures use an externally known dummy code.
            #[cfg(vault_fixture)]
            (Choose, 116) => {
                self.withheld = true;
                self.stage = Save;
            }
            // Only the fixed launch can show a code; say so before the key is typed.
            (Choose, 115) if !attested() => self.finish(b"Save unavailable. Eve cannot protect the code from capture."),
            (Choose, 115) => self.stage = Save,
            (Choose, 117) => self.stage = Unlock,
            (Choose, 102) => self.stage = Forget,
            (Forget, 121) => self.commit(to, &[]),
            (Record, 121) => {
                let mut buf = [0; credentials::MAX];
                if let Some(slot) = self.slot
                    && let Some(n) = credentials::seal(slot, &self.code, &self.packet[2..2+self.len], &mut buf) {
                    self.commit(to, &buf[..n]);
                } else {
                    self.finish(b"Encryption failed. Nothing saved.");
                }
                model::wipe(&mut buf);
            }
            (Session | Save | Unlock | Confirm, 8 | 32..=126) => {
                let k = match self.stage {
                    Unlock | Confirm if k != 8 => match credentials::code_key(k as u8) {
                        Some(b) => u32::from(b),
                        None => return,
                    },
                    _ => k,
                };
                let fits = match self.stage {
                    Confirm => entry(&mut self.typed, &mut self.typed_len, k),
                    Unlock => entry(&mut self.packet[2..66], &mut self.len, k),
                    _ => entry(&mut self.packet[2..], &mut self.len, k),
                };
                if !fits {
                    self.finish(if self.stage == Confirm { b"Entry too long. Nothing saved." }
                                else { b"Entry too long. Locked." });
                }
            }
            // A repeated Enter after the display closes is not an attempt.
            (Confirm, 10) if self.typed_len > 0 => {
                let mut typed = [0; 32];
                let ok = credentials::matches(&self.typed[..self.typed_len], &self.code, &mut typed);
                model::wipe(&mut typed);
                model::wipe(&mut self.typed);
                self.typed_len = 0;
                if ok {
                    self.stage = Record;
                } else {
                    self.finish(b"Code does not match. Nothing saved.");
                }
            }
            (Unlock, 10) => {
                let mut record = read_file(self.file(), credentials::MAX).unwrap_or_default();
                if let Some(slot) = self.slot
                    && credentials::decode(&self.packet[2..2+self.len], &mut self.code)
                    && let Some(key) = credentials::open(slot, &self.code, &mut record)
                    && model::Credential::new(key).is_ok() {
                    self.len = key.len();
                    self.packet[2..2+self.len].copy_from_slice(key);
                    self.activate(to);
                } else {
                    self.finish(b"Cannot unlock. Check code and saved slot.");
                }
                model::wipe(&mut record);
            }
            (Session | Save, 10) => {
                let key = &self.packet[2..2+self.len];
                if key.contains(&b' ') || model::Credential::new(key).is_err() {
                    self.finish(b"Invalid API key. Locked.");
                } else if self.stage == Session {
                    self.activate(to);
                } else if tls::random(&mut self.code).is_ok() {
                    #[cfg(vault_fixture)]
                    fixture::code(&mut self.code, self.len > 29);
                    self.stage = Show;
                    #[cfg(vault_fixture)]
                    if self.withheld { self.stage = Confirm; }
                } else {
                    self.finish(b"No secure entropy. Nothing saved.");
                }
            }
            _ => {}
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, width: usize) {
        use Stage::*;
        if self.stage == Plan && let Some(page) = &self.plan {
            return page.draw(c, self.build);
        }
        let title = match (self.stage, self.slot) {
            (Locking, _) => b"Agent accounts  /  locking".to_vec(),
            (Result(_), _) | (_, None) => b"Agent accounts".to_vec(),
            (_, Some(s)) => [provider(s), b"  /  ", host(s), b"  /  account 1"].concat(),
        };
        c.text(8, 8, &title, 64, ui::pal().focus);
        if matches!(self.stage, Choose | Model | Testing(_)) {
            return self.draw_account(c, width);
        }
        let prompt: &[u8] = match self.stage {
            Locking => b"Waiting for Agent to lock...",
            Activating(_) => b"Waiting for Agent...",
            Choose | Plan | Model | Testing(_) => b"",
            Session => b"Session API key. Enter to use until locked or closed.",
            Save => b"New API key. Enter to show a new external unlock code.",
            Show => b"Unlock code shown in a protected window.",
            Confirm => b"Type the new code's 64 hex digits. Spaces and case are ignored.",
            Unlock => b"Enter your 64-digit unlock code. Spaces and case are ignored.",
            Record => b"Code confirmed. It unlocks only this new slot.",
            Forget => b"y Forget saved slot? Old disk copies may still exist.",
            Result(msg) => msg,
        };
        c.text(8, 36, prompt, 64, ui::pal().fg);
        if self.stage == Record {
            c.text(8, 108, b"y I have the code. Replace the saved slot.", 64, ui::pal().focus);
        } else {
            let n = if self.stage == Confirm { self.typed_len } else { self.len };
            c.text(8, 62, &[b'*'; 48][..n.min(48)], 48, ui::pal().fg);
        }
        c.text(8, 136, b"Esc Close credentials", 64, ui::pal().dim);
    }

    /// The account page: what the next sign-in selects, how it is billed, where inference
    /// and builds run, the last outcome and the keys.
    fn draw_account(&self, c: &mut Canvas<'_>, width: usize) {
        use Stage::*;
        let model: &[u8] = if self.model_len > 0 { &self.model[..self.model_len] } else { b"-" };
        let (billing, inference, sent) = match self.slot {
            Some(s) => ([b"API key: usage billed by ", provider(s), b". Not a subscription."].concat(),
                        [b"Remote at ", host(s), b":443"].concat(),
                        [b"Prompts and tool results go to ", provider(s), b". Tools run in Eve."].concat()),
            None => (b"none".to_vec(), b"none".to_vec(), b"nothing".to_vec()),
        };
        let build: &[u8] = match self.build {
            b"local" => b"Local in Eve (SDK volume)",
            b"remote" => b"Remote build service from Agent.CFG",
            _ => b"Unavailable",
        };
        for (i, (label, value)) in [(b"Model".as_slice(), model), (b"Billing", &billing), (b"Inference", &inference),
                                    (b"Sent", &sent), (b"Builds", build)].into_iter().enumerate() {
            let y = 32 + 20 * i as i64;
            c.text(8, y, label, 10, ui::pal().dim);
            c.text(96, y, value, 56, ui::pal().fg);
        }
        let prompt: &[u8] = match self.stage {
            Model => b"Model name, not the key. Enter selects it, Esc keeps the old one.",
            Testing(_) => b"Testing DNS and TLS. No key is sent. Any key cancels.",
            _ => &self.note,
        };
        let cols = width.saturating_sub(16) / 8;
        if prompt == REVOCATION_WARNING && c.width(prompt) > (cols * 8) as i64 {
            let (outcome, action) = prompt.split_at(b"Remote revocation unconfirmed.".len());
            c.text(8, 130, outcome, cols, ui::pal().focus);
            c.text(8, 130 + ui::ROW, action.trim_ascii_start(), cols, ui::pal().focus);
        } else {
            c.text(8, 140, prompt, cols, ui::pal().focus);
        }
        if self.stage == Model {
            c.text(8, 162, &self.model[..self.model_len], 64, ui::pal().fg);
            return;
        }
        c.text(8, 162, b"1 Anthropic API  2 OpenAI API  3 Claude  4 ChatGPT  m Model", 64, ui::pal().fg);
        let keys: &[u8] = if cfg!(vault_fixture) {
            b"c Test  Enter Session  t Fixture save  u Unlock  f Forget"
        } else {
            b"c Test  Enter Session  s Save  u Unlock  f Forget"
        };
        c.text(8, 182, keys, 64, ui::pal().fg);
        c.text(8, 202, b"Esc Close accounts", 64, ui::pal().dim);
        ui::button(c, plan::button(), b"4   Continue with ChatGPT", false, true);
        c.text(278,253,b"Plan access in a host browser",33,ui::pal().dim);
    }
}

struct App {
    vault: Option<Vault>,
    plan_account: Option<Vec<u8>>,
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
    #[cfg(ad24_operator)]
    presented: bool,
    #[cfg(ad24_operator)]
    arm_index: usize,
    #[cfg(ad24_operator)]
    ended: bool,
    #[cfg(ad24_operator)]
    lock_message: &'static [u8],
    #[cfg(ad24_operator)]
    unresolved: bool,
    /// The user confirmed; the supervisor's answer is awaited.
    asked: bool,
    // Sequence numbers never repeat on this panel's Session channel. Detached
    // receipts go to the panel notice, never another workspace's transcript.
    detached: Vec<(u64, Vec<u8>)>,
    settlements: Vec<Vec<u8>>,
    notice_drawn: bool,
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
    fn new(h: u64) -> App {
        App {
            vault: None, plan_account: None,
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
            #[cfg(ad24_operator)]
            presented: false,
            #[cfg(ad24_operator)]
            arm_index: 0,
            #[cfg(ad24_operator)]
            ended: false,
            #[cfg(ad24_operator)]
            lock_message: &[0xff],
            #[cfg(ad24_operator)]
            unresolved: false,
            asked: false,
            detached: Vec::new(),
            settlements: Vec::new(),
            notice_drawn: false,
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
        }
    }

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
        if cfg!(ad24_panel) && project != b"Local" {
            return self.note(b"AD24 requires Local");
        }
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
        self.plan_account = None;
        let req = if cfg!(ad24_panel) {
            [&3u32.to_le_bytes()[..], b"Author\0:ad24-build-only\0Local\0/\0"].concat()
        } else {
            [&2u32.to_le_bytes()[..], b"Agent\0", project, b"\0/\0"].concat()
        };
        let mut h = [0u64; 4];
        let r = launch(&req, 0, &mut h);
        if r < 0 {
            return self.note(format!("the agent cannot start ({r}); Enter a project to try again").as_bytes());
        }
        self.project = project.to_vec();
        self.reset_view();
        self.set(0, b"opening workspace");
        control(b"open", project);
        self.agent = Some(Agent { installing: None, proc: h[0], to: h[1], from: Some(h[2]), lines: Lines::default() });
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
        if product() && matches!(line.trim_ascii(), b"quit" | b"cancel") {
            control(b"cancel", &self.project);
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
                let Some(a) = &mut self.agent else { return };
                if send(a.to, &[0xfe]) != 0 {
                    self.asked = false;
                    control(b"cancel", &p);
                    return self.note(b"Install not submitted. Agent unavailable.");
                }
                a.installing = Some(self.sequence);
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

    #[cfg(ad24_operator)]
    fn stop_attempt(&mut self) {
        if self.ended { return; }
        self.ended = true;
        self.armed = false;
        self.presented = false;
        // Author can report ready as soon as we enqueue the lock.
        if self.agent.is_some() {
            debug(concat!("ad24 ", env!("AD24_ATTEMPT"), " cancel").as_bytes());
        }
        if let (Some(v), Some(a)) = (&mut self.vault, &self.agent) {
            v.send_lock(a.to, self.lock_message);
            if v.stage == Stage::Locking {
                debug(concat!("operator lock sent ", env!("AD24_ATTEMPT")).as_bytes());
            }
        }
        self.vault = None;
    }

    // Lock only. This cannot open an account or submit any input, even
    // while the normal key consumer is disarmed or draining stale events.
    #[cfg(ad24_operator)]
    fn lock_control(&mut self, code: u32, mods: u32) -> bool {
        if mods != MOD_CTRL || code | 32 != 0x6c || self.vault.is_none() { return false; }
        self.stop_attempt();
        true
    }

    fn key(&mut self, code: u32, mods: u32) {
        #[cfg(ad24_operator)]
        if self.lock_control(code, mods) { return; }
        let ctrl = mods & (MOD_CTRL | MOD_ALT) == MOD_CTRL;
        #[cfg(ad24_operator)]
        if ctrl && code | 32 == 0x71 {
            if cfg!(ad24_plan_build) { self.lock_message = &[0xff, 0]; }
            self.stop_attempt();
        }
        #[cfg(ad24_panel)]
        if !(ctrl && code | 32 == 0x71) {
            #[cfg(ad24_operator)]
            {
                // A stray key disarms the page. It must not disable cancellation for hours.
                #[cfg(ad24_plan_session)]
                if ctrl && code | 32 == 0x6b && !self.ended && self.vault.as_ref().is_some_and(|v| v.plan.is_some()) {
                    self.lock_message = &[0xff, 0];
                    return self.stop_attempt();
                }
                if !self.active || !self.armed || self.quitting || self.ended { return; }
                if ctrl && code | 32 == 0x6b && self.vault.as_ref().is_some_and(|v| v.plan.is_some()) {
                    if cfg!(ad24_plan_build) { self.lock_message = &[0xff, 0]; }
                    return self.stop_attempt();
                }
                let Some(a) = &self.agent else { return };
                if let Some(v) = &mut self.vault {
                    let Some(page) = &mut v.plan else { return };
                    if mods & !MOD_SHIFT == 0 {
                        match page.key(a.to, code) {
                            plan::Action::Back => {
                                self.stop_attempt();
                                debug(b"operator back");
                                return;
                            }
                            plan::Action::Lock => return self.stop_attempt(),
                            plan::Action::Done => return, // Stay on the signed-in page. No task input.
                            plan::Action::Stay => {}
                        }
                    }
                    self.armed = false;
                    return;
                }
                if !self.presented && self.view[0] == b"Locked" {
                    // A fresh monitor sequence separates early SDL input from the
                    // verified scanout. Drain pending events before accepting Ctrl+K.
                    let sequence = env!("AD24_ARM").as_bytes();
                    if mods == 0 && sequence.get(self.arm_index).copied().map(u32::from) == Some(code) {
                        self.arm_index += 1;
                        if self.arm_index == sequence.len() {
                            self.presented = true;
                            self.armed = false;
                            self.arm_index = 0;
                        }
                        return;
                    }
                    self.arm_index = 0;
                }
                if self.presented && mods == MOD_CTRL && code | 32 == 0x6b && self.view[0] == b"Locked" {
                    let Ok(page) = plan::Page::open() else { exit(1) };
                    let mut v = Vault::new(Stage::Plan, None);
                    v.build = b"local";
                    v.plan = Some(page);
                    self.vault = Some(v);
                    debug(concat!("ad24 ", env!("AD24_ATTEMPT"), " open").as_bytes());
                    self.presented = false;
                    self.armed = false;
                    return;
                }
            }
            // Acknowledge the test inputs without echoing typed text.
            match (ctrl, code) {
                (true, 107) => { debug(b"offline account ignored"); }
                (false, 120) => { debug(b"offline text ignored"); }
                (false, 10) => { debug(b"offline submit ignored"); }
                _ => {}
            }
            return;
        }
        if ctrl && code | 32 == 0x71 {
            // No exit leaves a test running in Agent.
            if let (Some(Vault { stage: Stage::Testing(_), .. }), Some(a)) = (&self.vault, &self.agent) {
                send(a.to, b"cancel\n");
            }
            self.vault = None;
        } else if let Some(v) = &mut self.vault {
            if v.stage == Stage::Plan {
                let Some(a) = &self.agent else { return };
                if ctrl && code | 32 == 0x6b {
                    self.plan_account = None;
                    v.lock_plan(a.to);
                } else if self.active && mods & !MOD_SHIFT == 0 && (!v.confirm() || self.armed)
                    && let Some(page) = &mut v.plan {
                    match page.key(a.to, code) {
                        plan::Action::Lock => v.lock_plan(a.to),
                        plan::Action::Back => { v.stage = Stage::Choose; v.plan = None; }
                        plan::Action::Done => self.vault = None,
                        plan::Action::Stay => if page.confirm() { self.armed = false; },
                    }
                }
                return;
            }
            #[cfg(vault_fixture)]
            if ctrl && matches!(code | 32, 0x6a | 0x6c) && let Some(a) = &self.agent {
                return fixture::type_sample(v, a.to, code | 32 == 0x6c);
            }
            if code == 27 && !matches!(v.stage, Stage::Locking | Stage::Activating(_) | Stage::Model | Stage::Testing(_)) {
                self.vault = None;
            } else if self.active && mods & !MOD_SHIFT == 0 && let Some(a) = &self.agent {
                if matches!(v.stage, Stage::Record | Stage::Forget) && !self.armed { return; }
                v.key(a.to, code);
                if v.stage == Stage::Show { self.show(); }
                let Some(v) = &self.vault else { return };
                #[cfg(vault_fixture)]
                if let Stage::Result(msg) = v.stage { report(&[b"panel vault ", msg]); }
                if matches!(v.stage, Stage::Record | Stage::Forget) { self.armed = false; }
            }
            return;
        } else if ctrl && code | 32 == 0x6b && !self.quitting && let Some(a) = &self.agent {
            self.plan_account = None;
            control(b"cancel", &self.project);
            let ok = send(a.to, &[0xff]) == 0;
            self.vault = Some(Vault::new(
                if ok { Stage::Locking } else { Stage::Result(b"Agent unavailable.") },
                None,
            ));
            self.confirm = false;
            self.asked = false;
            self.launch = None;
            self.install_tool = None;
            self.launch_tool = None;
            return;
        }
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
        if code == 27 && mods == 0 && self.notice_drawn {
            self.settlements.remove(0);
            self.notice_drawn = false;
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

    /// The modal holds focus while the code is shown, so this panel blocks there. Its own
    /// events queued meanwhile then pass through `arm`: keys are dropped, and a close or a
    /// final focus loss still cancels before Confirm.
    fn show(&mut self) {
        let Some(v) = &self.vault else { return };
        let shown = show_code(self.h, &v.code);
        self.arm();
        let Some(v) = &mut self.vault else { return };
        if v.stage != Stage::Show { return; }
        match shown {
            Ok(true) if self.active => v.stage = Stage::Confirm,
            Ok(true) => v.finish(b"Entry cancelled on focus loss."),
            Ok(false) => v.finish(b"Save cancelled. Nothing saved."),
            Err(_) => v.finish(b"Save unavailable. Eve cannot protect the code from capture."),
        }
    }

    /// Once the question is drawn, the key events queued before answer nothing: they were
    /// typed before the question was on the screen. A close request is no answer: it still
    /// ends the agent and the panel.
    fn arm(&mut self) {
        let mut repaint = false;
        while let Ok(Some(ev)) = window_event(self.h) {
            match ev[0] {
                #[cfg(ad24_operator)]
                EV_KEY => { self.lock_control(ev[1], ev[2]); }
                EV_POINTER => self.buttons = ev[3],
                EV_FOCUS => {
                    self.active = ev[1] == 1;
                    #[cfg(ad24_operator)]
                    if !self.active { self.stop_attempt(); }
                    if !self.active && let Some(v) = &mut self.vault {
                        v.blur(self.agent.as_ref().map_or(0, |a| a.to));
                        repaint = true;
                    }
                }
                EV_RESIZE => self.resize(ev[1] as usize, ev[2] as usize),
                EV_CLOSE => self.key(u32::from(b'q'), MOD_CTRL), // as Ctrl+Q
                EV_SETTINGS => {
                    repaint |= ui::load_theme(settings_get);
                }
                _ => {}
            }
        }
        #[cfg(ad24_operator)]
        if self.ended { return; }
        self.armed = true;
        if repaint {
            self.draw();
        }
    }

    /// One line of the agent's standard output.
    fn line(&mut self, raw: &[u8]) {
        if cfg!(ad24_panel) {
            #[cfg(ad24_operator)]
            {
                // Lock acknowledges local state only. Never reopen after a second
                // lock or a terminal notice, even if a late reply belongs to an older page.
                self.unresolved |= raw == b"agent native revocation unconfirmed";
                if self.ended || (raw == b"agent native locked none build local"
                    && (self.vault.is_some() || self.view[0] == b"Locked"))
                    || matches!(raw, b"agent native revocation unconfirmed" | b"agent native expired" |
                    b"agent native refused: session expired" | b"agent native chatgpt ended" |
                    b"agent native chatgpt signed out") {
                    if !self.ended && self.project == b"Local" {
                        debug(concat!("ad24 ", env!("AD24_ATTEMPT"), " cancel").as_bytes());
                    }
                    self.vault = None;
                    self.ended = true;
                    self.presented = false;
                    self.armed = false;
                    return;
                }
                if let Some(v) = &mut self.vault {
                    if let Some(status) = raw.strip_prefix(b"agent native chatgpt ")
                        && let Some(page) = &mut v.plan {
                        let _ = page.reply(status);
                    }
                    return;
                }
            }
            if matches!(raw, b"agent AD24 build-only Local" | b"agent work new Local" |
                             b"agent native locked none build local") {
                debug(raw);
                if raw == b"agent native locked none build local" {
                    self.set(0, b"Locked");
                }
            }
            return;
        }
        // Keep a failed revocation visible even when it belongs to a login
        // that Esc just superseded. Only this fixed warning crosses a lock.
        if raw == b"agent native revocation unconfirmed" {
            self.plan_account = None;
            if let Some(v) = &mut self.vault { v.say(REVOCATION_WARNING); }
            self.note(REVOCATION_WARNING);
            report(&[b"panel agent ",raw]);
            return;
        }
        // Drain old output so a blocked writer can observe revocation. Nothing
        // from that turn may enter the view, logs or confirmation state.
        if self.vault.as_ref().is_some_and(|v| v.stage == Stage::Locking) {
            if !(raw.starts_with(b"agent native locked") || raw.starts_with(b"agent native unavailable")) { return; }
            self.actions.clear();
            self.plan_next = false;
            self.building = false;
            for i in 1..=4 { self.set(i, b""); }
            self.set(0, if raw.starts_with(b"agent native locked") { b"Native locked" } else { b"Native unavailable" });
        }
        if matches!(raw, b"agent native chatgpt ended" | b"agent native chatgpt signed out") {
            self.plan_account = None;
            let message: &[u8] = if raw == b"agent native chatgpt signed out" {
                b"Signed out of ChatGPT."
            } else {
                b"ChatGPT session ended locally."
            };
            if let Some(v)=&mut self.vault { v.say(message); }
            self.note(message);
            report(&[b"panel agent ",raw]);
            return;
        }
        if raw == b"agent native refused: session expired" &&
            let Some(v) = &mut self.vault && v.stage == Stage::Plan {
            self.plan_account=None;
            v.finish(b"Session expired. Reopen the project.");
            report(&[b"panel chatgpt expired"]);
            return;
        }
        if let Some(status) = raw.strip_prefix(b"agent native chatgpt ") {
            if let Some(v) = &mut self.vault && v.stage == Stage::Plan
                && let Some(page) = &mut v.plan && let Some(label) = page.reply(status) {
                self.plan_account = Some(label);
                self.set(0,b"Using ChatGPT plan");
            }
            return;
        }
        if raw == b"agent native expired" {
            self.plan_account = None;
            self.set(0, b"Session expired. Reopen the project.");
            if let Some(v) = &mut self.vault {
                match v.stage {
                    Stage::Result(b"Session ready.") =>
                        v.finish(b"Session expired. Reopen the project."),
                    Stage::Result(b"Saved encrypted. Session ready.") =>
                        v.finish(b"Saved encrypted. Session expired."),
                    Stage::Result(_) | Stage::Activating(_) => {}
                    _ => v.finish(b"Session expired. Reopen the project."),
                }
            }
        }
        if let Some(v) = &mut self.vault && raw.starts_with(b"agent native ") && raw != b"agent native expired" {
            let locked = raw.strip_prefix(b"agent native locked ");
            match (v.stage, raw) {
                (Stage::Testing(_), _) if let Some(r) = raw.strip_prefix(b"agent native test ") => v.tested(r),
                // A late test result answers no lock or sign-in.
                _ if raw.starts_with(b"agent native test ") => {}
                (Stage::Locking, _) if let Some(rest) = locked => v.locked(rest),
                (Stage::Locking, _) => v.finish(b"Agent.CFG selects a bridge. Native accounts unavailable."),
                (Stage::Activating(true), b"agent native session ready") => v.finish(b"Saved encrypted. Session ready."),
                (Stage::Activating(false), b"agent native session ready") => v.finish(b"Session ready."),
                (Stage::Activating(true), _) => v.finish(b"Saved encrypted. Session refused."),
                (Stage::Activating(false), _) => v.finish(b"Session refused. Check provider and clock."),
                _ => {}
            }
        }
        report(&[b"panel agent ", &clean(raw)]);
        if raw.starts_with(b"agent model unavailable: locked: Ctrl+K") {
            self.history.push(b"Ctrl+K opens accounts and sign-in.\n",false);
            return;
        }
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
            if self.vault.is_none() && self.agent.as_ref().is_some_and(|a| a.installing.is_none()) && p == &self.project[..]
                && !self.asked && !self.confirm && !self.quitting
                && (product() || request == p) {
                if product() {
                    let (Some(id), Some(until)) = (parts.next().and_then(number), parts.next().and_then(number)) else { return };
                    if parts.next().is_some() || self.install_tool.take() != Some(id) { return; }
                    // Reserve space for every in-flight outcome, even if the
                    // originating Agent closes before Session replies.
                    if self.settlements.len() + self.detached.len() >= 8 {
                        self.send(b"install refused");
                        return self.note(b"Acknowledge previous installs with Esc before retrying.");
                    }
                    let Some(seq) = self.sequence.checked_add(1) else { return };
                    self.sequence = seq;
                    control(b"arm", &[p, format!(" {} {until}", self.sequence).as_bytes()].concat());
                }
                self.confirm = true;
                self.armed = false;
                self.set(0, &[b"install ", p, b"? y installs, n refuses"].concat());
                self.note(&[b"confirm? ", p].concat());
            }
        } else if product() && let Some(q) = field(b"launch? ") {
            let mut fields = q.split(|&c| c == b' ');
            if self.vault.is_none() && !self.quitting && !self.confirm && !self.asked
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

    fn detach(&mut self) {
        if let Some(id) = self.agent.take().and_then(|a| a.installing) {
            self.detached.push((id, self.project.clone()));
        }
    }

    fn install_reply(&mut self, reply: &[u8]) -> bool {
        let Some(space) = reply.iter().position(|&b| b == b' ') else { return false };
        let Some(id) = number(&reply[..space]) else { return false };
        let status = &reply[space + 1..];
        let notice = |project: &[u8]| {
            let outcome: &[u8] = match status {
                b"0" => b" install committed",
                b"recovery" => b" reboot and verify install",
                _ => b" install refused",
            };
            [project, outcome, b"  Esc"].concat()
        };
        if let Some(i) = self.detached.iter().position(|(seq, _)| *seq == id) {
            self.settlements.push(notice(&self.detached.remove(i).1));
            return true;
        }
        let Some(a) = &mut self.agent else { return false };
        if a.installing != Some(id) { return false; }
        a.installing = None;
        self.asked = false;
        // Enqueue does not acknowledge receipt. Keep only a fixed outcome
        // and the original project outside all Agent transcripts.
        self.settlements.push(notice(&self.project));
        send(a.to, &[b"install ", status, b"\n"].concat());
        true
    }

    /// Reads what the agent and the supervisor wrote, without blocking; whether anything did.
    #[cfg(ad24_operator)]
    fn terminal_notice(&self) -> &'static [u8] {
        if self.unresolved { b"operator revocation unconfirmed" } else { b"operator author closed" }
    }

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
                    changed |= self.install_reply(reply);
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
            // The same batch can contain the warning and EOF. Report it before
            // detaching or exiting, even if there will be no further draw.
            #[cfg(ad24_operator)]
            debug(self.terminal_notice());
            let code = wait(a.proc);
            close(a.proc);
            close(a.to);
            self.detach();
            self.plan_account = None;
            if let Some(v) = &mut self.vault {
                match v.stage {
                    Stage::Result(_) => {}
                    Stage::Activating(true) => v.finish(b"Saved encrypted. Agent closed."),
                    _ => v.finish(b"Agent closed."),
                }
            }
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
        self.notice_drawn = false;
        self.size = (w, h);
        let transcript_width = w.min(W).saturating_sub(8) as i64;
        let transcript_height = h as i64 - TOP - 32;
        self.term.set_size(transcript_width, transcript_height, (0, 0));
        self.history.set_size(transcript_width, transcript_height, (0, 0));
        self.field.r = field_rect(h);
    }

    fn draw(&mut self) {
        self.notice_drawn = false;
        let (w, h) = (self.size.0.min(W), self.size.1);
        let mut px = alloc::vec![ui::pal().bg; w * h];
        let Some(c) = Canvas::new(&mut px, w) else { return };
        let mut c = c.styled(&mut self.look, 1);
        if cfg!(ad24_panel) && self.vault.is_none() {
            #[cfg(ad24_operator)]
            if self.ended {
                if self.unresolved {
                    c.text(20, 52, b"Session ended. Revocation unconfirmed.", 48, ui::pal().fg);
                    c.text(20, 80, b"Disconnect in ChatGPT settings. Ctrl+Q close", 48, ui::pal().focus);
                } else {
                    c.text(20, 52, b"Session ended locally. Ctrl+Q close", 48, ui::pal().fg);
                }
                if window_draw(self.h, 0, 0, w as u32, &px) < 0 { exit(1); }
                return;
            }
            let ready = self.view[0] == b"Locked" && self.project == b"Local" && self.agent.is_some();
            let title: &[u8] = if cfg!(ad24_plan_session) { b"AD24   /   ChatGPT work session" }
                else if cfg!(ad24_plan_build) { b"AD24   /   One ChatGPT local build" }
                else if cfg!(ad24_operator) { b"AD24   /   ChatGPT sign-in only" } else { b"AD24   /   Offline check" };
            c.text(20, 20, title, 48, ui::pal().focus);
            if ready {
                c.text(20, 52, b"Local   /   Build only", 48, ui::pal().fg);
                c.text(20, 80, b"Account locked   /   Local SDK", 48, ui::pal().fg);
            } else {
                c.text(20, 52, b"Waiting for Author", 48, ui::pal().fg);
            }
            let hint: &[u8] = if ready && cfg!(ad24_operator) { b"Ctrl+K ChatGPT   Ctrl+Q close" } else { b"Ctrl+Q to close" };
            c.text(20, 108, hint, 48, ui::pal().dim);
            if window_draw(self.h, 0, 0, w as u32, &px) < 0 { exit(1); }
            if ready {
                // Compare the status area above the pointer with the QEMU capture.
                let mut hash = 0xcbf29ce484222325u64;
                for pixel in px.iter().take(w * 136) {
                    for &b in &pixel.to_be_bytes()[1..] {
                        hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
                    }
                }
                if cfg!(ad24_operator) && !self.armed {
                    self.arm();
                    #[cfg(ad24_operator)]
                    if self.presented { debug(b"operator armed"); }
                }
                debug(format!("offline frame {hash:016x}").as_bytes());
            }
            return;
        }
        if let Some(v) = &self.vault {
            v.draw(&mut c, w);
            if let Some(notice) = self.settlements.first() {
                c.text(8, 226, notice, w.saturating_sub(16) / 8, ui::pal().focus);
            }
            let r = window_draw(self.h, 0, 0, w as u32, &px);
            px.fill(0);
            core::hint::black_box(&px);
            if r < 0 { exit(1); }
            if cfg!(ad24_operator) && !self.armed {
                self.arm();
                debug(b"operator account drawn");
            }
            return;
        }
        for (i, (label, v)) in LABELS.iter().zip(&self.view).enumerate() {
            let y = 4 + i as i64 * ui::ROW;
            let col = if i == 0 && self.confirm { ui::pal().focus } else { ui::pal().fg };
            c.text(4, y, label, 7, ui::pal().dim);
            c.text(4 + 8 * 8, y, v, (W - 72) / 8, col);
        }
        if self.confirm {
            c.outline(Rect::new(2, 2, W as i64 - 4, ui::ROW + 2), 2, ui::pal().focus);
        }
        let controls = if let Some(label) = &self.plan_account {
            [b"ChatGPT plan  ", &label[..label.len().min(31)], b"   Ctrl+K sign out"].concat()
        } else {
            [b"Ctrl+K keys/lock  Ctrl+R raw  ", self.actions.as_slice()].concat()
        };
        let hint: &[u8] = if let Some(notice) = self.settlements.first() {
            notice
        } else if self.agent.is_none() {
            b"NAME to open   new NAME   previous APP   restore APP   Ctrl+Q close"
        } else if self.raw {
            b"RAW   Ctrl+H history   Up/Down scroll   quit returns to projects"
        } else {
            &controls
        };
        // The bottom controls can cover the row even when the frame fits.
        let width = c.width(hint);
        let drawn = c.text(4, TOP - ui::ROW - 2, hint, w.saturating_sub(8) / 8, ui::pal().focus);
        if self.raw { self.term.draw(&mut c, false); } else { self.history.draw(&mut c, false); }
        self.field.draw(&mut c, self.active && !self.confirm);
        ui::button(&mut c, cancel_rect(h), b"Cancel", false, self.agent.is_some());
        let r = window_draw(self.h, 0, 0, w as u32, &px);
        self.notice_drawn = r >= 0 && !self.settlements.is_empty()
            && drawn == width && field_rect(h).parts().1 >= TOP;
        if r < 0 {
            report(&[format!("panel draw failed {r}").as_bytes()]);
        } else if cfg!(confirmation_fixture) && self.confirm && !self.armed {
            // The question logged by line() precedes this frame's submission.
            report(&[b"panel confirmation drawn"]);
        }
    }
}

fn main() -> u32 {
    #[cfg(capture_fixture)]
    if cfg!(session_panel) { return fixture::capture(); }
    #[cfg(vault_fixture)]
    if !fixture::focus_checks() { return 3; }
    #[cfg(vault_fixture)]
    if args().nth(1) == Some(b"probe".as_slice()) {
        return fixture::probe();
    }
    #[cfg(vault_fixture)]
    if let Some(mode @ (b"unread" | b"consume")) = args().nth(1) {
        return fixture::receiver(mode == b"consume");
    }
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    // GUI8 window_set(WS_MIN): the full account grid and its settings links.
    if sc(50, h, 1, W as u64, MIN_HEIGHT as u64) < 0 {
        return 1;
    }
    ui::load_theme(settings_get);
    #[cfg(ad24_operator)]
    {
        // Exercise both notice orders on disposable state, without sending to Author.
        #[cfg(ad24_build_fixture)]
        for (key, expected) in [(107, &[0xff, 0][..]), (108, &[0xff][..])] {
            let mut probe = App::new(h);
            probe.active = true;
            probe.armed = true;
            let mut vault = Vault::new(Stage::Plan, None);
            let Ok(page) = plan::Page::open() else { return 6 };
            vault.plan = Some(page);
            probe.vault = Some(vault);
            probe.key(key, MOD_CTRL);
            if !probe.ended || probe.lock_message != expected { return 6; }
        }
        for armed in [false, true] {
            let mut probe = App::new(h);
            probe.vault = Some(Vault::new(Stage::Plan, None));
            probe.armed = armed;
            if probe.lock_control(107, MOD_CTRL) || probe.lock_control(10, 0) { return 6; }
            if armed { probe.key(108, MOD_CTRL); }
            else if !probe.lock_control(108, MOD_CTRL) { return 6; }
            if !probe.ended || probe.armed || probe.vault.is_some() { return 6; }
        }
        let lock = b"agent native locked none build local".as_slice();
        let warning = b"agent native revocation unconfirmed".as_slice();
        for order in [[lock, warning], [warning, lock]] {
            let mut probe = App::new(h);
            probe.set(0, b"Locked");
            probe.vault = Some(Vault::new(Stage::Locking, None));
            probe.armed = true;
            for line in order {
                probe.line(line);
                if !probe.ended || probe.armed || probe.vault.is_some() { return 6; }
            }
            probe.line(b"agent native chatgpt 1 ready stale");
            probe.quitting = true;
            if probe.terminal_notice() != b"operator revocation unconfirmed" { return 6; }
            if !probe.ended || probe.armed || probe.vault.is_some() { return 6; }
        }
        let mut probe = App::new(h);
        probe.line(warning);
        probe.line(lock);
        if !probe.ended || !plan::Page::rejects_stale() { return 6; }
        debug(b"operator terminal ordering checked");
    }
    let mut app = App::new(h);
    app.set(0, b"no project: type its name and Enter");
    #[cfg(ad24_panel)]
    {
        let mut a = args();
        let (Some(size), Some(crc), None) = (a.next(), a.next(), a.next()) else { return 2; };
        let package = [b"name=Author\nabi=1\nversion=1\nsize=" as &[u8], size, b"\ncrc=", crc, b"\n"].concat();
        if files_write(&[(b"Pkg/App.TXT", &package)]) != 1 || app_install(b"Pkg", 1) != 0 {
            return 3;
        }
        app.run_agent(b"Local");
        // Ask for locked status once, before accepting any keyboard input.
        let Some(agent) = &app.agent else { return 4; };
        if send(agent.to, &[0xff]) != 0 { return 5; }
    }
    #[cfg(vault_fixture)]
    if !fixture::ordering(&mut app) { return 4; }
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
                        EV_POINTER | EV_WHEEL if cfg!(ad24_panel) => continue,
                        EV_POINTER if app.vault.is_some() => {
                            let press = ev[3] & 1 != 0 && app.buttons & 1 == 0;
                            app.buttons = ev[3];
                            let (x,y)=(i64::from(ev[1] as i32),i64::from(ev[2] as i32));
                            if press && let Some(v) = &app.vault {
                                let key = match v.stage {
                                    Stage::Choose if plan::button().contains(x,y) => Some(52),
                                    Stage::Plan => v.plan.as_ref().and_then(|page|page.hit(x,y)),
                                    _=>None,
                                };
                                if let Some(key)=key { app.key(key,0); }
                            }
                        }
                        EV_WHEEL if app.vault.is_some() => {}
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
                        EV_FOCUS => {
                            app.active = ev[1] == 1;
                            #[cfg(ad24_operator)]
                            if !app.active { app.stop_attempt(); }
                            if !app.active && let Some(v) = &mut app.vault {
                                v.blur(app.agent.as_ref().map_or(0, |a| a.to));
                            }
                        }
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
        if (app.confirm || app.vault.as_ref().is_some_and(Vault::confirm)) && !app.armed {
            app.arm();
        }
        wait_any(&app.waits()); // until an event, a line or the agent's end (GUI11)
    }
}
