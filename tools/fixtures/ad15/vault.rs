//! Synthetic keyboard events. Never put the sample, or the unlock digits,
//! in the run manifest, executable, command, serial log or screenshot.
use super::{Stage, Vault};

/// The only pixels submitted to the protected surface are synthetic.
/// Neither the marker nor the dummy code is a production Save path.
#[cfg(capture_fixture)]
pub fn capture() -> u32 {
    use super::tos::*;
    let Ok(parent) = window_create(480, 180) else { return 2 };
    let mut background = alloc::vec![0x183049; 480 * 180];
    let Some(mut c) = super::Canvas::new(&mut background, 480) else { return 3 };
    c.text(16, 24, b"AgentPanel   /   Credential display verification", 55, 0xffffff);
    c.text(16, 64, b"Protected window closed. Capture available.", 55, 0x89e2ad);
    if window_draw(parent, 0, 0, 480, &background) != 0 { return 4; }
    let child = match super::credential_window(parent) {
        Ok(h) => h,
        Err(E_RIGHTS) => {
            debug(b"capture attestation refused");
            return 0;
        }
        Err(_) => return 5,
    };
    let mut px = alloc::vec![0x172433; 416 * 96];
    let mut sample = [0; 32];
    code(&mut sample, false);
    let mut digits = [0; 64];
    for (&byte, pair) in sample.iter().zip(digits.chunks_exact_mut(2)) {
        pair[0] = b"0123456789abcdef"[usize::from(byte >> 4)];
        pair[1] = b"0123456789abcdef"[usize::from(byte & 15)];
    }
    let Some(mut c) = super::Canvas::new(&mut px, 416) else { return 6 };
    c.text(16, 16, &digits[..32], 32, 0xffffff);
    c.text(16, 42, &digits[32..], 32, 0xffffff);
    // Include the same sentinel as a scanline of distinct RGB triples.
    for (p, &b) in px.iter_mut().zip(&sample) { *p = 0x17cf00 | u32::from(b); }
    let result = window_draw(child, 0, 0, 416, &px);
    super::model::wipe(&mut sample);
    super::model::wipe(&mut digits);
    px.fill(0);
    if result != 0 { return 7; }
    stdout(b"protected");
    if !wait_enter(child) { return 8; }
    // This modal is never shared with the parent. On error the process
    // exits and the kernel tears down its owned surfaces.
    if window_draw(child, 0, 0, 416, &px) != 0 || close(child) != 0 { return 9; }
    stdout(b"cleared");
    if !wait_enter(parent) { return 10; }
    0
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
    let mut v = Vault {
        stage: Stage::Record, slot: super::Slot::OpenAi,
        packet: [1; super::model::KEY_MAX + 2], len: 1, code: [1; 32],
    };
    v.blur();
    if v.len != 0 || v.code != [0; 32] || v.packet.iter().any(|b| *b != 0) { return false; }
    for pending in [Stage::Locking, Stage::Activating(false), Stage::Activating(true),
                    Stage::Result(b"Saved encrypted. Session ready.")] {
        v.stage = pending;
        v.blur();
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
    app.vault = Some(Vault {
        stage: Stage::Locking, slot: super::Slot::OpenAi,
        packet: [0; super::model::KEY_MAX + 2], len: 0, code: [0; 32],
    });
    app.line(b"agent work done obsolete result");
    app.line(b"agent say obsolete result");
    if app.view != before || app.history.line(app.history.first()).is_some() { return false; }
    app.line(b"agent native locked OpenAI");
    if app.view[0] != b"Native locked" || !app.view[1..5].iter().all(|v| v.is_empty())
        || app.building || app.plan_next || !app.actions.is_empty() { return false; }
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
        Stage::Unlock => {
            let mut bytes = [0; 32];
            code(&mut bytes, replacement);
            for b in bytes {
                for n in [b >> 4, b & 15] {
                    v.key(to, u32::from(b"0123456789abcdef"[n as usize]));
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
