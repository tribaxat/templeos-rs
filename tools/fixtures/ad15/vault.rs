//! Synthetic keyboard events. Never put the sample, or the unlock digits,
//! in the run manifest, executable, command, serial log or screenshot.
use super::{Stage, Vault};

/// Drives the production display with a synthetic code. Only the dummy
/// code and its sentinel scanline are fixture-specific.
#[cfg(capture_fixture)]
pub fn capture() -> u32 {
    use super::tos::*;
    let Ok(parent) = window_create(480, 180) else { return 2 };
    let mut background = alloc::vec![0x183049; 480 * 180];
    let Some(mut c) = super::Canvas::new(&mut background, 480) else { return 3 };
    c.text(16, 24, b"AgentPanel   /   Credential display verification", 55, 0xffffff);
    c.text(16, 64, b"Protected window closed. Capture available.", 55, 0x89e2ad);
    if window_draw(parent, 0, 0, 480, &background) != 0 { return 4; }
    let mut sample = [0; 32];
    code(&mut sample, false);
    let shown = super::show_code(parent, &sample);
    super::model::wipe(&mut sample);
    match shown {
        Ok(true) => {}
        Err(E_RIGHTS) => {
            debug(b"capture attestation refused");
            return 0;
        }
        Ok(false) => return 8,
        Err(_) => return 5,
    }
    // show_code returns only after clearing and closing the modal.
    stdout(b"cleared");
    if !wait_enter(parent) { return 10; }
    save(parent)
}

/// The production Save hand-off on the fixed panel. Show blocks on the modal
/// until a real Enter; focus must return before Confirm. Then only an armed
/// `y` writes, a wrong code fails and the confirmed code unlocks. Handle 0
/// stands in for the Agent, so activation reports the session unavailable.
#[cfg(capture_fixture)]
fn save(parent: u64) -> u32 {
    use super::tos::*;
    let mut app = super::App::new(parent);
    app.size = (480, 180);
    app.agent = Some(super::Agent { installing: None, proc: 0, to: 0, from: None, lines: Default::default() });
    let stage = |app: &super::App| app.vault.as_ref().map(|v| v.stage);
    let typed = |app: &mut super::App, key: u8, replacement: bool| {
        app.key(u32::from(key), 0);
        if let Some(v) = &mut app.vault { type_sample(v, 0, replacement); }
        app.key(10, 0);
    };
    app.vault = Some(chosen());
    typed(&mut app, b's', false);
    if stage(&app) != Some(Stage::Confirm) || !app.active { return 11; }
    stdout(b"confirmed");
    if let Some(v) = &mut app.vault { type_sample(v, 0, false); }
    app.key(10, 0);
    if stage(&app) != Some(Stage::Record) || app.armed { return 12; }
    app.key(u32::from(b'y'), 0);
    if stage(&app) != Some(Stage::Record) { return 13; }
    app.arm();
    app.key(u32::from(b'y'), 0);
    if stage(&app) != Some(Stage::Result(b"Saved. Session unavailable.")) { return 14; }
    stdout(b"saved");
    for (replacement, expected) in [(true, b"Cannot unlock. Check code and saved slot.".as_slice()),
                                    (false, b"Session unavailable.")] {
        app.vault = Some(chosen());
        typed(&mut app, b'u', replacement);
        if stage(&app) != Some(Stage::Result(expected)) { return 15; }
    }
    stdout(b"unlocked");
    0
}

/// The account page as the agent's lock report leaves it for `model dns 443
/// api.anthropic.com fixture`.
#[cfg(capture_fixture)]
fn chosen() -> Vault {
    let mut v = Vault::new(Stage::Locking, None);
    v.locked(b"Anthropic fixture build none");
    v
}

#[cfg(capture_fixture)]
fn wait_enter(h: u64) -> bool {
    use super::tos::*;
    loop {
        match window_event(h) {
            Ok(Some([EV_KEY, 10, _, _])) => return true,
            Ok(Some([EV_CLOSE, ..])) | Err(_) => return false,
            Ok(Some(_)) => {}
            Ok(None) => { wait_any(&[h]); }
        }
    }
}

pub fn focus_checks() -> bool {
    let mut v = Vault::new(Stage::Record, Some(super::Slot::OpenAi));
    for entry in [Stage::Record, Stage::Confirm] {
        (v.stage, v.packet, v.len, v.code) = (entry, [1; super::model::KEY_MAX + 2], 1, [1; 32]);
        (v.typed, v.typed_len) = ([1; 64], 1);
        v.blur(0);
        if v.len != 0 || v.typed_len != 0 || v.code != [0; 32] || v.typed != [0; 64]
            || v.packet.iter().any(|b| *b != 0) { return false; }
    }
    // Focus loss ends a running test on the account page.
    v.stage = Stage::Testing(1);
    v.blur(0);
    if v.stage != Stage::Choose || v.note != b"Test cancelled on focus loss." { return false; }
    // The protected modal, not the panel's focus, ends the display.
    v.stage = Stage::Show;
    v.blur(0);
    if v.stage != Stage::Show { return false; }
    for pending in [Stage::Locking, Stage::Activating(false), Stage::Activating(true),
                    Stage::Result(b"Saved encrypted. Session ready.")] {
        v.stage = pending;
        v.blur(0);
        if v.stage != pending { return false; }
    }
    true
}

pub fn receiver(consume: bool) -> u32 {
    use super::tos::*;
    let input = block().handles[1];
    if wait_timeout(&[input], 5000) != 0 { return 7; }
    if consume {
        let mut buf = [0; CHUNK];
        if recv(input, &mut buf) != 10 || &buf[..10] != b"install 0\n"
            || wait_poll(&[input]) != 1 { return 8; }
    }
    0
}

pub fn ordering(app: &mut super::App) -> bool {
    use super::tos::*;
    for v in &mut app.view[..5] { *v = b"active".to_vec(); }
    app.building = true;
    app.plan_next = true;
    app.actions = b"stale".to_vec();
    let before = app.view.clone();
    app.vault = Some(Vault::new(Stage::Locking, None));
    app.line(b"agent work done obsolete result");
    app.line(b"agent say obsolete result");
    if app.view != before || app.history.line(app.history.first()).is_some() { return false; }
    app.line(b"agent native locked OpenAI fixture-o build local");
    if app.view[0] != b"Native locked" || !app.view[1..5].iter().all(|v| v.is_empty())
        || app.building || app.plan_next || !app.actions.is_empty() { return false; }
    app.agent = Some(super::Agent { installing: None, proc: 0, to: 0, from: None, lines: Default::default() });
    if !accounts(app) { return false; }
    app.agent = None;
    // A real receiver exits before delivery, while its process handle is
    // still attached. The panel reaps it only after handling the receipt.
    let mut h = [0; 4];
    if launch(b"\x02\0\0\0AgentPanel\0probe\0/Demo\0", LAUNCH_CONFINE, &mut h) != 0
        || wait_timeout(&[h[0]], 5000) != 0 { return false; }
    app.project = b"Origin".to_vec();
    app.agent = Some(super::Agent {
        installing: Some(40), proc: h[0], to: h[1], from: Some(h[2]), lines: Default::default(),
    });
    app.asked = true;
    if !app.install_reply(b"40 recovery") || app.asked || !app.pump() || app.agent.is_some()
        || app.settlements.len() != 1 || app.vault.is_none()
        || !app.detached.is_empty() { return false; }
    app.draw();
    app.key(27, 0);
    if app.vault.is_some() || app.settlements.len() != 1 { return false; }
    for (id, mode) in [(43, "unread"), (44, "consume")] {
        let req = alloc::format!("\x02\0\0\0AgentPanel\0{mode}\0/Demo\0");
        if launch(req.as_bytes(), LAUNCH_CONFINE, &mut h) != 0 { return false; }
        app.project = mode.as_bytes().to_vec();
        app.agent = Some(super::Agent {
            installing: Some(id), proc: h[0], to: h[1], from: Some(h[2]), lines: Default::default(),
        });
        if !app.install_reply(alloc::format!("{id} 0").as_bytes())
            || app.install_reply(alloc::format!("{id} recovery").as_bytes())
            || wait_timeout(&[h[0]], 5000) != 0 || wait(h[0]) != 0
            || !app.pump() || app.agent.is_some() { return false; }
    }
    app.reset_view();
    // Reuse the same synthetic handles to ensure the launch, rather than
    // the numeric handle or currently displayed project, owns a submission.
    let agent = |id| super::Agent {
        installing: id, proc: 0, to: 0, from: None, lines: Default::default(),
    };
    app.project = b"Former".to_vec();
    app.agent = Some(agent(Some(41)));
    app.detach();
    app.project = b"Next".to_vec();
    app.agent = Some(agent(None));
    let Some(a) = &mut app.agent else { return false };
    if a.installing.is_some() { return false; }
    a.installing = Some(42);
    app.asked = true;
    if app.install_reply(b"40 0") || !app.install_reply(b"41 0") || app.install_reply(b"41 recovery")
        || !app.asked || app.agent.as_ref().and_then(|a| a.installing) != Some(42)
        || app.history.line(app.history.first()).is_some() { return false; }
    app.detach();
    if !app.install_reply(b"42 recovery") || !app.detached.is_empty() { return false; }
    let size = app.size;
    app.draw();
    let handle = app.h;
    app.h = 0;
    app.draw();
    app.h = handle;
    app.key(27, 0);
    if app.settlements.len() != 5 { return false; }
    for (w, h) in [(size.0, super::TOP as usize - 1), (size.0, super::TOP as usize + 10), (96, size.1)] {
        app.draw();
        app.resize(w, h);
        app.key(27, 0);
        app.draw();
        app.key(27, 0);
        if app.settlements.len() != 5 { return false; }
        app.resize(size.0, size.1);
    }
    for expected in [b"Origin reboot and verify install  Esc".as_slice(),
                     b"unread install committed  Esc", b"consume install committed  Esc",
                     b"Former install committed  Esc", b"Next reboot and verify install  Esc"] {
        app.key(27, 0); // queued before drawing cannot acknowledge the next notice
        if app.settlements.first().map(|n| n.as_slice()) != Some(expected) { return false; }
        app.draw();
        app.key(27, 0);
    }
    if !app.settlements.is_empty() { return false; }
    app.asked = false;
    app.project.clear();
    app.reset_view();
    true
}

/// AD34.4 account page transitions on the panel's own state, no Agent: handle 0 fails
/// every send. Leaves the page on the result of an OpenAI `fixture-o` sign-in.
fn accounts(app: &mut super::App) -> bool {
    let selection = |app: &super::App| app.vault.as_ref().map(|v| (v.stage, v.slot, v.model[..v.model_len].to_vec()));
    let openai = Some((Stage::Choose, Some(super::Slot::OpenAi), b"fixture-o".to_vec()));
    let note = |app: &super::App, want: &[u8]| app.vault.as_ref().is_some_and(|v| v.note.starts_with(want));
    let Some(v) = &mut app.vault else { return false };
    if v.build != b"local" { return false; }
    let typed = |app: &mut super::App, keys: &[u8]| for &k in keys { app.key(u32::from(k), 0) };
    // Invalid input, Esc and focus loss keep the previous selection.
    typed(app, b"1a/b\n");
    if selection(app) != openai || !note(app, b"Invalid model name") { return false; }
    typed(app, b"2x");
    app.key(27, 0);
    if selection(app) != openai { return false; }
    typed(app, b"1x");
    if let Some(v) = &mut app.vault { v.blur(0); }
    if selection(app) != openai || app.vault.is_none() { return false; }
    typed(app, b"1"); // another provider starts with an empty name
    typed(app, &[b'm'; 65]);
    if selection(app) != openai || !note(app, b"Model name too long") { return false; }
    // An unsupported provider and leaving the ChatGPT page preserve the API selection.
    app.key(51, 0);
    if selection(app) != openai || !note(app, b"Claude subscription unavailable") {return false;}
    app.key(52, 0);
    if !app.vault.as_ref().is_some_and(|v| v.stage == Stage::Plan) {return false;}
    app.line(b"agent native chatgpt 99 ready stale wrong");
    if app.plan_account.is_some() {return false;}
    app.key(27, 0);
    if selection(app) != openai {return false;}
    app.key(52, 0);
    app.line(b"agent native refused: session expired");
    if !app.vault.as_ref().is_some_and(|v|v.stage==Stage::Result(b"Session expired. Reopen the project.")) {return false;}
    // With a cancellation racing a grant, keep a revocation warning through
    // the lock acknowledgement but never accept a late positive result.
    app.vault=Some(Vault::new(Stage::Locking,None));
    app.line(b"agent native revocation unconfirmed");
    app.line(b"agent native chatgpt 98 ready stale wrong");
    app.line(b"agent native locked OpenAI fixture-o build local");
    let warning = b"Remote revocation unconfirmed. Disconnect in ChatGPT settings.";
    if app.plan_account.is_some() || selection(app) != openai
        || !app.vault.as_ref().is_some_and(|v| v.note.as_slice() == warning) { return false; }
    let Some(vault) = &app.vault else { return false };
    let width = super::W;
    let mut frame = alloc::vec![super::ui::pal().bg; width * super::MIN_HEIGHT];
    let Some(canvas) = super::Canvas::new(&mut frame, width) else { return false };
    vault.draw(&mut canvas.styled(&mut app.look, 1), width);
    let warning_top = 140 * width;
    let warning_end = warning_top + super::ui::ROW as usize * width;
    let mut expected = alloc::vec![super::ui::pal().bg; warning_end - warning_top];
    let Some(canvas) = super::Canvas::new(&mut expected, width) else { return false };
    let mut canvas = canvas.styled(&mut app.look, 1);
    let drawn = canvas.text(8, 0, warning, (width - 16) / 8, super::ui::pal().focus);
    if drawn != canvas.width(warning) || frame[warning_top..warning_end] != expected { return false; }
    let size = app.size;
    app.resize(480, size.1);
    let displayed = [b"[", warning.as_slice(), b"]"].concat();
    for transcript in [&app.history, &app.term] {
        let matches = (transcript.first()..transcript.done().saturating_sub(1)).any(|line| {
            let Some((first, _)) = transcript.line(line) else { return false };
            let Some((second, _)) = transcript.line(line + 1) else { return false };
            first.len() == transcript.cols() && [first, second].concat() == displayed
        });
        if !matches { return false; }
    }
    app.resize(size.0, size.1);
    // A pasted key is no model name.
    typed(app, b"1sk-proj1\n"); // another provider starts with an empty name
    if selection(app) != openai || !note(app, b"Invalid model name") { return false; }
    // A new account page never reuses a generation: a test still running in Agent
    // from the page before cannot match (R1), while its own current one does.
    let old = super::next_test();
    let mut fresh = Vault::new(Stage::Locking, None);
    fresh.locked(b"OpenAI fixture-o build none");
    fresh.stage = Stage::Testing(super::next_test());
    fresh.tested(alloc::format!("{old} ok").as_bytes());
    let Stage::Testing(g) = fresh.stage else { return false };
    if g == old { return false; }
    fresh.tested(alloc::format!("{g} ok").as_bytes());
    if fresh.stage != Stage::Choose || !fresh.note.starts_with(b"Connection verified") { return false; }
    // Only the current test's result is taken; any key cancels a test.
    if let Some(v) = &mut app.vault { v.stage = Stage::Testing(5); }
    app.line(b"agent native test 4 ok");
    if app.vault.as_ref().map(|v| v.stage) != Some(Stage::Testing(5)) { return false; }
    app.line(b"agent native test 5 failed: Transport(\"dns -9\")");
    if selection(app) != openai || !note(app, b"Offline or unreachable") { return false; }
    if let Some(v) = &mut app.vault { v.stage = Stage::Testing(6); }
    app.key(27, 0);
    app.line(b"agent native test 6 ok");
    if selection(app) != openai || !note(app, b"Test cancelled.") { return false; }
    // A complete choice changes only the panel's pending selection.
    typed(app, b"1fixture-a\n");
    if selection(app) != Some((Stage::Choose, Some(super::Slot::Anthropic), b"fixture-a".to_vec())) { return false; }
    typed(app, b"2fixture-o\n");
    if selection(app) != openai { return false; }
    // A late test result answers no lock or sign-in (N2); the real replies still do.
    let stage = |app: &super::App| app.vault.as_ref().map(|v| v.stage);
    if let Some(v) = &mut app.vault { v.stage = Stage::Locking; }
    app.line(b"agent native test 9 cancelled");
    if stage(app) != Some(Stage::Locking) { return false; }
    app.line(b"agent native locked OpenAI fixture-o build local");
    if selection(app) != openai { return false; }
    if let Some(v) = &mut app.vault { v.stage = Stage::Activating(false); }
    app.line(b"agent native test 9 failed: Transport(\"dns -5\")");
    if stage(app) != Some(Stage::Activating(false)) { return false; }
    app.line(b"agent native session ready");
    if stage(app) != Some(Stage::Result(b"Session ready.")) { return false; }
    // Without a provider nothing signs in or tests.
    let mut none = Vault::new(Stage::Locking, None);
    none.locked(b"none build none");
    for k in [10, b'c' as u32, b'u' as u32, b's' as u32, b'f' as u32, b'm' as u32] {
        none.key(0, k);
        if none.stage != Stage::Choose || none.slot.is_some() { return false; }
    }
    true
}

pub fn code(out: &mut [u8; 32], replacement: bool) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = core::hint::black_box(i as u8).wrapping_mul(73).wrapping_add(if replacement { 97 } else { 49 });
    }
}

pub fn type_sample(v: &mut Vault, to: u64, replacement: bool) {
    match v.stage {
        Stage::Session | Stage::Save => {
            for i in 0..if replacement { 30 } else { 29 } {
                v.key(to, 65 + (i * 7) % 26);
            }
        }
        Stage::Unlock | Stage::Confirm => {
            let mut bytes = [0; 32];
            code(&mut bytes, replacement);
            // The replacement code is typed as displayed copies may be: grouped and uppercase.
            let digits: &[u8; 16] = if replacement { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
            for (i, b) in bytes.into_iter().enumerate() {
                if replacement && i % 2 == 0 { v.key(to, 32); }
                for n in [b >> 4, b & 15] {
                    v.key(to, u32::from(digits[n as usize]));
                }
            }
            super::model::wipe(&mut bytes);
        }
        _ => {}
    }
}

pub fn probe() -> u32 {
    use super::tos::*;
    let Ok(h) = open(b"Demo/tos.rs", OPEN_READ) else { return 2 };
    close(h);
    for name in [b"Anthropic.EVEKEY".as_slice(), b"OpenAI.EVEKEY"] {
        if open(name, OPEN_READ) != Err(E_RIGHTS) { return 3; }
    }
    0
}
