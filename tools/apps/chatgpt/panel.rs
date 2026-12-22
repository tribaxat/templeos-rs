//! Ctrl+K -> 4. No OAuth result, verifier or bearer ever enters the panel.
use super::{
    Canvas, Rect,
    account::{self, Accounts},
    clean, model_name_ok, number, report,
    tos::*,
    ui,
};
use alloc::{format, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Choose,
    Pair,
    Model,
    Forget,
    Pending(u64),
    Ready,
}
pub enum Action {
    Stay,
    Back,
    Lock,
    Done,
}
pub struct Page {
    accounts: Accounts,
    slot: usize,
    mode: Mode,
    model: Vec<u8>,
    field: Vec<u8>,
    note: Vec<u8>,
}

pub fn button() -> Rect {
    Rect::new(12, 244, 252, 34)
}

fn slot_button(i: usize) -> Rect {
    Rect::new(14 + (i % 2) as i64 * 262, 88 + (i / 2) as i64 * 36, 250, 30)
}

impl Page {
    #[cfg(ad24_operator)]
    pub fn rejects_stale() -> bool {
        let Ok(mut page) = Self::open() else { return false };
        page.mode = Mode::Pending(2);
        page.reply(b"1 ready stale").is_none()
            && page.pending()
            && page.reply(b"2 ready synthetic").is_some()
    }

    pub fn open() -> Result<Self, &'static str> {
        let accounts = Accounts::load()?;
        let slot = (0..account::MAX)
            .find(|&i| accounts.client(i).is_some())
            .unwrap_or(0);
        let page = Self {
            accounts,
            slot,
            mode: Mode::Choose,
            model: account::DEFAULT_MODEL.as_bytes().to_vec(),
            field: Vec::new(),
            note: Vec::new(),
        };
        report(&[b"panel chatgpt accounts"]);
        Ok(page)
    }

    pub fn confirm(&self) -> bool {
        self.mode == Mode::Forget
    }
    pub fn pending(&self) -> bool {
        matches!(self.mode, Mode::Pending(_))
    }

    pub fn hit(&self, x: i64, y: i64) -> Option<u32> {
        if matches!(self.mode, Mode::Choose | Mode::Ready) && button().contains(x, y) {
            return Some(10);
        }
        if self.mode != Mode::Choose {
            return None;
        }
        (0..account::MAX)
            .find(|&i| slot_button(i).contains(x, y))
            .map(|i| 49 + i as u32)
    }

    pub fn blur(&mut self) {
        if matches!(self.mode, Mode::Model | Mode::Pair | Mode::Forget) {
            self.back(b"Entry cancelled on focus loss.");
        }
    }

    fn back(&mut self, note: &[u8]) {
        self.mode = Mode::Choose;
        self.field.clear();
        self.note = clean(note);
    }

    fn start(&mut self, to: u64, pin: [u8; 16]) {
        let Ok(id) = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        else {
            return self.back(b"Close the panel and try again.");
        };
        let mut m = Vec::from([0xfc]);
        m.extend_from_slice(&id.to_le_bytes());
        m.push(self.slot as u8);
        m.extend_from_slice(&pin);
        m.extend_from_slice(self.accounts.version().as_bytes());
        m.extend_from_slice(&self.model);
        self.field.clear();
        if send(to, &m) != 0 {
            return self.back(b"Agent unavailable.");
        }
        self.mode = Mode::Pending(id);
        self.note = b"Contacting the browser helper...".to_vec();
        report(&[b"panel chatgpt pending"]);
    }

    pub fn key(&mut self, to: u64, k: u32) -> Action {
        use Mode::*;
        if k == 27 {
            return match self.mode {
                Choose => Action::Back,
                Pending(_) => Action::Lock,
                Ready => Action::Done,
                _ => {
                    self.back(b"Selection unchanged.");
                    Action::Stay
                }
            };
        }
        match (self.mode, k) {
            (Ready, 10 | 32) => return Action::Done,
            (Choose, 49..=52) => {
                self.slot = (k - 49) as usize;
                self.note.clear();
            }
            (Choose, 102) if self.accounts.client(self.slot).is_some() => self.mode = Forget,
            (Forget, 121) => {
                let result = self.accounts.forget(self.slot);
                self.back(
                    result.map_or_else(|e| e.as_bytes(), |_| b"Forgot this registration in Eve."),
                );
            }
            (Choose, 109) if !cfg!(ad24_plan_build) => {
                self.mode = Model;
                self.field.clear();
            }
            (Choose, 112) | (Choose, 10 | 32) if k == 112 || self.accounts.pin.is_none() => {
                self.field.clear();
                self.mode = Pair;
                self.note.clear();
                report(&[b"panel chatgpt pair"]);
            }
            (Choose, 10 | 32) => {
                if let Some(pin) = self.accounts.pin {
                    self.start(to, pin);
                }
            }
            (Pair | Model, 8) => {
                self.field.pop();
            }
            (Pair, 32) => {}
            (Pair, 10) => {
                if let Some(pin) = account::decode(&self.field) {
                    self.start(to, pin);
                } else {
                    self.back(b"Pairing needs exactly 32 hex digits.");
                }
            }
            (Pair, 33..=126) => {
                if !matches!(k,48..=57|65..=70|97..=102) || self.field.len() == account::CODE {
                    self.back(b"Invalid pairing code. No connection made.");
                } else {
                    self.field.push(k as u8);
                }
            }
            (Model, 10) => {
                if model_name_ok(&self.field) {
                    self.model = core::mem::take(&mut self.field);
                    self.back(b"Model selected for this session.");
                } else {
                    self.back(b"Invalid model. Previous model kept.");
                }
            }
            (Model, 32..=126) => {
                if self.field.len() >= super::MODEL_MAX {
                    self.back(b"Model name too long.");
                } else {
                    self.field.push(k as u8);
                }
            }
            _ => {}
        }
        Action::Stay
    }

    // Only the active generation of our own Agent can acknowledge login.
    pub fn reply(&mut self, rest: &[u8]) -> Option<Vec<u8>> {
        let Mode::Pending(id) = self.mode else {
            return None;
        };
        let space = rest.iter().position(|&c| c == b' ')?;
        if number(&rest[..space]) != Some(id) {
            return None;
        }
        let status = &rest[space + 1..];
        if let Some(code) = status.strip_prefix(b"browser ") {
            if code.len() == 8 && code.iter().all(u8::is_ascii_hexdigit) {
                self.note = [b"Match the browser code  ", code].concat();
                report(&[b"panel chatgpt browser"]);
            }
        } else if status == b"checking" {
            self.note = b"Verifying the signed identity and plan access...".to_vec();
            report(&[b"panel chatgpt checking"]);
        } else if let Some(reason) = status.strip_prefix(b"failed ") {
            // First login creates a host ID before opening the browser. Use
            // the new snapshot for a subsequent explicit retry.
            if let Ok(accounts) = Accounts::load() {
                self.accounts = accounts;
            }
            self.back(reason);
            report(&[b"panel chatgpt failed ", &self.note]);
        } else if let Some(account) = status.strip_prefix(b"ready ") {
            self.mode = Mode::Ready;
            self.note = clean(account);
            report(&[b"panel chatgpt ready"]);
            return Some(self.note.clone());
        }
        None
    }

    pub fn draw(&self, c: &mut Canvas<'_>, build: &[u8]) {
        let p = ui::pal();
        let text = |c: &mut Canvas<'_>, y, s: &[u8], col| {
            c.text(14, y, s, 66, col);
        };
        text(c, 10, b"EVE   /   AGENT ACCOUNTS", p.focus);
        c.text(546 - c.width(b"ChatGPT"), 10, b"ChatGPT", 12, p.focus);
        let build = match build {
            b"local" => b"Local in Eve".as_slice(),
            b"remote" => b"Remote build service",
            _ => b"Unavailable",
        };
        text(
            c,
            38,
            &[b"ChatGPT plan or eligible credits    /    Builds: ", build].concat(),
            p.fg,
        );
        text(
            c,
            58,
            if cfg!(ad24_plan_session) {
                b"QEMU driver prompts and tool results go to OpenAI until done."
            } else if cfg!(ad24_plan_build) {
                b"One QEMU driver prompt to OpenAI. Local build only."
            } else if cfg!(ad24_operator) {
                b"Sign-in only. No prompts or tool results will be sent."
            } else {
                b"Prompts and tool results go to OpenAI. Tools run in Eve."
            },
            p.dim,
        );
        match self.mode {
            Mode::Choose => {
                for i in 0..account::MAX {
                    let label = format!("{}    {}", i + 1, self.accounts.label(i));
                    ui::button(c, slot_button(i), label.as_bytes(), i == self.slot, true);
                }
                text(
                    c,
                    168,
                    &[b"Model    ", self.model.as_slice()].concat(),
                    p.fg,
                );
                text(c, 191, &self.note, p.focus);
                text(
                    c,
                    215,
                    b"On this PC run   py -I tools/scripts/chatgpt_signin.py",
                    p.dim,
                );
                ui::button(c, button(), b"Continue with ChatGPT", true, true);
                c.text(278, 253, b"Enter to continue   /   Esc back", 33, p.dim);
                text(
                    c,
                    286,
                    if cfg!(ad24_plan_build) { b"1-4 Account     P Pair this PC     F Forget" }
                    else { b"1-4 Account     M Model     P Pair this PC     F Forget" },
                    p.fg,
                );
            }
            Mode::Pair => {
                text(c, 98, b"Pair the browser helper on this computer", p.fg);
                text(
                    c,
                    128,
                    b"Run   py -I tools/scripts/chatgpt_signin.py   on the host.",
                    p.dim,
                );
                text(
                    c,
                    152,
                    b"Type its public pairing code. Never enter an API key.",
                    p.fg,
                );
                let mut digits = Vec::new();
                for chunk in self.field.chunks(4) {
                    digits.extend_from_slice(chunk);
                    digits.push(b' ');
                }
                c.chrome(Rect::new(14, 182, 504, 36), p.field, true);
                c.mono(26, 192, &digits, 44, p.fg);
                text(
                    c,
                    244,
                    b"Enter to continue and remember this PC after approval.",
                    p.focus,
                );
                text(
                    c,
                    273,
                    b"Esc cancels. The code has 32 hexadecimal digits.",
                    p.dim,
                );
            }
            Mode::Model => {
                text(
                    c,
                    100,
                    b"Type the exact ChatGPT model name for this session.",
                    p.fg,
                );
                text(
                    c,
                    131,
                    b"Never type credentials here. Your plan must allow the model.",
                    p.dim,
                );
                c.chrome(Rect::new(12, 177, 536, 36), p.field, true);
                c.mono(20, 187, &self.field, 64, p.fg);
                text(
                    c,
                    247,
                    b"Enter accepts the model. Esc keeps the current one.",
                    p.focus,
                );
            }
            Mode::Pending(_) => {
                text(c, 104, b"Continue in your host browser", p.fg);
                text(c, 136, b"http://127.0.0.1:47824/", p.focus);
                text(c, 171, &self.note, p.fg);
                text(
                    c,
                    238,
                    b"Approve only if the code matches. No task has been sent.",
                    p.dim,
                );
                text(
                    c,
                    272,
                    b"Esc cancels the sign-in and keeps Eve locked.",
                    p.focus,
                );
            }
            Mode::Ready => {
                text(c, 103, b"Using ChatGPT plan", p.focus);
                text(
                    c,
                    138,
                    &[b"Account    ", self.note.as_slice()].concat(),
                    p.fg,
                );
                if cfg!(ad24_operator) {
                    text(c, 174, if cfg!(ad24_plan_session) { b"Eve is working. Local builds only. No install or execution." }
                        else if cfg!(ad24_plan_build) { b"One local build. No install or execution." }
                        else { b"Sign-in only. No task will be sent." }, p.fg);
                    text(c, 198, b"Ctrl+K locks the account. Ctrl+Q closes the panel.", p.dim);
                    return;
                }
                text(
                    c,
                    174,
                    b"Prompts will use this account until sign-out or expiry.",
                    p.fg,
                );
                text(
                    c,
                    198,
                    b"Ctrl+K signs out. Reopen a project after its session expires.",
                    p.dim,
                );
                ui::button(c, button(), b"Got it   /   Enter", true, true);
            }
            Mode::Forget => {
                text(c, 102, b"Forget the selected registration in Eve?", p.fg);
                text(
                    c,
                    137,
                    b"This leaves any registration in ChatGPT settings intact.",
                    p.dim,
                );
                text(c, 170, b"Y to forget    /    Esc keeps it", p.focus);
            }
        }
        text(c, 315, b"Manage usage    chatgpt.com/settings/usage", p.dim);
    }
}
